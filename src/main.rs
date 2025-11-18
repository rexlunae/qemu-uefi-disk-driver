#![no_std]
#![no_main]

// UEFI driver that enumerates Block I/O devices and performs a small read test
// on the first Block I/O device discovered.
//
// Notes:
// - This example uses the uefi and uefi-services crates to access UEFI table and Boot Services.
// - Some API names may vary depending on the uefi crate version. Treat this as a concrete
//   starting point: you may need to adjust small call sites to match your pinned version.

extern crate alloc;

use core::panic::PanicInfo;
use uefi::allocator::Allocator;

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
use uefi::prelude::*;
use uefi::proto::media::block::BlockIO;
use uefi::table::boot::SearchType;
use uefi::{print, println, Identify};

#[entry]
fn efi_main(image: Handle, st: SystemTable<Boot>) -> Status {
    // init uefi helpers (allocator + logger for println!)
    uefi::helpers::init().expect("Failed to initialize uefi helpers");

    println!("");
    println!("=====================================");
    println!(" UEFI Block Device Analysis Driver  ");
    println!("      (Rust 2024 Implementation)    ");
    println!("=====================================");
    println!("Image handle: {:p}", image.as_ptr());
    println!("");

    let bs = st.boot_services();

    // Locate all handles that support the Block I/O protocol
    match bs.locate_handle_buffer(SearchType::ByProtocol(&BlockIO::GUID)) {
        Ok(handles_buf) => {
            let handles = &*handles_buf;
            println!("Found {} handle(s) with Block I/O protocol", handles.len());

            for (idx, &h) in handles.iter().enumerate() {
                println!("Handle[{}] = {:p}", idx, h.as_ptr());
                // Open the BlockIO protocol on this handle
                match bs.open_protocol_exclusive::<BlockIO>(h) {
                    Ok(blockio) => {
                        let media = blockio.media();

                        println!(" Media: block_size = {}, last_block = {}, media_id = {}",
                            media.block_size(), media.last_block(), media.media_id());

                        // Perform a simple read test that reads the first sector(s).
                        // We'll read up to 4096 bytes (adjust to fit device block size).
                        let block_size = media.block_size() as usize;
                        let read_size = core::cmp::max(block_size, 4096);
                        let lba: u64 = 0;

                        // Allocate buffer on stack (bounded). If larger buffers needed, use allocator.
                        // Because we are no_std, keep it small. Use a const buffer size to avoid static mut issues.
                        const BUF_SIZE: usize = 4096;
                        let mut buf: [u8; BUF_SIZE] = [0u8; BUF_SIZE];

                        if read_size > BUF_SIZE {
                            println!(" Read size {} larger than buffer {}, skipping read", read_size, BUF_SIZE);
                        } else {
                            let buf_slice = &mut buf[..read_size];

                            // If BlockIO returns Err, catch and print status
                            match blockio.read_blocks(media.media_id(), lba, buf_slice) {
                                Ok(()) => {
                                    println!(" Read OK from LBA 0: first 64 bytes (hex):");
                                    for (i, byte) in buf_slice.iter().take(64).enumerate() {
                                        print!("{:02x} ", byte);
                                        if (i + 1) % 16 == 0 {
                                            println!("");
                                        }
                                    }
                                    println!("");

                                    // Try to interpret the content
                                    println!(" Content analysis:");
                                    
                                    // Check for FAT filesystem signature
                                    if buf_slice.len() >= 11 && &buf_slice[3..11] == b"mkfs.fat" {
                                        println!("  - Detected FAT filesystem (mkfs.fat signature)");
                                    } else if buf_slice.len() >= 8 && &buf_slice[3..8] == b"MSDOS" {
                                        println!("  - Detected MS-DOS filesystem");
                                    }
                                    
                                    // Check for ISO 9660 filesystem (CD/DVD)
                                    // ISO 9660 has CD001 signature at sector 16 (offset 32768), but we only read first sector
                                    // Look for CD001 anywhere in the first sector or look for other ISO patterns
                                    let mut found_iso = false;
                                    for i in 0..buf_slice.len().saturating_sub(5) {
                                        if &buf_slice[i..i+5] == b"CD001" {
                                            println!("  - Detected ISO 9660 filesystem signature");
                                            found_iso = true;
                                            break;
                                        }
                                    }
                                    
                                    // Alternative: check for common ISO boot patterns
                                    if !found_iso && buf_slice.len() >= 32 {
                                        // Check for common CD/DVD boot sector patterns
                                        if buf_slice[0] == 0x00 && buf_slice[1] == 0x00 {
                                            println!("  - Possible CD/DVD image (starts with null bytes)");
                                        }
                                    }
                                    
                                    // Check for El Torito bootable CD signature
                                    if buf_slice.len() >= 32 {
                                        for i in 0..buf_slice.len().saturating_sub(20) {
                                            if &buf_slice[i..i+7] == b"EL TORITO" {
                                                println!("  - El Torito bootable CD detected");
                                                break;
                                            }
                                        }
                                    }
                                    
                                    // Check for text content (our test pattern and Linux distributions)
                                    if let Ok(text) = core::str::from_utf8(&buf_slice[..512.min(buf_slice.len())]) {
                                        if text.contains("HELLO UEFI") {
                                            println!("  - Found test pattern: {}", text.trim_end_matches('\0').trim());
                                        } else if text.contains("QCOW2") {
                                            println!("  - Found QCOW2 test data: {}", text.trim_end_matches('\0').trim());
                                        } else if text.contains("UBUNTU") || text.contains("Ubuntu") {
                                            println!("  - Ubuntu Linux distribution detected");
                                        } else if text.contains("DEBIAN") || text.contains("Debian") {
                                            println!("  - Debian Linux distribution detected");
                                        } else if text.contains("FEDORA") || text.contains("Fedora") {
                                            println!("  - Fedora Linux distribution detected");
                                        }
                                    }
                                    
                                    // Check if it's all zeros (empty disk)
                                    if buf_slice.iter().take(512).all(|&b| b == 0) {
                                        println!("  - Empty disk (all zeros)");
                                    }

                                    // For CD/DVD media, try reading the ISO 9660 Primary Volume Descriptor at sector 16
                                    if media.last_block() > 16 && block_size >= 2048 {
                                        let mut iso_buf: [u8; BUF_SIZE] = [0u8; BUF_SIZE];
                                        let iso_slice = &mut iso_buf[..block_size];
                                        match blockio.read_blocks(media.media_id(), 16, iso_slice) {
                                            Ok(()) => {
                                                if iso_slice.len() >= 6 && &iso_slice[1..6] == b"CD001" {
                                                    println!(" ISO 9660 Primary Volume Descriptor found at sector 16:");
                                                    if let Ok(volume_id) = core::str::from_utf8(&iso_slice[40..72]) {
                                                        println!("  - Volume ID: {}", volume_id.trim());
                                                    }
                                                    if let Ok(system_id) = core::str::from_utf8(&iso_slice[8..40]) {
                                                        let sys_id = system_id.trim();
                                                        if !sys_id.is_empty() {
                                                            println!("  - System ID: {}", sys_id);
                                                        }
                                                    }
                                                }
                                            }
                                            Err(_) => {} // Ignore errors for sector 16 read
                                        }
                                    }

                                    // Test reading from LBA 1 if the disk is large enough
                                    if media.last_block() > 0 {
                                        let mut buf2: [u8; BUF_SIZE] = [0u8; BUF_SIZE];
                                        let buf2_slice = &mut buf2[..block_size];
                                        match blockio.read_blocks(media.media_id(), 1, buf2_slice) {
                                            Ok(()) => {
                                                println!(" Read OK from LBA 1: first 32 bytes (hex):");
                                                for (i, byte) in buf2_slice.iter().take(32).enumerate() {
                                                    print!("{:02x} ", byte);
                                                    if (i + 1) % 16 == 0 {
                                                        println!("");
                                                    }
                                                }
                                                
                                                // Check for our test pattern in LBA 1
                                                if let Ok(text) = core::str::from_utf8(&buf2_slice[..32.min(buf2_slice.len())]) {
                                                    if text.contains("SECTOR 2") {
                                                        println!("  - Found LBA 1 test pattern: {}", text.trim_end_matches('\0').trim());
                                                    }
                                                }
                                                println!("");
                                            }
                                            Err(e) => {
                                                println!(" ReadBlocks LBA 1 failed: {:?}", e.status());
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    println!(" ReadBlocks failed: {:?}", e.status());
                                }
                            }
                        }
                    }
                    Err(e) => {
                        println!(" handle_protocol::<BlockIO> failed: {:?}", e.status());
                    }
                }
            }
        }
        Err(e) => {
            println!("No Block I/O handles found or error enumerating handles: {:?}", e.status());
        }
    }

    println!("");
    println!("=== UEFI Driver Analysis Complete ===");
    let device_count = match bs.locate_handle_buffer(SearchType::ByProtocol(&BlockIO::GUID)) {
        Ok(ref buf) => buf.len(),
        Err(_) => 0,
    };
    println!("Found {} storage device(s) in the system", device_count);
    println!("Analysis includes block device enumeration, content detection, and I/O testing.");
    println!("Press any key in UEFI Shell to continue, or wait for next boot device...");
    println!("");
    
    // Brief pause to let user see the results
    println!("Waiting 3 seconds before continuing boot sequence...");
    for i in (1..=3).rev() {
        println!("Continuing in {}...", i);
        // Simple busy wait for roughly 1 second (not precise but works for demo)
        for _ in 0..100_000_000 {
            core::hint::spin_loop();
        }
    }
    
    println!("Driver test finished - continuing to next boot device");
    Status::SUCCESS
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("panic: {:?}", info);
    loop {}
}