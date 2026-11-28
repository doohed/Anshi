# The bootloader

`bootloader/` is Anshi's UEFI bootloader. It speaks the part of the
[Limine boot protocol](https://github.com/limine-bootloader/limine-protocol)
the kernel uses -- Anshi booted through Limine itself until this
replaced it. `scripts/build-iso.sh` builds it along with everything
else, which needs the UEFI Rust target (the container already has it):

```sh
rustup target add x86_64-unknown-uefi
```

It works under QEMU, both plain and with `--pc`; it hasn't booted the
real PC yet ([real-hardware.md](real-hardware.md)).

## What it is

A UEFI application, `BOOTX64.EFI`: one `#![no_std]` Rust crate with no
dependencies, about 1,200 lines with comments, built for
`x86_64-unknown-uefi`. UEFI does the hard parts -- the firmware has already set up long mode, an
identity map, a memory allocator, a file system and the framebuffer --
so the loader only reads two files, sets up memory the way the kernel
expects, and jumps.

| File | Contents |
|---|---|
| `src/main.rs` | the boot sequence, the config file, and the jump into the kernel |
| `src/efi.rs` | the UEFI interfaces it calls, declared from the specification |
| `src/elf.rs` | loading the kernel's ELF segments |
| `src/paging.rs` | the kernel's initial page tables |
| `src/protocol.rs` | the Limine protocol: finding requests, filling responses, the memory map |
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

## The protocol subset

The kernel's requests (`kernel/src/boot/requests.rs`) are found by
scanning its loaded image between the protocol's start and end markers.
The loader answers:

| Request | Answer |
|---|---|
| Base revision 6 | accepted (revisions up to 6) |
| HHDM | offset `0xffff800000000000` |
| Memory map | the firmware map, converted, sorted and merged |
| Framebuffer | the console's GOP mode, if it has a linear framebuffer |
| RSDP | the physical address, as revision 3 and later specify |
| Executable command line | `cmdline:` from `boot.conf` |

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

Any other request is left unanswered, as the protocol allows. A kernel
that starts using one -- multiprocessor startup, say -- needs it added
here before it can boot with this loader.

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

## Compared with Limine

What it leaves out next to Limine: legacy BIOS boot, a boot menu,
starting the other CPUs, kernel address randomization, modules, other
protocols, and Limine's years of workarounds for odd firmware. It also
only supports 4-level paging, and refuses to boot if the firmware runs
5-level. On the other hand, it's small enough to read in one sitting.
