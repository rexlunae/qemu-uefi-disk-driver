# qemu-uefi-disk-driver

A UEFI driver in Rust (edition 2024) that exposes **disk image files** on an ESP as read-only **Block I/O** devices.

The driver scans `\EFI\VirtualPi\Images` across all mounted `SimpleFileSystem` volumes, and for each `.raw`/`.img` file it installs an `EFI_BLOCK_IO_PROTOCOL` implementation backed by file reads.

## Build

Prereqs:

- Rust stable
- `x86_64-unknown-uefi` target: `rustup target add x86_64-unknown-uefi`

Build:

- `cargo build --release --target x86_64-unknown-uefi`
- or `./build.sh` to also copy the `.efi` to the repo root

## Test in QEMU/OVMF

- `scripts/qemu-run.sh path/to/qemu-uefi-disk-driver.efi`

Place images on the ESP under `\EFI\VirtualPi\Images` (for example `sample-disk.raw`).

## Notes

- The installed Block I/O devices are **read-only**.
- The driver does **not** force a controller connection (no `ConnectController`) after installing a Block I/O handle; leave that to firmware/platform policy.