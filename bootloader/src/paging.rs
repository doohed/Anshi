//! The 4-level page tables the kernel starts on: the kernel image at its
//! link address, every page of RAM (and the framebuffer) in the
//! higher-half direct map, and the jump code identity-mapped so it keeps
//! running across the switch.
//!
//! Built while the firmware's identity map is still active, so a table's
//! physical address is also a pointer to it. Tables come from LOADER_DATA
//! memory, reported to the kernel as bootloader-reclaimable, which the
//! kernel never reuses: it keeps running on these tables.

use crate::efi::{self, Result};

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const PWT: u64 = 1 << 3;
const HUGE: u64 = 1 << 7;
/// The PAT bit sits at bit 7 of a 4 KiB page's entry and bit 12 of a
/// 2 MiB page's. With PWT it selects PAT entry 5, write-combining (see
/// PAT_VALUE).
const PAT_4K: u64 = 1 << 7;
const PAT_2M: u64 = 1 << 12;
const ADDR: u64 = 0x000f_ffff_ffff_f000;
const MIB2: u64 = 2 << 20;

/// IA32_PAT with entry 5 changed from write-through to write-combining;
/// entries 0-3, which the kernel's own mappings use, keep their power-on
/// values (WB, WT, UC-, UC).
pub const PAT_VALUE: u64 = 0x0007_0106_0007_0406;
pub const IA32_PAT: u32 = 0x277;

#[derive(Clone, Copy, PartialEq)]
pub enum Cache {
    WriteBack,
    WriteCombining,
}

pub struct PageTables {
    pub pml4: u64,
}

fn table(phys: u64) -> &'static mut [u64; 512] {
    unsafe { &mut *(phys as *mut [u64; 512]) }
}

/// The table `parent[index]` points to, created if missing.
fn next(parent: &mut [u64; 512], index: usize) -> Result<&'static mut [u64; 512]> {
    if parent[index] & PRESENT == 0 {
        parent[index] = efi::alloc_pages(1, "out of memory for page tables")? | PRESENT | WRITABLE;
    }
    Ok(table(parent[index] & ADDR))
}

fn index(virt: u64, level: u32) -> usize {
    ((virt >> (12 + 9 * level)) & 0x1ff) as usize
}

impl PageTables {
    pub fn new() -> Result<PageTables> {
        Ok(PageTables { pml4: efi::alloc_pages(1, "out of memory for page tables")? })
    }

    /// The page directory covering `virt`.
    fn pd(&mut self, virt: u64) -> Result<&'static mut [u64; 512]> {
        let pdpt = next(table(self.pml4), index(virt, 3))?;
        next(pdpt, index(virt, 2))
    }

    pub fn map_page(&mut self, virt: u64, phys: u64, writable: bool) -> Result<()> {
        let pt = next(self.pd(virt)?, index(virt, 1))?;
        pt[index(virt, 0)] = phys | PRESENT | if writable { WRITABLE } else { 0 };
        Ok(())
    }

    /// Maps `len` bytes at `phys` to `virt` (all page aligned), writable,
    /// using 2 MiB pages wherever a whole aligned 2 MiB fits. A 2 MiB page
    /// left by an earlier call already maps the same direct-map addresses,
    /// so pages under one are skipped.
    pub fn map_range(&mut self, virt: u64, phys: u64, len: u64, cache: Cache) -> Result<()> {
        let wc = cache == Cache::WriteCombining;
        let mut off = 0;
        while off < len {
            let (v, p) = (virt + off, phys + off);
            let pd = self.pd(v)?;
            let pde = &mut pd[index(v, 1)];
            if *pde & HUGE != 0 {
                off += 4096;
            } else if *pde == 0 && v % MIB2 == 0 && p % MIB2 == 0 && len - off >= MIB2 {
                *pde = p | PRESENT | WRITABLE | HUGE | if wc { PWT | PAT_2M } else { 0 };
                off += MIB2;
            } else {
                let pt = next(pd, index(v, 1))?;
                pt[index(v, 0)] = p | PRESENT | WRITABLE | if wc { PWT | PAT_4K } else { 0 };
                off += 4096;
            }
        }
        Ok(())
    }
}
