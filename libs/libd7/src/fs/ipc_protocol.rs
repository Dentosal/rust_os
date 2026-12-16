//! IPC protocol between filesystem clients and a filesystem daemon.
//!
//! Filesystem-wide requests go to the daemon's [`Filesystem`] service.
//! Each open file is a client of the daemon's [`FsFile`] service, with a badge of its own.
//!
//! TODO: Separate virtual and concrete filesystem layers (vfs / fatfs)
//! TODO: Move data Vec<u8> for writes and reads into separate mmap-style / message pass regions

use alloc::string::String;
use alloc::vec::Vec;

use d7rpc::RpcTransferFormat;

use crate::ipc::Sender;

/// Service directory path of the filesystem port
pub const FS_PORT: &str = "fatfsd/fs";

/// Most bytes in one `Read` reply or `Write` request, so that it fits in a single message
pub const MAX_IO_BYTES: usize = 32 * 1024;

/// Served by the filesystem daemon
#[crate::ipc::service]
pub trait Filesystem {
    fn request(request: Request) -> Result<Reply, Error>;
}

/// Served by the filesystem daemon. Each open file has a sender of its own,
/// from `Reply::Opened`, and the badge identifies the file.
#[crate::ipc::service]
pub trait FsFile {
    #[with_badge]
    fn request(request: FileRequest) -> Result<FileReply, Error>;
}

/// Path inside the filesystem, '/'-separated.
/// Leading slash is optional, and paths are always relative to the root.
pub type Path = String;

#[derive(Debug, Clone, RpcTransferFormat)]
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

/// Not `Clone`/`Eq`, as `Opened` holds a capability
#[derive(Debug, RpcTransferFormat)]
pub enum Reply {
    /// File opened, per-file requests go to this sender of the `FsFile` service
    Opened {
        file: Sender,
    },
    DirEntries(Vec<DirEntry>),
    Metadata(Metadata),
    NoData,
}

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// As the bits. Unknown bits are rejected.
impl<A> RpcTransferFormat<A> for OpenOptions {
    fn pack<D: d7rpc::io::PushData, X: d7rpc::io::PushAuxiliary<A>>(
        self, data: &mut D, auxiliary: &mut X,
    ) -> Result<(), d7rpc::error::PackError<Self>> {
        RpcTransferFormat::<A>::pack(self.bits(), data, auxiliary).map_err(|err| err.map(|_| self))
    }

    fn unpack<D: d7rpc::io::PullData, X: d7rpc::io::PullAuxiliary<A>>(
        data: &mut D, auxiliary: &mut X, config: &d7rpc::UnpackConfig,
    ) -> Result<Self, d7rpc::error::UnpackError> {
        let bits = <u32 as RpcTransferFormat<A>>::unpack(data, auxiliary, config)?;
        Self::from_bits(bits).ok_or(d7rpc::error::UnpackError::InvalidValue)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, RpcTransferFormat)]
pub enum EntryKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
pub struct Metadata {
    pub kind: EntryKind,
    /// Size in bytes, zero for directories
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
pub struct DirEntry {
    pub name: String,
    pub metadata: Metadata,
}

/// Requests to an open file
#[derive(Debug, Clone, RpcTransferFormat)]
pub enum FileRequest {
    /// Read up to this many bytes, at most `MAX_IO_BYTES`.
    /// Replied with `FileReply::Read`, empty data means end of file.
    Read(u64),
    /// Write all of the data, at most `MAX_IO_BYTES`. Replied with `FileReply::NoData`.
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
    /// and the file's sender is no longer valid afterwards.
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
pub enum FileReply {
    Read(Vec<u8>),
    Position(u64),
    Metadata(Metadata),
    NoData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, RpcTransferFormat)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
    Current(i64),
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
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
