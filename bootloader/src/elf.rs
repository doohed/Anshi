//! Loads the kernel: a static x86_64 ELF64 executable linked into the
//! higher half (kernel/linker.ld). Its PT_LOAD segments are copied into
//! one physically contiguous block laid out exactly like their virtual
//! addresses, so the kernel is mapped with a single offset.

use crate::efi::{self, Error, Result, SUCCESS};

const PT_LOAD: u32 = 1;
const PF_W: u32 = 2;
const MAX_SEGMENTS: usize = 16;

#[repr(C)]
#[derive(Clone, Copy)]
struct Ehdr {
    ident: [u8; 16],
    kind: u16,
    machine: u16,
    version: u32,
    entry: u64,
    phoff: u64,
    shoff: u64,
    flags: u32,
    ehsize: u16,
    phentsize: u16,
    phnum: u16,
    shentsize: u16,
    shnum: u16,
    shstrndx: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Phdr {
    kind: u32,
    flags: u32,
    offset: u64,
    vaddr: u64,
    paddr: u64,
    filesz: u64,
    memsz: u64,
    align: u64,
}

/// A virtual address range of the kernel image, and whether it's writable.
#[derive(Clone, Copy, Default)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub writable: bool,
}

pub struct Kernel {
    /// Where the image is in physical memory...
    pub phys: u64,
    /// ...and where it's linked to run, both page aligned.
    pub virt: u64,
    pub size: u64,
    pub entry: u64,
    segments: [Segment; MAX_SEGMENTS],
    segment_count: usize,
}

impl Kernel {
    pub fn segments(&self) -> &[Segment] {
        &self.segments[..self.segment_count]
    }

    /// The image's bytes, as loaded (through the firmware's identity map).
    pub fn image(&self) -> &'static mut [u64] {
        unsafe { core::slice::from_raw_parts_mut(self.phys as *mut u64, self.size as usize / 8) }
    }

    /// Whether the page at virtual address `virt` is writable.
    pub fn writable(&self, virt: u64) -> bool {
        self.segments().iter().any(|s| s.writable && s.start < virt + 4096 && virt < s.end)
    }
}

fn bad(what: &'static str) -> Error {
    Error(what, SUCCESS)
}

fn read<T: Copy>(file: &[u8], offset: u64) -> Result<T> {
    let end = offset.checked_add(size_of::<T>() as u64).ok_or(bad("kernel: header out of bounds"))?;
    if end > file.len() as u64 {
        return Err(bad("kernel: header out of bounds"));
    }
    Ok(unsafe { file.as_ptr().add(offset as usize).cast::<T>().read_unaligned() })
}

pub fn load(file: &[u8]) -> Result<Kernel> {
    let eh: Ehdr = read(file, 0)?;
    if &eh.ident[..4] != b"\x7fELF" || eh.ident[4] != 2 || eh.ident[5] != 1 {
        return Err(bad("kernel: not a little-endian ELF64 file"));
    }
    if eh.machine != 0x3e || eh.kind != 2 {
        return Err(bad("kernel: not an x86_64 executable"));
    }

    let mut k = Kernel {
        phys: 0,
        virt: u64::MAX,
        size: 0,
        entry: eh.entry,
        segments: [Segment::default(); MAX_SEGMENTS],
        segment_count: 0,
    };
    let mut end = 0u64;
    let phdr = |i: u16| read::<Phdr>(file, eh.phoff + i as u64 * eh.phentsize as u64);
    for i in 0..eh.phnum {
        let ph = phdr(i)?;
        if ph.kind != PT_LOAD || ph.memsz == 0 {
            continue;
        }
        if ph.filesz > ph.memsz || ph.offset.saturating_add(ph.filesz) > file.len() as u64 {
            return Err(bad("kernel: segment out of bounds"));
        }
        if k.segment_count == MAX_SEGMENTS {
            return Err(bad("kernel: too many segments"));
        }
        let seg_end = ph.vaddr.checked_add(ph.memsz).ok_or(bad("kernel: segment out of bounds"))?;
        k.segments[k.segment_count] = Segment { start: ph.vaddr, end: seg_end, writable: ph.flags & PF_W != 0 };
        k.segment_count += 1;
        k.virt = k.virt.min(ph.vaddr & !0xfff);
        end = end.max(seg_end);
    }
    if k.segment_count == 0 {
        return Err(bad("kernel: nothing to load"));
    }
    if k.virt < 0xffff_8000_0000_0000 {
        return Err(bad("kernel: not linked in the higher half"));
    }
    if !k.segments().iter().any(|s| s.start <= k.entry && k.entry < s.end) {
        return Err(bad("kernel: entry point outside the image"));
    }

    k.size = end.next_multiple_of(4096) - k.virt;
    k.phys = efi::alloc_pages((k.size / 4096) as usize, "out of memory for the kernel")?;
    for i in 0..eh.phnum {
        let ph = phdr(i)?;
        if ph.kind == PT_LOAD && ph.filesz > 0 {
            let dest = (k.phys + (ph.vaddr - k.virt)) as *mut u8;
            unsafe { core::ptr::copy_nonoverlapping(file.as_ptr().add(ph.offset as usize), dest, ph.filesz as usize) };
        }
    }
    Ok(k)
}
