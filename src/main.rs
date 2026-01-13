#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ffi::c_void;

use log::{info, warn};
use uefi::boot;
use uefi::prelude::*;
use uefi::proto::media::block::BlockIO;
use uefi::proto::media::file::File;
use uefi::proto::media::file::{Directory, FileAttribute, FileMode, FileType};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::Identify;
use uefi_raw::protocol::block::{BlockIoMedia, BlockIoProtocol, Lba};
use uefi_raw::Boolean;

const IMAGES_DIR: &str = "\\EFI\\VirtualPi\\Images";
const DEFAULT_BLOCK_SIZE: u32 = 512;

#[repr(C)]
struct ImageDevice {
    proto: BlockIoProtocol,
    media: BlockIoMedia,
    volume_handle: Handle,
    path: String,
    size_bytes: u64,
}

#[derive(Debug, Clone)]
struct ImageSpec {
    path: String,
    size_bytes: u64,
}

#[entry]
fn main() -> Status {
    uefi::helpers::init().unwrap();

    info!("qemu-uefi-disk-driver: starting");

    let mut created = 0usize;
    let mut next_media_id: u32 = 1;

    let handles = match boot::locate_handle_buffer(boot::SearchType::ByProtocol(&SimpleFileSystem::GUID)) {
        Ok(h) => h,
        Err(e) => {
            warn!("qemu-uefi-disk-driver: locate_handle_buffer(SimpleFileSystem) failed: {:?}", e.status());
            return Status::SUCCESS;
        }
    };

    for handle in handles.iter().copied() {
        let mut fs = match boot::open_protocol_exclusive::<SimpleFileSystem>(handle) {
            Ok(fs) => fs,
            Err(_) => continue,
        };
        let mut root = match fs.open_volume() {
            Ok(r) => r,
            Err(_) => continue,
        };

        let Ok(mut images_dir) = open_dir_abs(&mut root, IMAGES_DIR) else {
            continue;
        };

        let mut found: Vec<ImageSpec> = Vec::new();
        scan_dir_for_images(&mut images_dir, IMAGES_DIR, 0, 4, &mut found);

        for spec in found {
            match install_image_block_device(handle, &spec, &mut next_media_id) {
                Ok(new_handle) => {
                    created += 1;
                    // NOTE: Intentionally *not* calling ConnectController here.
                    // Some firmwares will aggressively probe newly-installed Block I/O handles
                    // (partition scan, filesystem bind) which can surface bugs or trigger
                    // firmware instability very early. Leave controller connection to the
                    // platform policy / boot manager.
                    info!("qemu-uefi-disk-driver: installed BlockIO for {}", spec.path);
                }
                Err(status) => {
                    warn!("qemu-uefi-disk-driver: failed to install BlockIO for {}: {:?}", spec.path, status);
                }
            }
        }
    }

    info!("qemu-uefi-disk-driver: created {} image-backed BlockIO device(s)", created);
    Status::SUCCESS
}

fn install_image_block_device(
    volume_handle: Handle,
    spec: &ImageSpec,
    next_media_id: &mut u32,
) -> core::result::Result<Handle, Status> {
    if spec.size_bytes < DEFAULT_BLOCK_SIZE as u64 {
        return Err(Status::INVALID_PARAMETER);
    }

    let last_block = (spec.size_bytes / DEFAULT_BLOCK_SIZE as u64).saturating_sub(1);
    let media_id = *next_media_id;
    *next_media_id = next_media_id.wrapping_add(1).max(1);

    let media = BlockIoMedia {
        media_id,
        removable_media: Boolean::FALSE,
        media_present: Boolean::TRUE,
        logical_partition: Boolean::FALSE,
        read_only: Boolean::TRUE,
        write_caching: Boolean::FALSE,
        block_size: DEFAULT_BLOCK_SIZE,
        io_align: 1,
        last_block,
        lowest_aligned_lba: 0,
        logical_blocks_per_physical_block: 1,
        optimal_transfer_length_granularity: 0,
    };

    // Allocate a single object that owns both media and protocol.
    let mut dev = alloc::boxed::Box::new(ImageDevice {
        proto: BlockIoProtocol {
            // UEFI protocols typically use 0xMMMMmmmm style revision values.
            // For Block I/O, revision 2 is commonly 0x00020001.
            revision: 0x0002_0001,
            media: core::ptr::null(),
            reset: block_reset,
            read_blocks: block_read,
            write_blocks: block_write,
            flush_blocks: block_flush,
        },
        media,
        volume_handle,
        path: spec.path.clone(),
        size_bytes: spec.size_bytes,
    });

    dev.proto.media = core::ptr::addr_of!(dev.media);

    let proto_ptr: *mut BlockIoProtocol = core::ptr::addr_of_mut!(dev.proto);
    let proto_ptr = proto_ptr as *const c_void;

    // Leak the device so firmware can call our protocol callbacks.
    let _leaked: &'static mut ImageDevice = alloc::boxed::Box::leak(dev);

    let handle = unsafe { boot::install_protocol_interface(None, &BlockIO::GUID, proto_ptr) }
        .map_err(|e| e.status())?;

    Ok(handle)
}

unsafe extern "efiapi" fn block_reset(_this: *mut BlockIoProtocol, _extended: Boolean) -> uefi_raw::Status {
    uefi_raw::Status::SUCCESS
}

unsafe extern "efiapi" fn block_read(
    this: *const BlockIoProtocol,
    media_id: u32,
    lba: Lba,
    buffer_size: usize,
    buffer: *mut c_void,
) -> uefi_raw::Status {
    if this.is_null() || buffer.is_null() {
        return uefi_raw::Status::INVALID_PARAMETER;
    }

    // SAFETY: ImageDevice::proto is the first field, so the protocol pointer is also the base.
    let dev = unsafe { &*(this.cast::<ImageDevice>()) };

    if media_id != dev.media.media_id {
        return uefi_raw::Status::MEDIA_CHANGED;
    }

    if buffer_size == 0 {
        return uefi_raw::Status::SUCCESS;
    }

    let block_size = dev.media.block_size as u64;
    if (buffer_size as u64) % block_size != 0 {
        return uefi_raw::Status::BAD_BUFFER_SIZE;
    }

    let offset = lba.saturating_mul(block_size);
    if offset >= dev.size_bytes {
        return uefi_raw::Status::INVALID_PARAMETER;
    }

    let max = dev.size_bytes.saturating_sub(offset);
    if (buffer_size as u64) > max {
        return uefi_raw::Status::INVALID_PARAMETER;
    }

    let buf = unsafe { core::slice::from_raw_parts_mut(buffer.cast::<u8>(), buffer_size) };
    match read_file_at(dev.volume_handle, &dev.path, offset, buf) {
        Ok(()) => uefi_raw::Status::SUCCESS,
        Err(_) => uefi_raw::Status::DEVICE_ERROR,
    }
}

unsafe extern "efiapi" fn block_write(
    _this: *mut BlockIoProtocol,
    _media_id: u32,
    _lba: Lba,
    _buffer_size: usize,
    _buffer: *const c_void,
) -> uefi_raw::Status {
    uefi_raw::Status::WRITE_PROTECTED
}

unsafe extern "efiapi" fn block_flush(_this: *mut BlockIoProtocol) -> uefi_raw::Status {
    uefi_raw::Status::SUCCESS
}

fn read_file_at(volume_handle: Handle, abs_path: &str, offset: u64, out: &mut [u8]) -> core::result::Result<(), Status> {
    let mut fs = boot::open_protocol_exclusive::<SimpleFileSystem>(volume_handle)
        .map_err(|e| e.status())?;
    let mut root = fs.open_volume().map_err(|e| e.status())?;

    let path = uefi::CString16::try_from(abs_path).map_err(|_| Status::INVALID_PARAMETER)?;
    let handle = root
        .open(path.as_ref(), FileMode::Read, FileAttribute::empty())
        .map_err(|e| e.status())?;

    let mut file = match handle.into_type().map_err(|e| e.status())? {
        FileType::Regular(f) => f,
        _ => return Err(Status::NOT_FOUND),
    };

    file.set_position(offset).map_err(|e| e.status())?;

    let mut read_total = 0usize;
    while read_total < out.len() {
        let n = file.read(&mut out[read_total..]).map_err(|e| e.status())?;
        if n == 0 {
            return Err(Status::DEVICE_ERROR);
        }
        read_total += n;
    }

    Ok(())
}

fn open_dir_abs(root: &mut Directory, abs_path: &str) -> core::result::Result<Directory, Status> {
    let path = uefi::CString16::try_from(abs_path).map_err(|_| Status::INVALID_PARAMETER)?;
    let handle = root
        .open(path.as_ref(), FileMode::Read, FileAttribute::empty())
        .map_err(|e| e.status())?;

    match handle.into_type().map_err(|e| e.status())? {
        FileType::Dir(d) => Ok(d),
        _ => Err(Status::NOT_FOUND),
    }
}

fn scan_dir_for_images(dir: &mut Directory, current_path: &str, depth: usize, max_depth: usize, out: &mut Vec<ImageSpec>) {
    if depth > max_depth {
        return;
    }

    if dir.reset_entry_readout().is_err() {
        return;
    }

    loop {
        let entry = match dir.read_entry_boxed() {
            Ok(e) => e,
            Err(_) => return,
        };

        let Some(info) = entry else {
            break;
        };

        let name = info.file_name().to_string();
        if name == "." || name == ".." {
            continue;
        }

        if info.is_directory() {
            if depth == max_depth {
                continue;
            }
            let name16 = match uefi::CString16::try_from(name.as_str()) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let child = match dir.open(name16.as_ref(), FileMode::Read, FileAttribute::empty()) {
                Ok(h) => h,
                Err(_) => continue,
            };
            let Some(mut child_dir) = child.into_directory() else {
                continue;
            };
            let mut child_path = String::new();
            child_path.push_str(current_path);
            child_path.push('\\');
            child_path.push_str(&name);
            scan_dir_for_images(&mut child_dir, &child_path, depth + 1, max_depth, out);
        } else if info.is_regular_file() {
            let lower = name.to_ascii_lowercase();
            if !(lower.ends_with(".img") || lower.ends_with(".raw")) {
                continue;
            }

            let mut full = String::new();
            full.push_str(current_path);
            full.push('\\');
            full.push_str(&name);
            out.push(ImageSpec {
                path: full,
                size_bytes: info.file_size(),
            });
        }
    }
}