# The bootloader

`bootloader/` is Anshi's UEFI bootloader: it loads the kernel and hands
it what it needs to start, through the boot protocol below.
`scripts/build-iso.sh` builds it along with everything else, which needs
the UEFI Rust target (the container already has it):

```sh
rustup target add x86_64-unknown-uefi
```

It works under QEMU, both plain and with `--pc`; it hasn't booted the
real PC yet ([real-hardware.md](real-hardware.md)).

## What it is

A UEFI application, `BOOTX64.EFI`: one `#![no_std]` Rust crate with no
dependencies, about 1,200 lines with comments, built for
`x86_64-unknown-uefi`. UEFI does the hard parts -- the firmware has
already set up long mode, an
identity map, a memory allocator, a file system and the framebuffer --
so the loader only reads two files, sets up memory the way the kernel
expects, and jumps.

| File | Contents |
|---|---|
| `src/main.rs` | the boot sequence, the config file, and the jump into the kernel |
| `src/efi.rs` | the UEFI interfaces it calls, declared from the specification |
| `src/elf.rs` | loading the kernel's ELF segments |
| `src/paging.rs` | the kernel's initial page tables |
| `src/protocol.rs` | the boot protocol: finding requests, filling responses, the memory map |
| `boot.conf` | the configuration, installed as `/boot/boot.conf` |

## Configuration

`/boot/boot.conf` on the boot volume, in `key: value` lines:

```
kernel: /boot/kernel
cmdline: loglevel=warn
```

Both keys are optional: the kernel defaults to `/boot/kernel` and the
command line to empty, and a missing file means both defaults.

## The boot sequence

1. **Find the files.** The firmware says which volume the loader came
   from; `boot.conf` and the kernel are read from the same one.
2. **Load the kernel.** Its `PT_LOAD` segments go into one physically
   contiguous block, laid out like their virtual addresses, with the BSS
   zeroed.
3. **Gather what the kernel asks for** (below): the GOP framebuffer, the
   ACPI RSDP from the firmware's configuration table, the command line.
4. **Build page tables:**
   - every page of RAM in the direct map at `0xffff800000000000`, with
     2 MiB pages wherever they fit;
   - the framebuffer in the direct map too, write-combining (through
     PAT entry 5, which the loader sets to WC);
   - the kernel at its link address (`0xffffffff80000000`), its code and
     read-only data not writable;
   - the jump code identity-mapped, since it switches page tables while
     running.
5. **Exit boot services.** The memory map is read last, and nothing is
   allocated between reading it and exiting, or the firmware refuses.
6. **Build the memory map** in the protocol's format, from the firmware's
   final one.
7. **Jump:** load the page tables and the protocol's GDT (64-bit code at
   `0x28`, data at `0x30`), switch to a 64 KiB stack in the direct map,
   and enter `kmain` with interrupts off and the general registers zeroed.

Nothing after step 5 can fail: the firmware console is gone by then, so
every buffer is allocated beforehand at its maximum size.

## The boot protocol

The kernel asks for what it needs with requests: `#[used]` statics in
its `.boot_requests` section (`kernel/src/boot/requests.rs`), between a
4-word start marker and a 2-word end marker. Each request is a 4-word
ID (two common magic words, then two naming the request), a revision,
and a response pointer the loader fills in. The loader finds them by
scanning the loaded image between the markers. Every pointer it hands
over is a direct-map address, except the RSDP's, which is physical.

A base revision tag (two magic words, then the revision the kernel was
written for, 6) sits in the same section. The loader zeroes the
revision when it supports it; the kernel refuses to boot otherwise.

| Request | Answer |
|---|---|
| HHDM | the direct map's offset, `0xffff800000000000` |
| Memory map | the firmware map, converted, sorted and merged |
| Framebuffer | the console's GOP mode, if it has a linear framebuffer |
| RSDP | the ACPI RSDP's physical address |
| Command line | `cmdline:` from `boot.conf` |

Firmware memory types become protocol types like so:

| UEFI | Protocol |
|---|---|
| conventional, boot services code and data | usable |
| loader code and data (this loader, its page tables, stack and boot information) | bootloader-reclaimable |
| ACPI reclaim, ACPI NVS | ACPI reclaimable, ACPI NVS |
| unusable | bad memory |
| everything else | reserved |

The kernel image is cut out as executable-and-modules, and the
framebuffer added as framebuffer. The kernel never reuses
bootloader-reclaimable memory, which matters: it keeps running on the
loader's page tables and stack.

A request the loader doesn't know is left unanswered: its response
pointer stays null. Anything new the kernel asks for -- multiprocessor
startup, say -- needs an answer added to `protocol.rs`.

## On a CD or USB stick

Firmware reads FAT, not ISO 9660, so `build-iso.sh` puts the loader,
the kernel and `boot.conf` in a FAT image (with mtools). That image is
El Torito's EFI boot image on a CD and the EFI system partition when the
ISO is written to a USB stick. The same files are also in the ISO's own
file tree, for sticks made by copying the ISO's files onto a FAT
partition.

El Torito records a boot image's size in 16 bits of 512-byte sectors,
so images over 32 MiB rely on the firmware reading the partition's real
size. The image is about 15 MiB today, nearly all of it the kernel and
the programs inside it.

## Limits

No legacy BIOS boot, no boot menu, no other CPUs started, no kernel
address randomization and no modules. It only supports 4-level paging,
and refuses to boot if the firmware runs 5-level.
