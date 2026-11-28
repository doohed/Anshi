#!/usr/bin/env bash
# Applies (or checks) the code style -- rustfmt, with the settings in each
# workspace's rustfmt.toml -- across the kernel, the userland and the
# bootloader. Generated tables (console/font.rs) opt out with
# #[rustfmt::skip].
#
# Usage:
#   ./scripts/format.sh          # reformat in place
#   ./scripts/format.sh --check  # exit non-zero if anything isn't formatted
#                                 # (doesn't modify files -- CI-friendly)
#
# Requires: rustfmt (rustup component add rustfmt).
set -euo pipefail
cd "$(dirname "$0")/.."

if ! cargo fmt --version >/dev/null 2>&1; then
    echo "error: rustfmt not found. Install it with:" >&2
    echo "  rustup component add rustfmt" >&2
    exit 1
fi

workspaces=(kernel userland/rust bootloader)

if [ "${1:-}" = "--check" ]; then
    status=0
    for ws in "${workspaces[@]}"; do
        if ! (cd "$ws" && cargo fmt --check >/dev/null); then
            (cd "$ws" && cargo fmt --check -- --files-with-diff) | sed 's/^/not formatted: /'
            status=1
        fi
    done
    if [ "$status" -ne 0 ]; then
        echo "Run ./scripts/format.sh to fix." >&2
        exit 1
    fi
    echo "The code is formatted correctly."
else
    for ws in "${workspaces[@]}"; do
        (cd "$ws" && cargo fmt)
    done
    echo "Formatted the kernel, the userland and the bootloader."
fi
