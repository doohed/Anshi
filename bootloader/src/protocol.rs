//! The subset of the Limine boot protocol the kernel uses: base revision
//! 6 with the HHDM, memory map, framebuffer, RSDP and command line
//! requests (kernel/src/boot/requests.rs declares the same structs). The
//! kernel's requests are found by scanning its loaded image; each answer
//! lives in one Handoff block of bootloader-reclaimable memory, and every
//! pointer in it is a direct-map (HHDM) address, as the protocol says.

use crate::efi::{self, MemoryMap};

pub const HHDM_OFFSET: u64 = 0xffff_8000_0000_0000;
pub const SUPPORTED_BASE_REVISION: u64 = 6;

const COMMON_MAGIC: [u64; 2] = [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b];
const BASE_REVISION_MAGIC: [u64; 2] = [0xf9562b2d5c95a6c8, 0x6a7b384944536bdc];
const REQUESTS_START: [u64; 4] = [0xf6b8f4b39de7d1ae, 0xfab91a6940fcb9cf, 0x785c6ed015d3e316, 0x181e920a7852b9d9];
const REQUESTS_END: [u64; 2] = [0xadc0e0531bb10d03, 0x9572709f31764c62];

const HHDM_ID: [u64; 2] = [0x48dcf1cb8ad2b852, 0x63984e959a98244b];
const MEMMAP_ID: [u64; 2] = [0x67cf3d9d378a806f, 0xe304acdfc50c3c62];
const FRAMEBUFFER_ID: [u64; 2] = [0x9d5827dcd881dd75, 0xa3148604f6fab11b];
const RSDP_ID: [u64; 2] = [0xc5e77b6b397e7b43, 0x27637845accdcf3c];
const CMDLINE_ID: [u64; 2] = [0x4b161536e598651e, 0xb390ad4a2f1f303a];

// Memory map entry types.
const USABLE: u64 = 0;
const RESERVED: u64 = 1;
const ACPI_RECLAIMABLE: u64 = 2;
const ACPI_NVS: u64 = 3;
const BAD_MEMORY: u64 = 4;
const BOOTLOADER_RECLAIMABLE: u64 = 5;
pub const EXECUTABLE: u64 = 6;
pub const FRAMEBUFFER: u64 = 7;

const FRAMEBUFFER_RGB: u8 = 1;

/// Enough for any memory map that fits the firmware map buffer (which
/// holds at most this many descriptors), plus the entries the kernel
/// image and framebuffer can add by splitting others. Sized so nothing
/// after ExitBootServices can fail.
pub const MAX_ENTRIES: usize = 2048;
pub const CMDLINE_MAX: usize = 256;

#[repr(C)]
struct HhdmResponse {
    revision: u64,
    offset: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemmapEntry {
    base: u64,
    length: u64,
    kind: u64,
}

#[repr(C)]
struct MemmapResponse {
    revision: u64,
    entry_count: u64,
    entries: u64,
}

#[repr(C)]
pub struct Framebuffer {
    address: u64,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
    memory_model: u8,
    red_mask_size: u8,
    red_mask_shift: u8,
    green_mask_size: u8,
    green_mask_shift: u8,
    blue_mask_size: u8,
    blue_mask_shift: u8,
    unused: [u8; 7],
    edid_size: u64,
    edid: u64,
    mode_count: u64,
    modes: u64,
}

#[repr(C)]
struct FramebufferResponse {
    revision: u64,
    framebuffer_count: u64,
    framebuffers: u64,
}

#[repr(C)]
struct RsdpResponse {
    revision: u64,
    address: u64,
}

#[repr(C)]
struct CmdlineResponse {
    revision: u64,
    cmdline: u64,
}

#[repr(C, packed)]
pub struct Gdtr {
    limit: u16,
    base: u64,
}

/// Everything the kernel is handed, in one allocation.
#[repr(C)]
pub struct Handoff {
    hhdm: HhdmResponse,
    memmap: MemmapResponse,
    framebuffer: FramebufferResponse,
    fb: Framebuffer,
    fb_list: [u64; 1],
    rsdp: RsdpResponse,
    cmdline: CmdlineResponse,
    cmdline_text: [u8; CMDLINE_MAX],
    /// The protocol's GDT layout -- 64-bit code at 0x28, data at 0x30 --
    /// which the kernel replaces with its own straight away.
    gdt: [u64; 7],
    pub gdtr: Gdtr,
    entry_list: [u64; MAX_ENTRIES],
    entries: [MemmapEntry; MAX_ENTRIES],
    entry_count: usize,
}

/// The direct-map address of something in bootloader memory.
pub fn virt<T>(p: *const T) -> u64 {
    p as u64 + HHDM_OFFSET
}

/// A framebuffer's physical range, for mapping and the memory map.
pub struct FramebufferRange {
    pub base: u64,
    pub size: u64,
}

impl Handoff {
    pub fn alloc() -> efi::Result<&'static mut Handoff> {
        let pages = size_of::<Handoff>().div_ceil(4096);
        let h = unsafe { &mut *(efi::alloc_pages(pages, "out of memory for boot information")? as *mut Handoff) };
        h.gdt[5] = 0x00af_9b00_0000_ffff; // 64-bit code, ring 0.
        h.gdt[6] = 0x00cf_9300_0000_ffff; // Data, ring 0.
        h.gdtr = Gdtr { limit: (size_of::<[u64; 7]>() - 1) as u16, base: virt(h.gdt.as_ptr()) };
        h.hhdm.offset = HHDM_OFFSET;
        Ok(h)
    }

    pub fn set_cmdline(&mut self, text: &str) -> efi::Result<()> {
        if text.len() >= CMDLINE_MAX {
            return Err(efi::Error("cmdline too long", efi::SUCCESS));
        }
        self.cmdline_text[..text.len()].copy_from_slice(text.as_bytes());
        self.cmdline.cmdline = virt(self.cmdline_text.as_ptr());
        Ok(())
    }

    pub fn set_rsdp(&mut self, phys: u64) {
        self.rsdp.address = phys; // Physical, from base revision 3 on.
    }

    /// Describes the display's framebuffer, if it can be drawn on
    /// directly; its range, for mapping it.
    pub fn set_framebuffer(&mut self, gop: &efi::GraphicsOutput) -> Option<FramebufferRange> {
        let mode = unsafe { &*gop.mode };
        let info = unsafe { &*mode.info };
        let (red, green, blue) = match info.pixel_format {
            efi::PIXEL_RGB => (0xff, 0xff00, 0xff_0000),
            efi::PIXEL_BGR => (0xff_0000, 0xff00, 0xff),
            efi::PIXEL_BITMASK => (info.red_mask, info.green_mask, info.blue_mask),
            _ => return None, // Blt-only: no framebuffer to draw on.
        };
        let field = |mask: u32| (mask.count_ones() as u8, mask.trailing_zeros() as u8);
        let fb = &mut self.fb;
        fb.address = mode.frame_buffer_base + HHDM_OFFSET;
        fb.width = info.width as u64;
        fb.height = info.height as u64;
        fb.pitch = info.pixels_per_scan_line as u64 * 4;
        fb.bpp = 32;
        fb.memory_model = FRAMEBUFFER_RGB;
        (fb.red_mask_size, fb.red_mask_shift) = field(red);
        (fb.green_mask_size, fb.green_mask_shift) = field(green);
        (fb.blue_mask_size, fb.blue_mask_shift) = field(blue);
        let size = (fb.pitch * fb.height).max(mode.frame_buffer_size as u64).next_multiple_of(4096);
        self.fb_list[0] = virt(&self.fb);
        self.framebuffer.revision = 1;
        self.framebuffer.framebuffer_count = 1;
        self.framebuffer.framebuffers = virt(self.fb_list.as_ptr());
        Some(FramebufferRange { base: mode.frame_buffer_base & !0xfff, size })
    }

    /// Answers the kernel's requests in its loaded image, and accepts its
    /// base revision if this loader speaks it. False if it asked for a
    /// newer one (the kernel then refuses to boot, and says why).
    pub fn answer_requests(&mut self, image: &mut [u64]) -> bool {
        let mut accepted = false;
        for i in 0..image.len().saturating_sub(2) {
            if image[i..i + 2] == BASE_REVISION_MAGIC && image[i + 2] <= SUPPORTED_BASE_REVISION {
                image[i + 2] = 0;
                accepted = true;
            }
        }

        // Requests sit between the start and end markers when the kernel
        // has them (it does), anywhere in the image otherwise.
        let start = image.windows(4).position(|w| w == REQUESTS_START).map_or(0, |p| p + 4);
        let end = image[start..].windows(2).position(|w| w == REQUESTS_END).map_or(image.len(), |p| start + p);
        let requests = &mut image[start..end];
        for i in 0..requests.len().saturating_sub(5) {
            if requests[i..i + 2] != COMMON_MAGIC {
                continue;
            }
            let response = match [requests[i + 2], requests[i + 3]] {
                HHDM_ID => virt(&self.hhdm),
                MEMMAP_ID => virt(&self.memmap),
                FRAMEBUFFER_ID => virt(&self.framebuffer),
                RSDP_ID if self.rsdp.address != 0 => virt(&self.rsdp),
                CMDLINE_ID => virt(&self.cmdline),
                _ => continue,
            };
            requests[i + 5] = response; // After the 4-word id and the revision.
        }
        accepted
    }

    /// Fills in the memory map from the firmware's final one, with the
    /// kernel image and framebuffer typed as such. Runs after
    /// ExitBootServices, so it can't fail: the arrays are big enough.
    pub fn build_memmap(&mut self, map: &MemoryMap, kernel: (u64, u64), fb: Option<&FramebufferRange>) {
        self.entry_count = 0;
        for d in map.descriptors() {
            self.push(d.physical_start, d.number_of_pages * 4096, entry_type(d.kind));
        }
        self.set_range(kernel.0, kernel.1, EXECUTABLE);
        if let Some(fb) = fb {
            self.set_range(fb.base, fb.size, FRAMEBUFFER);
        }
        self.sort_and_merge();

        for i in 0..self.entry_count {
            self.entry_list[i] = virt(&self.entries[i]);
        }
        self.memmap.entry_count = self.entry_count as u64;
        self.memmap.entries = virt(self.entry_list.as_ptr());
    }

    fn push(&mut self, base: u64, length: u64, kind: u64) {
        if length > 0 && self.entry_count < MAX_ENTRIES {
            self.entries[self.entry_count] = MemmapEntry { base, length, kind };
            self.entry_count += 1;
        }
    }

    /// Makes [base, base + length) one entry of type `kind`, cutting it
    /// out of whatever entries it overlaps.
    fn set_range(&mut self, base: u64, length: u64, kind: u64) {
        let end = base + length;
        for i in 0..self.entry_count {
            let e = self.entries[i];
            let e_end = e.base + e.length;
            if e_end <= base || e.base >= end {
                continue;
            }
            self.entries[i].length = base.saturating_sub(e.base);
            if e.base >= base {
                self.entries[i].length = 0;
            }
            if e_end > end {
                self.push(end, e_end - end, e.kind);
            }
        }
        self.push(base, length, kind);
    }

    /// Sorts by address, drops empty entries and joins neighbours of the
    /// same type.
    fn sort_and_merge(&mut self) {
        let entries = &mut self.entries[..self.entry_count];
        // Insertion sort: no allocator, and a few hundred entries at most.
        for i in 1..entries.len() {
            let mut j = i;
            while j > 0 && entries[j - 1].base > entries[j].base {
                entries.swap(j - 1, j);
                j -= 1;
            }
        }
        let mut n = 0;
        for i in 0..entries.len() {
            let e = entries[i];
            if e.length == 0 {
                continue;
            }
            if n > 0 && entries[n - 1].kind == e.kind && entries[n - 1].base + entries[n - 1].length == e.base {
                entries[n - 1].length += e.length;
            } else {
                entries[n] = e;
                n += 1;
            }
        }
        self.entry_count = n;
    }
}

fn entry_type(efi_kind: u32) -> u64 {
    match efi_kind {
        efi::CONVENTIONAL | efi::BOOT_SERVICES_CODE | efi::BOOT_SERVICES_DATA => USABLE,
        efi::LOADER_CODE | efi::LOADER_DATA => BOOTLOADER_RECLAIMABLE,
        efi::ACPI_RECLAIM => ACPI_RECLAIMABLE,
        efi::ACPI_NVS => ACPI_NVS,
        efi::UNUSABLE => BAD_MEMORY,
        _ => RESERVED,
    }
}

/// Whether firmware memory of this type is RAM, and so belongs in the
/// direct map.
pub fn is_ram(efi_kind: u32) -> bool {
    matches!(
        efi_kind,
        efi::LOADER_CODE
            | efi::LOADER_DATA
            | efi::BOOT_SERVICES_CODE
            | efi::BOOT_SERVICES_DATA
            | efi::RUNTIME_SERVICES_CODE
            | efi::RUNTIME_SERVICES_DATA
            | efi::CONVENTIONAL
            | efi::ACPI_RECLAIM
            | efi::ACPI_NVS
    )
}
