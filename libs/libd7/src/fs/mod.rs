//! Filesystem client API, talks to the filesystem daemon over IPC

use alloc::vec::Vec;

use crate::{
    ipc::{CallError, RpcError},
    syscall::SyscallErrorCode,
};

pub mod ipc_protocol;

use self::ipc_protocol as proto;
use self::ipc_protocol::{FilesystemClient, FsFileClient};

pub use self::ipc_protocol::{DirEntry, EntryKind, Metadata, OpenOptions, SeekFrom};

#[derive(Debug)]
pub enum Error {
    Protocol(proto::Error),
    Syscall(SyscallErrorCode),
    /// Calling the filesystem daemon failed
    Rpc(RpcError),
    /// The filesystem daemon isn't available
    ServiceUnavailable,
}
impl From<proto::Error> for Error {
    fn from(e: proto::Error) -> Error {
        Self::Protocol(e)
    }
}
impl From<SyscallErrorCode> for Error {
    fn from(e: SyscallErrorCode) -> Error {
        Self::Syscall(e)
    }
}
impl<R> From<CallError<R>> for Error {
    fn from(e: CallError<R>) -> Error {
        Self::Rpc(e.into())
    }
}

/// Client of the filesystem daemon, connected on first use.
/// Behind a lock, as a client can only have one call in flight.
static FSD: spin::Mutex<Option<FilesystemClient>> = spin::Mutex::new(None);

#[cfg(not(feature = "custom-bootstrap-channel"))]
fn connect_fsd() -> Result<FilesystemClient, Error> {
    let srv_dir = crate::bootstrap::srv_dir().ok_or(Error::ServiceUnavailable)?;
    // Waits until the daemon has registered it
    let tx = match srv_dir.lookup(proto::FS_PORT) {
        Ok(Some(tx)) => tx,
        Ok(None) => return Err(Error::ServiceUnavailable),
        Err(err) => {
            log::warn!("Filesystem daemon lookup failed: {:?}", err);
            return Err(Error::ServiceUnavailable);
        },
    };
    FilesystemClient::connect_public(&tx).map_err(|err| {
        log::warn!("Connecting to filesystem daemon failed: {:?}", err);
        Error::ServiceUnavailable
    })
}

/// Processes with a custom bootstrap channel have no service directory
#[cfg(feature = "custom-bootstrap-channel")]
fn connect_fsd() -> Result<FilesystemClient, Error> {
    Err(Error::ServiceUnavailable)
}

fn fs_request(request: proto::Request) -> Result<proto::Reply, Error> {
    let mut fsd = FSD.lock();
    if fsd.is_none() {
        *fsd = Some(connect_fsd()?);
    }
    Ok(fsd.as_ref().expect("Connected above").request(request)??)
}

fn fs_request_nodata(request: proto::Request) -> Result<(), Error> {
    let r = fs_request(request)?;
    assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
    Ok(())
}

pub fn remove_file(path: &str) -> Result<(), Error> {
    fs_request_nodata(proto::Request::RemoveFile(path.into()))
}

pub fn create_dir(path: &str) -> Result<(), Error> {
    fs_request_nodata(proto::Request::CreateDir(path.into()))
}

pub fn remove_dir(path: &str) -> Result<(), Error> {
    fs_request_nodata(proto::Request::RemoveDir(path.into()))
}

pub fn rename(from: &str, to: &str) -> Result<(), Error> {
    fs_request_nodata(proto::Request::Rename {
        from: from.into(),
        to: to.into(),
    })
}

pub fn read_dir(path: &str) -> Result<Vec<DirEntry>, Error> {
    let proto::Reply::DirEntries(entries) = fs_request(proto::Request::ReadDir(path.into()))?
    else {
        unreachable!("Invalid reply variant");
    };
    Ok(entries)
}

pub fn metadata(path: &str) -> Result<Metadata, Error> {
    let proto::Reply::Metadata(m) = fs_request(proto::Request::Metadata(path.into()))? else {
        unreachable!("Invalid reply variant");
    };
    Ok(m)
}

/// Read the whole file into memory
pub fn read(path: &str) -> Result<Vec<u8>, Error> {
    let file = File::open(path)?;
    let mut result = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(result);
        }
        result.extend_from_slice(&buffer[..n]);
    }
}

/// Create or truncate the file, and write the data to it
pub fn write(path: &str, data: &[u8]) -> Result<(), Error> {
    let file = File::create(path)?;
    file.write(data)?;
    file.flush()
}

/// An open file. Closed when dropped.
pub struct File {
    client: FsFileClient,
}
impl File {
    pub fn open_with(path: &str, options: OpenOptions) -> Result<Self, Error> {
        let proto::Reply::Opened { file } =
            fs_request(proto::Request::OpenFile(path.into(), options))?
        else {
            unreachable!("Invalid reply variant");
        };
        Ok(Self {
            client: FsFileClient::connect(file)?,
        })
    }

    /// Open an existing file for reading
    pub fn open(path: &str) -> Result<Self, Error> {
        Self::open_with(path, OpenOptions::READ)
    }

    /// Create a file for writing, truncating it if it exists
    pub fn create(path: &str) -> Result<Self, Error> {
        Self::open_with(
            path,
            OpenOptions::WRITE | OpenOptions::CREATE | OpenOptions::TRUNCATE,
        )
    }

    fn request(&self, request: proto::FileRequest) -> Result<proto::FileReply, Error> {
        Ok(self.client.request(request)??)
    }

    fn request_nodata(&self, request: proto::FileRequest) -> Result<(), Error> {
        let r = self.request(request)?;
        assert!(r == proto::FileReply::NoData, "Invalid reply variant");
        Ok(())
    }

    /// Read into buffer, returns number of bytes read. Zero means end of file.
    /// Reads at most `MAX_IO_BYTES` at a time.
    pub fn read(&self, buffer: &mut [u8]) -> Result<usize, Error> {
        let len = buffer.len().min(proto::MAX_IO_BYTES);
        let proto::FileReply::Read(data) = self.request(proto::FileRequest::Read(len as u64))?
        else {
            unreachable!("Invalid reply variant");
        };
        buffer[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }

    /// Writes all of the data
    pub fn write(&self, data: &[u8]) -> Result<(), Error> {
        for chunk in data.chunks(proto::MAX_IO_BYTES) {
            self.request_nodata(proto::FileRequest::Write(chunk.to_vec()))?;
        }
        Ok(())
    }

    /// Returns the new position from the start of the file
    pub fn seek(&self, pos: SeekFrom) -> Result<u64, Error> {
        let proto::FileReply::Position(p) = self.request(proto::FileRequest::Seek(pos))? else {
            unreachable!("Invalid reply variant");
        };
        Ok(p)
    }

    /// Truncate the file at the current position
    pub fn truncate(&self) -> Result<(), Error> {
        self.request_nodata(proto::FileRequest::Truncate)
    }

    pub fn flush(&self) -> Result<(), Error> {
        self.request_nodata(proto::FileRequest::Flush)
    }

    pub fn metadata(&self) -> Result<Metadata, Error> {
        let proto::FileReply::Metadata(m) = self.request(proto::FileRequest::Metadata)? else {
            unreachable!("Invalid reply variant");
        };
        Ok(m)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        if let Err(e) = self.request(proto::FileRequest::Close) {
            log::warn!("Closing file failed: {:?}", e);
        }
    }
}
