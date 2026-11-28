#!/usr/bin/env bash
# Builds the userland, the kernel and the bootloader (bootloader/, see
# docs/bootloader.md), and assembles a UEFI-only Anshi.iso.
#
#   ./scripts/build-iso.sh
#   KERNEL_FEATURES=debug-log ./scripts/build-iso.sh   # with kdebug! tracing
#
# Requires: cargo with the x86_64-unknown-uefi target, ld (kernel link),
# mtools (the FAT boot image) and xorriso (ISO assembly).
#   sudo apt-get install -y xorriso mtools
#   rustup target add x86_64-unknown-uefi
#
# This is the single source of truth for how the ISO gets built -- the
# root GNUmakefile's `all` target just calls this script, so there's one
# place to change if the layout (boot files, boot path, ...) does.
set -euo pipefail
cd "$(dirname "$0")/.."

IMAGE_NAME="Anshi.iso"

need() {
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "error: $1 not found. Install it with:" >&2
        echo "  $2" >&2
        exit 1
    fi
}

need xorriso "sudo apt-get install -y xorriso"
need mformat "sudo apt-get install -y mtools"
if ! rustup target list --installed 2>/dev/null | grep -qx x86_64-unknown-uefi; then
    echo "error: the x86_64-unknown-uefi Rust target is missing. Install it with:" >&2
    echo "  rustup target add x86_64-unknown-uefi" >&2
    exit 1
fi

./scripts/build-userland.sh
make -C kernel
cargo build --release --quiet \
    --manifest-path bootloader/Cargo.toml \
    --config bootloader/.cargo/config.toml
loader=bootloader/target/x86_64-unknown-uefi/release/bootloader.efi

rm -rf iso_root
mkdir -p iso_root/EFI/BOOT iso_root/boot

# Firmware reads FAT, not ISO 9660, so everything the loader needs goes in
# one FAT image: El Torito's EFI boot image on a CD, and the EFI system
# partition when the ISO is written to a USB stick. Sized to the contents
# plus 2 MiB, in whole MiB.
esp=iso_root/esp.img
bytes=$(($(wc -c <kernel/bin/kernel) + $(wc -c <"$loader")))
mib=$((bytes / 1048576 + 3))
dd if=/dev/zero of="$esp" bs=1048576 count="$mib" 2>/dev/null
mformat -i "$esp" -v ANSHI ::
mmd -i "$esp" ::/EFI ::/EFI/BOOT ::/boot
mcopy -i "$esp" "$loader" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$esp" kernel/bin/kernel ::/boot/kernel
mcopy -i "$esp" bootloader/boot.conf ::/boot/boot.conf

# The same files in the ISO 9660 tree, for USB sticks made by copying the
# ISO's files onto a FAT partition.
cp "$loader" iso_root/EFI/BOOT/BOOTX64.EFI
cp kernel/bin/kernel bootloader/boot.conf iso_root/boot/

# A hybrid ISO 9660 image, UEFI only: no BIOS boot catalog entry, since
# legacy BIOS boot is intentionally not supported.
xorriso -as mkisofs -R -r -J \
    -hfsplus -apm-block-size 2048 \
    --efi-boot esp.img \
    -efi-boot-part --efi-boot-image --protective-msdos-label \
    iso_root -o "$IMAGE_NAME"

rm -rf iso_root

echo "Built $IMAGE_NAME"
