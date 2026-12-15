//! Initial ramdisk driver

use alloc::string::String;
use alloc::vec::Vec;
use hashbrown::HashMap;
use libd7::{
    pinecone,
    syscall::{self, MemoryProtectionFlags},
    x86_64::{PhysAddr, VirtAddr},
};

use d7initrd::{FileEntry, HEADER_MAGIC, HEADER_SIZE_BYTES};

#[derive(Debug)]
pub struct InitRD {
    /// Files by name.
    files: HashMap<String, FileEntry>,
    /// A slice containing all files, concatenated.
    /// The lifetime is static, as these are never deallocated.
    slice: &'static [u8],
}

pub struct Info {
    /// Start address
    pub start_addr: PhysAddr,
    /// Size in bytes
    pub total_size: u64,
}

pub fn init(info: Info) -> InitRD {
    unsafe {
        let vp = VirtAddr::new(0x3000_0000_0000); // HACK

        syscall::mmap_physical(
            info.start_addr,
            vp,
            info.total_size,
            MemoryProtectionFlags::READ,
        )
        .expect("Failed to mmap initrd");

        let p: *const u8 = vp.as_ptr();

        let hptr: *const u8 = p;
        let magic = *(hptr.add(0) as *const u32);
        let size_flist = *(hptr.add(4) as *const u32);
        let size_total = *(hptr.add(8) as *const u64);

        assert_eq!(magic, HEADER_MAGIC, "InitRD magic mismatch");
        assert!(size_flist as u64 > 0, "InitRD header empty");

        let header_bytes: &[u8] = core::slice::from_raw_parts(hptr.add(16), size_flist as usize);

        let file_list: Result<Vec<FileEntry>, _> = pinecone::from_bytes(&header_bytes[..]);
        let file_list = file_list.expect("Could not deserialize staticfs file list");
        log::trace!("Files {:?}", file_list);

        // Initialize
        let files_offset = HEADER_SIZE_BYTES + (size_flist as usize);
        let files_len = size_total as usize - files_offset;

        InitRD {
            files: file_list.into_iter().map(|f| (f.name.clone(), f)).collect(),
            slice: core::slice::from_raw_parts(p.add(files_offset), files_len),
        }
    }
}

impl InitRD {
    pub fn read(&self, name: &str) -> Option<&'static [u8]> {
        log::trace!("Read {:?} (found={})", name, self.files.contains_key(name));
        let entry = self.files.get(name)?;
        let start = entry.offset as usize;
        let len = entry.size as usize;
        Some(&self.slice[start..start + len])
    }
}
