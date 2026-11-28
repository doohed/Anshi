//! COM1, used both as a debug console and as an input source, plus the
//! kernel log itself: kprint!/kprintln!, which reach serial and, once
//! it's up, the framebuffer console (console/fbconsole.rs), and are kept
//! in a 64 KiB buffer for `dmesg`.

use core::arch::asm;
use core::fmt;

use crate::arch::x86_64::io::{inb, outb};
use crate::arch::x86_64::{enable_interrupts, interrupts_enabled};
use crate::sync::Global;

const COM1: u16 = 0x3F8;

/// Whether a UART actually answers at COM1. Many real PCs have none (or
/// only an unpopulated header), and a missing one reads back 0xFF from
/// every register -- whose Line Status bit 0 says "data ready" forever,
/// which would feed the shell an endless stream of phantom 0xFF bytes.
static PRESENT: Global<bool> = Global::new(false);

pub fn init() {
    outb(COM1 + 1, 0x00); // Disable interrupts; we poll.
    outb(COM1 + 3, 0x80); // Enable DLAB to set the baud rate divisor.
    outb(COM1, 0x03); // Divisor low byte: 38400 baud.
    outb(COM1 + 1, 0x00); // Divisor high byte.
    outb(COM1 + 3, 0x03); // 8 bits, no parity, one stop bit; clear DLAB.
    outb(COM1 + 2, 0xC7); // Enable FIFO, clear it, 14-byte threshold.
    outb(COM1 + 4, 0x0B); // IRQs off, RTS/DSR set.

    // Loopback self-test: in loopback mode a real 16550 hands a sent byte
    // straight back to its own receiver (and not out of the port).
    outb(COM1 + 4, 0x1E);
    outb(COM1, 0xAE);
    unsafe { *PRESENT.get() = inb(COM1) == 0xAE };
    outb(COM1 + 4, 0x0F); // Back to normal operation, OUT1/OUT2 set.
}

fn present() -> bool {
    unsafe { *PRESENT.get() }
}

/// Non-blocking: the next byte received on COM1, or None -- always None
/// when serial_init() found no UART there. A second input source
/// alongside the keyboards: QEMU's `-serial stdio` wires it straight to
/// the host terminal, so typing there reaches the shell like a normal
/// serial console, even headless.
pub fn poll_char() -> Option<u8> {
    // Line Status Register bit 0: Data Ready.
    if !present() || inb(COM1 + 5) & 0x01 == 0 {
        return None;
    }
    Some(inb(COM1))
}

pub fn putc(c: u8) {
    if !present() {
        return;
    }
    if c == b'\n' {
        putc(b'\r');
    }
    while inb(COM1 + 5) & 0x20 == 0 {} // Wait for the transmit buffer to empty.
    outb(COM1, c);
}

/// `core::fmt` sink for log output that mustn't reach the screen: serial,
/// and the log buffer.
pub struct Serial;

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        record(s.as_bytes());
        s.bytes().for_each(putc);
        Ok(())
    }
}

/// How much of the kernel log is kept for `dmesg` and syslog(2).
pub const LOG_SIZE: usize = 64 * 1024;

/// The newest LOG_SIZE bytes of the kernel log, oldest overwritten first:
/// everything kprint!/kprintln! (and the leveled macros) and Serial
/// wrote. The one record of a message on a PC with no serial port, or of
/// one logged while the console was muted. Terminal output -- programs'
/// writes, echo, the kernel shell's own replies -- goes to kout() and
/// isn't kept.
struct LogBuffer {
    data: [u8; LOG_SIZE],
    /// Where the next byte goes.
    end: usize,
    /// Bytes held, up to LOG_SIZE.
    len: usize,
    /// Bytes ever logged: whether what's held starts at the very first.
    total: usize,
}

static LOG: Global<LogBuffer> = Global::new(LogBuffer { data: [0; LOG_SIZE], end: 0, len: 0, total: 0 });
static LOG_PAUSED: Global<i32> = Global::new(0);

/// Runs `f` with interrupts off (restoring them after only if they were
/// on): the log buffer is the one piece of state an exception handler
/// may write to while the code it interrupted was halfway through it.
fn with_log<T>(f: impl FnOnce(&mut LogBuffer) -> T) -> T {
    let was_on = interrupts_enabled();
    unsafe { asm!("cli", options(nomem, nostack)) };
    let r = f(unsafe { LOG.get() });
    if was_on {
        enable_interrupts();
    }
    r
}

fn record(bytes: &[u8]) {
    if unsafe { *LOG_PAUSED.get() } != 0 {
        return;
    }
    with_log(|log| {
        for &b in bytes {
            log.data[log.end] = b;
            log.end = (log.end + 1) % LOG_SIZE;
        }
        log.len = (log.len + bytes.len()).min(LOG_SIZE);
        log.total += bytes.len();
    });
}

/// While paused (calls nest), log output still prints but isn't kept --
/// for the kernel shell's builtins, whose replies (`ls`, `lspci`) are
/// printed through the log's own helpers but aren't log.
pub fn pause_log(pause: bool) {
    unsafe { *LOG_PAUSED.get() += if pause { 1 } else { -1 } };
}

/// Copies the newest `out.len()` bytes of the log (all of it, if it holds
/// fewer) into `out`, oldest first, and returns how many. Starts at the
/// beginning of a line: a partial first line -- the tail of one the
/// buffer has partly overwritten, or cut by a short `out` -- is dropped.
pub fn read_log(out: &mut [u8]) -> usize {
    let (n, mid_line) = with_log(|log| {
        let n = out.len().min(log.len);
        let start = (log.end + LOG_SIZE - n) % LOG_SIZE;
        let first = n.min(LOG_SIZE - start);
        out[..first].copy_from_slice(&log.data[start..start + first]);
        out[first..n].copy_from_slice(&log.data[..n - first]);
        // Starts mid-line unless it's the very first byte logged, or the
        // byte before it (still held) ended a line.
        let before = (start + LOG_SIZE - 1) % LOG_SIZE;
        (n, n < log.total && (n == log.len || log.data[before] != b'\n'))
    });
    if !mid_line {
        return n;
    }
    let skip = out[..n].iter().position(|&b| b == b'\n').map_or(n, |i| i + 1);
    out.copy_within(skip..n, 0);
    n - skip
}

/// A second output for everything the kernel logs -- the framebuffer
/// console, once it's up.
static CONSOLE_SINK: Global<Option<fn(u8)>> = Global::new(None);
static CONSOLE_MUTED: Global<i32> = Global::new(0);

/// Registers a second output for everything the kernel logs -- the
/// framebuffer console, once it's up.
pub fn set_console_sink(sink: fn(u8)) {
    unsafe { *CONSOLE_SINK.get() = Some(sink) };
}

/// While muted (calls nest), the log still reaches serial but not the
/// console. For kernel code that reports its own errors to the log -- the
/// vfs's -- when it runs on a userland program's behalf (a syscall): the
/// program reports errors itself, and the screen is the program's,
/// possibly a tile pane drawn by someone else.
pub fn mute_console(mute: bool) {
    unsafe { *CONSOLE_MUTED.get() += if mute { 1 } else { -1 } };
}

/// Every byte for the terminal -- log or not -- goes through here, so it
/// reaches both the serial port and, once registered, the framebuffer
/// console. Not kept in the log buffer: that's Klog's job.
pub fn kout(c: u8) {
    putc(c);
    let (sink, muted) = unsafe { (*CONSOLE_SINK.get(), *CONSOLE_MUTED.get()) };
    if let Some(sink) = sink
        && muted == 0
    {
        sink(c);
    }
}

/// `core::fmt` sink for the terminal: serial and the screen, not the log
/// buffer.
pub struct Kout;

impl fmt::Write for Kout {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        s.bytes().for_each(kout);
        Ok(())
    }
}

/// `core::fmt` sink for the kernel log: the log buffer, serial, and the
/// screen.
pub struct Klog;

impl fmt::Write for Klog {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        record(s.as_bytes());
        s.bytes().for_each(kout);
        Ok(())
    }
}

/// Prints to the kernel log: kept for `dmesg`, and shown on serial and,
/// once it's up, the screen.
macro_rules! kprint {
    ($($arg:tt)*) => {{
        let _ = core::fmt::Write::write_fmt(&mut $crate::drivers::serial::Klog, format_args!($($arg)*));
    }};
}

macro_rules! kprintln {
    () => { kprint!("\n") };
    ($($arg:tt)*) => { kprint!("{}\n", format_args!($($arg)*)) };
}

/// Prints to the terminal only, like a program's stdout: for the kernel
/// shell's prompt, echo and replies, which aren't log.
macro_rules! cprint {
    ($($arg:tt)*) => {{
        let _ = core::fmt::Write::write_fmt(&mut $crate::drivers::serial::Kout, format_args!($($arg)*));
    }};
}

macro_rules! cprintln {
    () => { cprint!("\n") };
    ($($arg:tt)*) => { cprint!("{}\n", format_args!($($arg)*)) };
}

/// Leveled kernel log lines: `kerr!("nvme: reset failed")` prints
/// `[   3.410] error: nvme: reset failed` -- seconds since boot (timer
/// ticks, so 10 ms steps; 0.000 before the timer runs), then the tag,
/// colored on the screen and in a terminal on the serial port. Same
/// destinations as kprintln!.
#[allow(unused_macros)]
macro_rules! klog {
    ($tag:literal, $($arg:tt)*) => {{
        let ms = $crate::drivers::timer::uptime_ms();
        kprint!(
            concat!("[{:>5}.{:03}] ", $tag, " {}\n"),
            ms / 1000,
            ms % 1000,
            format_args!($($arg)*)
        )
    }};
}

#[allow(unused_macros)]
macro_rules! kerr {
    ($($arg:tt)*) => { klog!("\x1b[1;31merror:\x1b[0m", $($arg)*) };
}

#[allow(unused_macros)]
macro_rules! kwarn {
    ($($arg:tt)*) => { klog!("\x1b[1;33mwarning:\x1b[0m", $($arg)*) };
}

#[allow(unused_macros)]
macro_rules! kinfo {
    ($($arg:tt)*) => { klog!("\x1b[36minfo:\x1b[0m", $($arg)*) };
}
