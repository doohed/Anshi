//! COM1, used both as a debug console and as an input source, plus the
//! kernel log itself: kprint!/kprintln!, which reach serial and, once
//! it's up, the framebuffer console (console/fbconsole.rs), and are kept
//! in a 64 KiB buffer for `dmesg`; and kerr!/kwarn!/kinfo!, the same with
//! a timestamp, a level and the subsystem, filtered by `loglevel`, with
//! _once and _ratelimited forms for messages that could repeat endlessly;
//! and kdebug!, compiled in only with the `debug-log` feature.

use core::arch::asm;
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::x86_64::io::{inb, outb};
use crate::arch::x86_64::{enable_interrupts, interrupts_enabled};
use crate::boot::requests;
use crate::drivers::timer;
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

/// How important a leveled log line is -- kerr!, kwarn!, kinfo! -- most
/// important first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    /// kdebug!'s, which only exist in a `debug-log` build.
    Debug,
}

impl Level {
    pub fn parse(name: &str) -> Option<Level> {
        match name {
            "error" | "err" => Some(Level::Error),
            "warn" | "warning" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }

    /// What starts the line, colored on the screen and in a terminal on
    /// the serial port.
    fn tag(self) -> &'static str {
        match self {
            Level::Error => "\x1b[1;31merror:\x1b[0m",
            Level::Warn => "\x1b[1;33mwarning:\x1b[0m",
            Level::Info => "\x1b[36minfo:\x1b[0m",
            Level::Debug => "\x1b[2mdebug:\x1b[0m",
        }
    }

    /// Linux's number for it (KERN_ERR, KERN_WARNING, KERN_INFO,
    /// KERN_DEBUG), which syslog(2)'s console level is counted in.
    fn priority(self) -> u64 {
        match self {
            Level::Error => 3,
            Level::Warn => 4,
            Level::Info => 6,
            Level::Debug => 7,
        }
    }
}

/// The least important level that still prints. Lines below it are kept
/// for `dmesg` but not shown. Error is as high as it goes, so errors
/// always print. Everything prints by default -- debug lines too, in a
/// build that has them.
static SHOWN: Global<Level> = Global::new(Level::Debug);

pub fn level() -> Level {
    unsafe { *SHOWN.get() }
}

pub fn set_level(level: Level) {
    unsafe { *SHOWN.get() = level };
}

/// Takes the level from the kernel command line's `loglevel=` (error,
/// warn, info or debug), if it has one -- first thing at boot, before anything
/// is logged at a level.
pub fn init_level() {
    let Some(name) = requests::option_value("loglevel") else { return };
    match Level::parse(name) {
        Some(level) => set_level(level),
        None => log_line(
            Level::Warn,
            module_path!(),
            format_args!("loglevel={name}: not a level (error, warn, info or debug)"),
        ),
    }
}

/// syslog(2)'s CONSOLE_LEVEL, in Linux's numbering: lines whose priority
/// is below `n` print. Below 4 still shows errors.
pub fn set_console_level(n: u64) {
    let level = [Level::Debug, Level::Info, Level::Warn].into_iter().find(|l| l.priority() < n).unwrap_or(Level::Error);
    set_level(level);
}

/// Modules that only group others, and so name no subsystem: in
/// `drivers::nic::e1000`, the subsystem is e1000.
const GROUPS: [&str; 10] = ["drivers", "arch", "x86_64", "boot", "console", "exec", "fs", "mm", "nic", "util"];

/// The subsystem a module path names: the modules after the crate's,
/// less the grouping ones, joined by `-`. `kernel::drivers::nvme` is
/// nvme, `kernel::drivers::virtio::blk` virtio-blk, `kernel::mm::pmm`
/// pmm. A path of nothing but groups (or the crate root) is its last
/// module.
struct Subsystem<'a>(&'a str);

impl fmt::Display for Subsystem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut parts = self.0.split("::").skip(1).filter(|m| !GROUPS.contains(m)).peekable();
        if parts.peek().is_none() {
            return f.write_str(self.0.rsplit("::").next().unwrap_or(self.0));
        }
        for (i, part) in parts.enumerate() {
            if i > 0 {
                f.write_str("-")?;
            }
            f.write_str(part)?;
        }
        Ok(())
    }
}

/// One leveled line -- `[   3.410] error: nvme: reset failed`: seconds
/// since boot (timer ticks, so 10 ms steps; 0.000 before the timer runs),
/// the level's tag, the subsystem `module` (a module_path!()) names, the
/// message. Printed like kprintln! if `level` is shown, and kept for
/// `dmesg` either way.
pub fn log_line(level: Level, module: &str, args: fmt::Arguments) {
    let ms = timer::uptime_ms();
    let (mut shown, mut hidden) = (Klog, Kept);
    let out: &mut dyn fmt::Write = if level <= self::level() { &mut shown } else { &mut hidden };
    let _ = writeln!(out, "[{:>5}.{:03}] {} {}: {args}", ms / 1000, ms % 1000, level.tag(), Subsystem(module));
}

/// `core::fmt` sink for a log line that isn't shown: the log buffer only.
struct Kept;

impl fmt::Write for Kept {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        record(s.as_bytes());
        Ok(())
    }
}

/// A call site's "already printed" flag, for kerr_once! and friends.
#[allow(dead_code)] // Built only by those macros, which have no caller yet.
pub struct Once(AtomicBool);

#[allow(dead_code)]
impl Once {
    pub const fn new() -> Once {
        Once(AtomicBool::new(false))
    }

    /// True the first time only.
    pub fn first(&self) -> bool {
        !self.0.swap(true, Ordering::Relaxed)
    }
}

/// How many lines one rate-limited call site may print per window, and
/// how long a window is -- Linux's printk_ratelimit() defaults.
const RATELIMIT_BURST: u32 = 10;
const RATELIMIT_INTERVAL_MS: u64 = 5000;

/// A call site's rate limit, for kerr_ratelimited! and friends: up to
/// RATELIMIT_BURST lines every RATELIMIT_INTERVAL_MS, the rest dropped
/// and counted.
pub struct RateLimit {
    window_start: AtomicU64,
    printed: AtomicU32,
    suppressed: AtomicU32,
}

impl RateLimit {
    pub const fn new() -> RateLimit {
        RateLimit { window_start: AtomicU64::new(0), printed: AtomicU32::new(0), suppressed: AtomicU32::new(0) }
    }

    /// Whether a line may print now; if so, how many were dropped since
    /// the last one that did.
    fn admit(&self) -> Option<u32> {
        let now = timer::uptime_ms();
        if now - self.window_start.load(Ordering::Relaxed) >= RATELIMIT_INTERVAL_MS {
            self.window_start.store(now, Ordering::Relaxed);
            self.printed.store(0, Ordering::Relaxed);
        }
        if self.printed.load(Ordering::Relaxed) < RATELIMIT_BURST {
            self.printed.fetch_add(1, Ordering::Relaxed);
            Some(self.suppressed.swap(0, Ordering::Relaxed))
        } else {
            self.suppressed.fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}

/// log_line(), unless `limit` says this call site has printed enough
/// lately. A dropped line isn't kept for `dmesg` either -- keeping a
/// flood out of the log buffer is half the point. The first line after
/// a flood says how many were dropped.
pub fn log_ratelimited(limit: &RateLimit, level: Level, module: &str, args: fmt::Arguments) {
    match limit.admit() {
        None => {}
        Some(0) => log_line(level, module, args),
        Some(n) => {
            let plural = if n == 1 { "" } else { "s" };
            log_line(level, module, format_args!("suppressed {n} message{plural}"));
            log_line(level, module, args);
        }
    }
}

// Leveled kernel log lines, tagged with the calling module's subsystem
// (see log_line()). In drivers/nvme.rs, `kerr!("reset failed")` prints
// `error: nvme: reset failed`. kerr! always prints; kwarn! and kinfo!
// only down to the level set at boot (`loglevel=`) or since (the kernel
// shell's `loglevel`, `dmesg -n`).
//
// For messages that could repeat endlessly -- a flapping link, a device
// that won't stop interrupting, a retry loop -- the _once forms print
// only the first time their call site runs, and the _ratelimited forms
// at most RATELIMIT_BURST times every RATELIMIT_INTERVAL_MS, then say
// how many they dropped. Each call site keeps its own state.
//
// kdebug! is for verbose tracing that stays in the code. It only logs in
// a build with the `debug-log` feature; otherwise its `if` is constant
// false and the optimizer removes it, format string and all. Its
// arguments are still type-checked either way, so tracing doesn't rot
// in the builds that leave it out.

macro_rules! klog {
    ($level:ident, $($arg:tt)*) => {
        $crate::drivers::serial::log_line($crate::drivers::serial::Level::$level, module_path!(), format_args!($($arg)*))
    };
}

#[allow(unused_macros)] // No caller yet.
macro_rules! klog_once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: $crate::drivers::serial::Once = $crate::drivers::serial::Once::new();
        if ONCE.first() {
            klog!($level, $($arg)*);
        }
    }};
}

macro_rules! klog_ratelimited {
    ($level:ident, $($arg:tt)*) => {{
        static LIMIT: $crate::drivers::serial::RateLimit = $crate::drivers::serial::RateLimit::new();
        $crate::drivers::serial::log_ratelimited(
            &LIMIT,
            $crate::drivers::serial::Level::$level,
            module_path!(),
            format_args!($($arg)*),
        )
    }};
}

macro_rules! kerr { ($($arg:tt)*) => { klog!(Error, $($arg)*) }; }
macro_rules! kwarn { ($($arg:tt)*) => { klog!(Warn, $($arg)*) }; }
macro_rules! kinfo { ($($arg:tt)*) => { klog!(Info, $($arg)*) }; }
#[allow(unused_macros)] // No caller yet.
macro_rules! kdebug {
    ($($arg:tt)*) => {
        if cfg!(feature = "debug-log") {
            klog!(Debug, $($arg)*);
        }
    };
}

#[allow(unused_macros)] // No caller yet.
macro_rules! kerr_once { ($($arg:tt)*) => { klog_once!(Error, $($arg)*) }; }
#[allow(unused_macros)] // No caller yet.
macro_rules! kwarn_once { ($($arg:tt)*) => { klog_once!(Warn, $($arg)*) }; }
#[allow(unused_macros)] // No caller yet.
macro_rules! kinfo_once { ($($arg:tt)*) => { klog_once!(Info, $($arg)*) }; }

macro_rules! kerr_ratelimited { ($($arg:tt)*) => { klog_ratelimited!(Error, $($arg)*) }; }
macro_rules! kwarn_ratelimited { ($($arg:tt)*) => { klog_ratelimited!(Warn, $($arg)*) }; }
macro_rules! kinfo_ratelimited { ($($arg:tt)*) => { klog_ratelimited!(Info, $($arg)*) }; }
