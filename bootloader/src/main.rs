//! Anshi's bootloader: a UEFI application that loads the kernel from the
//! volume it was itself loaded from, and starts it the way the Limine
//! boot protocol does -- for the requests the kernel makes (see
//! protocol.rs). See docs/bootloader.md.
//!
//! In order: read /boot/boot.conf and the kernel, load the kernel's
//! segments, gather the framebuffer and ACPI pointer, build page tables,
//! take the final memory map, exit boot services, and jump.

#![no_std]
#![no_main]

mod efi;
mod elf;
mod paging;
mod protocol;

use core::arch::{asm, global_asm};
use core::convert::Infallible;

use efi::{Error, Handle, Result, Status, SystemTable};
use paging::{Cache, PageTables};
use protocol::{HHDM_OFFSET, Handoff};

const CONFIG_PATH: &str = "/boot/boot.conf";
const DEFAULT_KERNEL: &str = "/boot/kernel";
/// The protocol's minimum kernel stack.
const STACK_SIZE: usize = 64 * 1024;
/// Room for the firmware memory map: about 1300 descriptors.
const MEMORY_MAP_SIZE: usize = 64 * 1024;
const CR4_LA57: u64 = 1 << 12;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("anshi-boot: {info}");
    loop {
        unsafe { asm!("hlt") };
    }
}

#[unsafe(no_mangle)]
extern "efiapi" fn efi_main(image: Handle, st: *mut SystemTable) -> Status {
    unsafe { efi::init(st) };
    let Err(e) = boot(image);
    println!("anshi-boot: {e}");
    efi::stall_ms(10_000); // Long enough to read before the firmware moves on.
    if e.1 == efi::SUCCESS { efi::LOAD_ERROR } else { e.1 }
}

/// The settings in /boot/boot.conf: `key: value` lines, `#` comments.
struct Config {
    kernel: &'static str,
    cmdline: &'static str,
}

fn read_config(root: *mut efi::File) -> Result<Config> {
    let mut config = Config { kernel: DEFAULT_KERNEL, cmdline: "" };
    let text = match efi::read_file(root, CONFIG_PATH) {
        Ok(bytes) => core::str::from_utf8(bytes).map_err(|_| Error("boot.conf is not UTF-8", efi::SUCCESS))?,
        Err(Error(_, efi::NOT_FOUND)) => return Ok(config),
        Err(e) => return Err(e),
    };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        match line.split_once(':').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("kernel", v)) => config.kernel = v,
            Some(("cmdline", v)) => config.cmdline = v,
            _ => println!("anshi-boot: boot.conf: ignoring \"{line}\""),
        }
    }
    Ok(config)
}

/// The ACPI RSDP's physical address, from the firmware's configuration
/// tables (ACPI 2.0's, else 1.0's); 0 if there's none.
fn find_rsdp() -> u64 {
    let tables = efi::configuration_tables();
    [efi::ACPI_20_TABLE_GUID, efi::ACPI_10_TABLE_GUID]
        .iter()
        .find_map(|guid| tables.iter().find(|t| t.vendor_guid == *guid))
        .map_or(0, |t| t.vendor_table as u64)
}

fn boot(image: Handle) -> Result<Infallible> {
    efi::disable_watchdog();
    let cr4: u64;
    unsafe { asm!("mov {}, cr4", out(reg) cr4) };
    if cr4 & CR4_LA57 != 0 {
        return Err(Error("the firmware runs 5-level paging; Anshi needs 4-level", efi::UNSUPPORTED));
    }

    let root = efi::boot_volume(image)?;
    let config = read_config(root)?;
    let file = efi::read_file(root, config.kernel).map_err(|e| Error("cannot read the kernel", e.1))?;
    let kernel = elf::load(file)?;

    let handoff = Handoff::alloc()?;
    handoff.set_cmdline(config.cmdline)?;
    handoff.set_rsdp(find_rsdp());
    let fb = efi::graphics_output().and_then(|gop| handoff.set_framebuffer(gop));
    if !handoff.answer_requests(kernel.image()) {
        println!("anshi-boot: the kernel wants a newer protocol revision than {}", protocol::SUPPORTED_BASE_REVISION);
    }
    let stack = efi::alloc_pages(STACK_SIZE / 4096, "out of memory for the kernel stack")?;
    let map_buf = efi::alloc_pages(MEMORY_MAP_SIZE / 4096, "out of memory for the memory map")? as *mut u8;

    // Every page of RAM goes in the direct map. RAM stays RAM from here
    // on -- allocations only move pages between RAM types -- so this map
    // covers everything the final one will.
    let mut pt = PageTables::new()?;
    let map = efi::memory_map(map_buf, MEMORY_MAP_SIZE)?;
    for d in map.descriptors().filter(|d| protocol::is_ram(d.kind)) {
        pt.map_range(d.physical_start + HHDM_OFFSET, d.physical_start, d.number_of_pages * 4096, Cache::WriteBack)?;
    }
    if let Some(fb) = &fb {
        pt.map_range(fb.base + HHDM_OFFSET, fb.base, fb.size, Cache::WriteCombining)?;
    }
    for page in (0..kernel.size).step_by(4096) {
        let virt = kernel.virt + page;
        pt.map_page(virt, kernel.phys + page, kernel.writable(virt))?;
    }
    // The jump code switches page tables under its own feet: map it
    // where it already runs.
    let jump = anshi_boot_jump as *const () as u64 & !0xfff;
    for page in [jump, jump + 4096] {
        pt.map_page(page, page, false)?;
    }

    // The last firmware calls: nothing may allocate between reading the
    // map and exiting, or the key goes stale. Retried once, since the
    // firmware itself may change the map in between.
    let mut map = efi::memory_map(map_buf, MEMORY_MAP_SIZE)?;
    if efi::exit_boot_services(image, map.key) != efi::SUCCESS {
        map = efi::memory_map(map_buf, MEMORY_MAP_SIZE)?;
        let status = efi::exit_boot_services(image, map.key);
        if status != efi::SUCCESS {
            return Err(Error("cannot exit boot services", status));
        }
    }

    // The firmware is gone: no more console, nothing that can fail.
    unsafe { asm!("cli") };
    handoff.build_memmap(&map, (kernel.phys, kernel.size), fb.as_ref());
    unsafe {
        asm!("wbinvd");
        asm!("wrmsr", in("ecx") paging::IA32_PAT, in("eax") paging::PAT_VALUE as u32,
             in("edx") (paging::PAT_VALUE >> 32) as u32);
        anshi_boot_jump(pt.pml4, stack + HHDM_OFFSET + STACK_SIZE as u64, kernel.entry, protocol::virt(&handoff.gdtr))
    }
}

unsafe extern "sysv64" {
    /// Switches to `pml4`, loads the GDT at `gdtr`, and enters the
    /// kernel at `entry` on the stack ending at `stack_top`.
    fn anshi_boot_jump(pml4: u64, stack_top: u64, entry: u64, gdtr: u64) -> !;
}

// The kernel starts with interrupts off, the protocol's segments loaded,
// every general register but rsp zero, and a zero return address on the
// stack, as if called from nowhere.
global_asm!(
    r#"
    .global anshi_boot_jump
    anshi_boot_jump:
        cli
        cld
        mov %rdi, %cr3
        lgdt (%rcx)
        mov %rsi, %rsp
        pushq $0x28
        lea 1f(%rip), %rax
        push %rax
        lretq
    1:
        mov $0x30, %eax
        mov %eax, %ds
        mov %eax, %es
        mov %eax, %fs
        mov %eax, %gs
        mov %eax, %ss
        pushq $0
        xor %eax, %eax
        xor %ebx, %ebx
        xor %ecx, %ecx
        xor %esi, %esi
        xor %edi, %edi
        xor %ebp, %ebp
        xor %r8d, %r8d
        xor %r9d, %r9d
        xor %r10d, %r10d
        xor %r11d, %r11d
        xor %r12d, %r12d
        xor %r13d, %r13d
        xor %r14d, %r14d
        xor %r15d, %r15d
        jmp *%rdx
    "#,
    options(att_syntax)
);
