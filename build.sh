#!/usr/bin/env bash
set -euo pipefail

# Local build helper for x86_64-unknown-uefi.json
CRATE_NAME="qemu-uefi-disk-driver"
TARGET="x86_64-unknown-uefi"
BUILD_DIR="target/${TARGET}/release"
OUT_EFI="${CRATE_NAME}.efi"

echo "Building for target: $TARGET (release)"
cargo build --release --target "$TARGET"

# Find produced artifact:
if [ -f "${BUILD_DIR}/${CRATE_NAME}.efi" ]; then
  # Built-in UEFI target already creates the .efi file
  EFI_FILE="${BUILD_DIR}/${CRATE_NAME}.efi"
  echo "Found .efi file: $EFI_FILE"
  cp "$EFI_FILE" "$OUT_EFI"
elif [ -f "${BUILD_DIR}/${CRATE_NAME}" ]; then
  ELF="${BUILD_DIR}/${CRATE_NAME}"
  echo "Converting ELF -> PE/COFF (.efi) using llvm-objcopy"
  if ! command -v llvm-objcopy &>/dev/null; then
    echo "llvm-objcopy not found in PATH. Please install llvm-binutils."
    exit 1
  fi
  llvm-objcopy --input-target=elf64-x86-64 --output-target=pei-x86-64 "$ELF" "$OUT_EFI"
elif [ -f "${BUILD_DIR}/lib${CRATE_NAME}.so" ]; then
  ELF="${BUILD_DIR}/lib${CRATE_NAME}.so"
  echo "Converting ELF -> PE/COFF (.efi) using llvm-objcopy"
  if ! command -v llvm-objcopy &>/dev/null; then
    echo "llvm-objcopy not found in PATH. Please install llvm-binutils."
    exit 1
  fi
  llvm-objcopy --input-target=elf64-x86-64 --output-target=pei-x86-64 "$ELF" "$OUT_EFI"
else
  echo "Cannot find built artifact in ${BUILD_DIR}. Listing directory:"
  ls -la "${BUILD_DIR}"
  echo "You may need to adjust crate-type or target configuration. Exiting."
  exit 1
fi

echo "EFI image written to: $OUT_EFI"
echo "You can copy $OUT_EFI into an ESP (FAT) image under /EFI/BOOT/BOOTX64.EFI for testing with OVMF."
