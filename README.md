# qemu-uefi-disk-driver

```markdown
A UEFI driver in Rust (2024) that demonstrates installing a Block I/O provider (alias/shim) for existing block devices and includes an integration harness to test roundtrip I/O in QEMU (OVMF).

This repository contains:
- Pinned dependencies: uefi = "0.17.0", uefi-services = "0.12.0"
- x86_64-unknown-uefi.json (target JSON) for cross-compiling to PE/COFF UEFI
- Local build helper (build.sh) that converts the ELF to PE/COFF .efi
- CI workflow to build the .efi and upload a zip of artifacts
- scripts/qemu-run.sh: creates a FAT ESP with BOOTX64.EFI and boots QEMU with OVMF plus a separate data disk for testing
- scripts/make-artifact-zip.sh: local helper for producing a deterministic artifact zip
- src/main.rs: UEFI driver that enumerates Block I/O devices, installs a provider alias handle exposing Block I/O, and performs a small read test on LBA 0

Prerequisites (local):
- nightly Rust toolchain (rust-toolchain.toml included)
- rust-src component
- lld and llvm-objcopy (llvm-binutils package)
- qemu-system-x86_64 and OVMF (if using scripts/qemu-run.sh)
- mkfs.vfat (dosfstools) for creating ESP images

Quick local build & test:
1. Install prerequisites.
2. cargo build --release --target x86_64-unknown-uefi.json
   or run ./build.sh which builds and converts to qemu-uefi-disk-driver.efi
3. Run scripts/qemu-run.sh qemu-uefi-disk-driver.efi to boot QEMU/OVMF and run the driver.

Caveats and notes:
- The provider in src/main.rs currently installs the existing protocol interface pointer on a new handle (an alias). That is the simplest safe approach to creating a provider handle. If you need to intercept/modify I/O you must allocate a real EFI_BLOCK_IO_PROTOCOL-compatible struct with function pointers that call into wrapper functions that forward to the underlying BlockIO.
- CI builds and uploads artifacts but does not run QEMU by default. You can enable a QEMU run in CI if you want; running VM-based integration in CI will significantly increase runtime and complexity.
```