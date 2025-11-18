#!/usr/bin/env bash
set -euo pipefail

# Quick script to create a small FAT ESP (esp.img), copy the built .efi into it,
# create a data disk and boot QEMU OVMF with both drives attached.
#
# Usage:
#   scripts/qemu-run.sh path/to/qemu-uefi-disk-driver.efi

EFI_IMAGE="${1:-qemu-uefi-disk-driver.efi}"
ESP_IMG="esp.img"
ESP_SIZE_MB=512  # 512MB should be enough for Alpine ISO (~200MB) plus our driver
DATA_IMG="data.img"
DATA_SIZE_MB=64

# Alpine Linux ISO for testing
ALPINE_VERSION="3.19.0"
ALPINE_ISO="alpine-standard-${ALPINE_VERSION}-x86_64.iso"
ALPINE_URL="https://dl-cdn.alpinelinux.org/alpine/v3.19/releases/x86_64/${ALPINE_ISO}"

if [ ! -f "$EFI_IMAGE" ]; then
  echo "EFI image $EFI_IMAGE not found. Build first (see build.sh or CI)."
  exit 1
fi

# Find OVMF firmware (common distro paths)
OVMF_CODE=""
OVMF_VARS=""
for p in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd /usr/share/ovmf/OVMF_CODE.fd /usr/share/edk2-ovmf/OVMF_CODE.fd /usr/share/edk2/ovmf/OVMF_CODE.fd; do
  if [ -f "$p" ]; then
    OVMF_CODE="$p"
    break
  fi
done
for p in /usr/share/OVMF/OVMF_VARS_4M.fd /usr/share/OVMF/OVMF_VARS.fd /usr/share/ovmf/OVMF_VARS.fd /usr/share/edk2-ovmf/OVMF_VARS.fd /usr/share/edk2/ovmf/OVMF_VARS.fd; do
  if [ -f "$p" ]; then
    OVMF_VARS="$p"
    break
  fi
done

if [ -z "$OVMF_CODE" ] || [ -z "$OVMF_VARS" ]; then
  echo "OVMF firmware not found in common locations."
  echo "Please install OVMF or set OVMF_CODE/OVMF_VARS paths in this script."
  exit 1
fi

echo "Using OVMF_CODE: $OVMF_CODE"
echo "Using OVMF_VARS: $OVMF_VARS"

# Copy OVMF_VARS to a local writable file since QEMU modifies it
LOCAL_OVMF_VARS="OVMF_VARS.fd"
echo "Copying OVMF_VARS to local file: $LOCAL_OVMF_VARS"
cp "$OVMF_VARS" "$LOCAL_OVMF_VARS"

# Create ESP image
echo "Creating ${ESP_IMG} (${ESP_SIZE_MB}MiB FAT)"
dd if=/dev/zero of="${ESP_IMG}" bs=1M count="${ESP_SIZE_MB}" status=none
# Use FAT16 instead of FAT32 for better UEFI compatibility with small images
mkfs.vfat -F 16 -n "EFI" "${ESP_IMG}"

# Mount and copy EFI binary
TMPDIR=$(mktemp -d)
cleanup() {
  set +e
  if mountpoint -q "$TMPDIR"; then
    sudo umount "$TMPDIR"
  fi
  rm -rf "$TMPDIR"
}
trap cleanup EXIT

sudo mount -o loop "${ESP_IMG}" "$TMPDIR"
sudo mkdir -p "$TMPDIR/EFI/BOOT"
sudo cp "${EFI_IMAGE}" "$TMPDIR/EFI/BOOT/BOOTX64.EFI"
sudo chown --reference="$TMPDIR" "$TMPDIR/EFI/BOOT/BOOTX64.EFI"

# Copy Alpine ISO to ESP if it exists and ESP has enough space
if [ -n "$ALPINE_ISO" ] && [ -f "$ALPINE_ISO" ]; then
    ISO_SIZE=$(stat -c%s "$ALPINE_ISO" 2>/dev/null || echo "0")
    ESP_SIZE=$((ESP_SIZE_MB * 1024 * 1024))
    
    # Only copy if ISO is smaller than 80% of ESP capacity
    if [ "$ISO_SIZE" -lt $((ESP_SIZE * 8 / 10)) ]; then
        echo "Copying Alpine ISO to ESP partition for driver testing..."
        sudo cp "$ALPINE_ISO" "$TMPDIR/alpine-test.iso"
        sudo mkdir -p "$TMPDIR/ISOS"
        sudo ln "$TMPDIR/alpine-test.iso" "$TMPDIR/ISOS/alpine.iso" 2>/dev/null || true
    else
        echo "Alpine ISO too large for ESP partition, will mount separately"
    fi
fi

sync
sudo umount "$TMPDIR"

# Create test disk images with known content
echo "Creating test disk images..."

# Download a lightweight Linux ISO for testing (Alpine Linux is ~200MB vs Ubuntu's ~4GB)
# Using the version defined at the top of the script

if [ ! -f "$ALPINE_ISO" ]; then
    echo "Downloading Alpine Linux ISO for testing... (~200MB, much faster than Ubuntu)"
    echo "URL: $ALPINE_URL"
    if command -v wget >/dev/null 2>&1; then
        wget -O "$ALPINE_ISO" "$ALPINE_URL" || {
            echo "Failed to download Alpine ISO. Continuing with other tests..."
            ALPINE_ISO=""
        }
    elif command -v curl >/dev/null 2>&1; then
        curl -L -o "$ALPINE_ISO" "$ALPINE_URL" || {
            echo "Failed to download Alpine ISO. Continuing with other tests..."
            ALPINE_ISO=""
        }
    else
        echo "Neither wget nor curl found. Skipping Alpine ISO download."
        ALPINE_ISO=""
    fi
else
    echo "Using existing Alpine ISO: $ALPINE_ISO"
fi

# Create a small raw data disk (all zeros)
echo "Creating raw data disk ${DATA_IMG} (${DATA_SIZE_MB}MiB)"
qemu-img create -f raw "${DATA_IMG}" "${DATA_SIZE_MB}M"

# Create a test disk with a known pattern
TEST_PATTERN_IMG="test-pattern.img"
echo "Creating pattern test disk ${TEST_PATTERN_IMG} (16MiB)"
dd if=/dev/zero of="${TEST_PATTERN_IMG}" bs=1M count=16 status=none
# Fill first sector with a recognizable pattern
printf "HELLO UEFI DRIVER! This is test disk #1 with pattern data.\x00" | dd of="${TEST_PATTERN_IMG}" bs=512 count=1 conv=notrunc status=none
# Fill second sector with different pattern
printf "SECTOR 2: Testing block reads from different LBAs.\x00" | dd of="${TEST_PATTERN_IMG}" bs=512 seek=1 count=1 conv=notrunc status=none

# Create a test disk with a FAT filesystem containing a test file
TEST_FAT_IMG="test-fat.img"
echo "Creating FAT test disk ${TEST_FAT_IMG} (32MiB)"
dd if=/dev/zero of="${TEST_FAT_IMG}" bs=1M count=32 status=none
mkfs.vfat -F 16 -n "TESTFAT" "${TEST_FAT_IMG}"

# Mount the FAT image and add a test file
TMPDIR_FAT=$(mktemp -d)
cleanup_fat() {
  set +e
  if mountpoint -q "$TMPDIR_FAT"; then
    sudo umount "$TMPDIR_FAT"
  fi
  rm -rf "$TMPDIR_FAT"
}
trap cleanup_fat EXIT

sudo mount -o loop "${TEST_FAT_IMG}" "$TMPDIR_FAT"
echo "This is a test file on the FAT filesystem!" | sudo tee "$TMPDIR_FAT/test.txt" > /dev/null
sudo mkdir -p "$TMPDIR_FAT/testdir"
echo "File in subdirectory" | sudo tee "$TMPDIR_FAT/testdir/subfile.txt" > /dev/null
sync
sudo umount "$TMPDIR_FAT"

# Create a qcow2 format disk (to test different image formats)
TEST_QCOW2_IMG="test-qcow2.qcow2"
echo "Creating qcow2 test disk ${TEST_QCOW2_IMG} (8MiB)"
qemu-img create -f qcow2 "${TEST_QCOW2_IMG}" 8M
# Add some test data to the qcow2 image
echo "QCOW2 TEST DISK - Virtual disk format test" | qemu-io -f qcow2 -c "write -P 0 0 512" -c "write 0 48" "${TEST_QCOW2_IMG}" > /dev/null

# Build QEMU command with all test devices
QEMU_CMD="qemu-system-x86_64 \
  -m 2048 \
  -machine accel=kvm:tcg \
  -drive if=pflash,format=raw,readonly=on,file=${OVMF_CODE} \
  -drive if=pflash,format=raw,file=${LOCAL_OVMF_VARS} \
  -drive file=${ESP_IMG},format=raw,if=none,id=esp \
  -device virtio-blk-pci,drive=esp,bootindex=1 \
  -drive file=${DATA_IMG},format=raw,if=none,id=data \
  -device virtio-blk-pci,drive=data \
  -drive file=${TEST_PATTERN_IMG},format=raw,if=none,id=pattern \
  -device virtio-blk-pci,drive=pattern \
  -drive file=${TEST_FAT_IMG},format=raw,if=none,id=testfat \
  -device virtio-blk-pci,drive=testfat \
  -drive file=${TEST_QCOW2_IMG},format=qcow2,if=none,id=qcow2 \
  -device virtio-blk-pci,drive=qcow2"

# Add Alpine ISO if available
if [ -n "$ALPINE_ISO" ] && [ -f "$ALPINE_ISO" ]; then
    echo "Adding Alpine Linux ISO as bootable device..."
    QEMU_CMD="$QEMU_CMD \
  -drive file=${ALPINE_ISO},format=raw,if=none,id=alpine,readonly=on \
  -device ide-cd,drive=alpine,bootindex=2"
fi

QEMU_CMD="$QEMU_CMD \
  -netdev user,id=net0 -device rtl8139,netdev=net0 \
  -serial mon:stdio"

echo "Starting QEMU (UEFI/OVMF). Press ESC in the OVMF UI to get the firmware menu if needed."
echo "Boot options will include:"
echo "  - Our UEFI driver (ESP)"
echo "  - Test disk images for driver validation"
if [ -n "$ALPINE_ISO" ] && [ -f "$ALPINE_ISO" ]; then
    echo "  - Alpine Linux live ISO for real-world testing"
fi
echo

eval $QEMU_CMD