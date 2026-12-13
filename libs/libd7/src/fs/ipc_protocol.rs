//! IPC protocol between filesystem clients and a filesystem daemon.
//!
//! TODO: Separate virtual and concrete filesystem layers (vfs / fatfs)
//! TODO: Move data Vec<u8> for writes and reads into separate mmap-style / message pass regions

use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// Topic the filesystem daemon serves filesystem-wide requests on
pub const FS_TOPIC: &str = "fatfsd";

/// Path inside the filesystem, '/'-separated.
/// Leading slash is optional, and paths are always relative to the root.
pub type Path = String;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    /// Open file with flags. Replied with `Reply::Opened`.
    OpenFile(Path, OpenOptions),
    /// Remove file, fails if doesn't exist
    RemoveFile(Path),
    /// Create dir, fails if exists
    CreateDir(Path),
    /// Remove dir, fails if doesn't exist or isn't empty
    RemoveDir(Path),
    /// Read dir (in arbitrary order). Replied with `Reply::DirEntries`.
    ReadDir(Path),
    /// Get metadata for an entry. Replied with `Reply::Metadata`.
    Metadata(Path),
    /// Rename entry, atomically
    Rename { from: Path, to: Path },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    /// File opened, per-file requests go to this topic
    Opened { topic: String },
    DirEntries(Vec<DirEntry>),
    Metadata(Metadata),
    NoData,
}

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct OpenOptions: u32 {
        const READ = (1 << 0);
        const WRITE = (1 << 1);
        /// All writes go to the end of the file. Implies `WRITE`.
        const APPEND = (1 << 2);
        /// Create the file if it doesn't exist
        const CREATE = (1 << 3);
        /// Create the file, failing if it already exists
        const CREATE_NEW = (1 << 4);
        /// Truncate the file to zero length when opening. Requires `WRITE`.
        const TRUNCATE = (1 << 5);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub kind: EntryKind,
    /// Size in bytes, zero for directories
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub metadata: Metadata,
}

/// Requests to an open file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileRequest {
    /// Read up to this many bytes. Replied with `FileReply::Read`,
    /// empty data means end of file.
    Read(usize),
    /// Write all of the data. Replied with `FileReply::NoData`.
    Write(Vec<u8>),
    /// Move the cursor. Replied with `FileReply::Position`.
    Seek(SeekFrom),
    /// Truncate the file at the current cursor position
    Truncate,
    /// Write all buffered changes to the disk
    Flush,
    /// Replied with `FileReply::Metadata`
    Metadata,
    /// Close the file. Sent by the Drop impl. Always replied with success,
    /// and the file topic is no longer valid afterwards.
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileReply {
    Read(Vec<u8>),
    Position(u64),
    Metadata(Metadata),
    NoData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
    Current(i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    InvalidInput,
    /// Expected a file, but the path points to a directory
    IsADirectory,
    /// Expected a directory, but the path points to a file
    NotADirectory,
    DirectoryNotEmpty,
    NotEnoughSpace,
    /// The name is too long, empty, or contains unsupported characters
    InvalidFileName,
    /// The filesystem is corrupted, or the storage device failed
    Io,
}
