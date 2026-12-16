//! Request handling for filesystem-wide and per-file requests

use alloc::vec::Vec;
use hashbrown::HashMap;

use fatfs::{Read, Seek, Write};

use libd7::d7abi::MintPermissions;
use libd7::fs::ipc_protocol::{
    self as proto, DirEntry, EntryKind, FileReply, FileRequest, MAX_IO_BYTES, Metadata,
    OpenOptions,
};
use libd7::ipc::Receiver;

use crate::cursor::{DiskCursor, DiskCursorIoError};

pub type Fs = fatfs::FileSystem<DiskCursor>;
type FsFile =
    fatfs::File<'static, DiskCursor, fatfs::DefaultTimeProvider, fatfs::LossyOemCpConverter>;
type FsDir =
    fatfs::Dir<'static, DiskCursor, fatfs::DefaultTimeProvider, fatfs::LossyOemCpConverter>;
type FsError = fatfs::Error<DiskCursorIoError>;

/// Open file id, the badge of its sender
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(u64);

struct OpenFile {
    file: FsFile,
    options: OpenOptions,
}

pub struct FsServer {
    fs: &'static Fs,
    files: HashMap<FileId, OpenFile>,
    next_id: u64,
    /// Receiver of the `FsFile` server, only for minting file senders
    file_minter: Option<Receiver>,
}

fn convert_error(error: FsError) -> proto::Error {
    use proto::Error as E;
    match error {
        FsError::NotFound => E::NotFound,
        FsError::AlreadyExists => E::AlreadyExists,
        FsError::InvalidInput => E::InvalidInput,
        FsError::DirectoryIsNotEmpty => E::DirectoryNotEmpty,
        FsError::NotEnoughSpace => E::NotEnoughSpace,
        FsError::InvalidFileNameLength | FsError::UnsupportedFileNameCharacter => {
            E::InvalidFileName
        },
        other => {
            log::error!("Filesystem error: {:?}", other);
            E::Io
        },
    }
}

/// fatfs reports "wrong entry type" as InvalidInput, give it a more specific meaning
fn convert_error_or(error: FsError, invalid_input: proto::Error) -> proto::Error {
    match error {
        FsError::InvalidInput => invalid_input,
        other => convert_error(other),
    }
}

/// Paths are always relative to the root, leading and trailing slashes are ignored
fn normalize(path: &str) -> &str {
    path.trim_matches('/')
}

fn entry_metadata(
    entry: &fatfs::DirEntry<'_, DiskCursor, fatfs::DefaultTimeProvider, fatfs::LossyOemCpConverter>,
) -> Metadata {
    if entry.is_dir() {
        Metadata {
            kind: EntryKind::Dir,
            size: 0,
        }
    } else {
        Metadata {
            kind: EntryKind::File,
            size: entry.len(),
        }
    }
}

/// File size, keeping the cursor position intact
fn file_size(file: &mut FsFile) -> Result<u64, FsError> {
    let pos = file.seek(fatfs::SeekFrom::Current(0))?;
    let size = file.seek(fatfs::SeekFrom::End(0))?;
    file.seek(fatfs::SeekFrom::Start(pos))?;
    Ok(size)
}

impl FsServer {
    pub fn new(fs: &'static Fs) -> Self {
        Self {
            fs,
            files: HashMap::new(),
            // Zero is `PUBLIC_BADGE`, reserved for the public sender
            next_id: 1,
            file_minter: None,
        }
    }

    /// Set the receiver of the `FsFile` server, before any files are opened
    pub fn set_file_minter(&mut self, minter: Receiver) {
        self.file_minter = Some(minter);
    }

    fn open_dir(&self, path: &str) -> Result<FsDir, proto::Error> {
        let path = normalize(path);
        if path.is_empty() {
            Ok(self.fs.root_dir())
        } else {
            self.fs
                .root_dir()
                .open_dir(path)
                .map_err(|e| convert_error_or(e, proto::Error::NotADirectory))
        }
    }

    fn metadata(&self, path: &str) -> Result<Metadata, proto::Error> {
        let path = normalize(path);
        let (parent, name) = match path.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None if path.is_empty() => {
                return Ok(Metadata {
                    kind: EntryKind::Dir,
                    size: 0,
                });
            },
            None => ("", path),
        };

        for entry in self.open_dir(parent)?.iter() {
            let entry = entry.map_err(convert_error)?;
            // FAT names are case-insensitive
            if entry.file_name().eq_ignore_ascii_case(name) {
                return Ok(entry_metadata(&entry));
            }
        }
        Err(proto::Error::NotFound)
    }

    pub fn fs_request(&mut self, request: proto::Request) -> Result<proto::Reply, proto::Error> {
        use proto::{Reply, Request};

        let root = self.fs.root_dir();
        match request {
            Request::OpenFile(path, options) => self.open_file(&path, options),
            Request::RemoveFile(path) => {
                let path = normalize(&path);
                // Make sure it's a file
                let _ = root
                    .open_file(path)
                    .map_err(|e| convert_error_or(e, proto::Error::IsADirectory))?;
                root.remove(path).map_err(convert_error)?;
                Ok(Reply::NoData)
            },
            Request::CreateDir(path) => {
                let path = normalize(&path);
                if path.is_empty() {
                    return Err(proto::Error::AlreadyExists);
                }
                // fatfs create_dir opens existing directories, so check first
                match self.metadata(path) {
                    Ok(_) => return Err(proto::Error::AlreadyExists),
                    Err(proto::Error::NotFound) => {},
                    Err(e) => return Err(e),
                }
                root.create_dir(path).map_err(convert_error)?;
                Ok(Reply::NoData)
            },
            Request::RemoveDir(path) => {
                let path = normalize(&path);
                if path.is_empty() {
                    return Err(proto::Error::PermissionDenied);
                }
                // Make sure it's a directory
                let _ = self.open_dir(path)?;
                root.remove(path).map_err(convert_error)?;
                Ok(Reply::NoData)
            },
            Request::ReadDir(path) => {
                let mut entries = Vec::new();
                for entry in self.open_dir(&path)?.iter() {
                    let entry = entry.map_err(convert_error)?;
                    let name = entry.file_name();
                    if name == "." || name == ".." {
                        continue;
                    }
                    entries.push(DirEntry {
                        metadata: entry_metadata(&entry),
                        name,
                    });
                }
                Ok(Reply::DirEntries(entries))
            },
            Request::Metadata(path) => Ok(Reply::Metadata(self.metadata(&path)?)),
            Request::Rename { from, to } => {
                // TODO: fatfs docs warn that renaming an open file can corrupt the filesystem
                let (from, to) = (normalize(&from), normalize(&to));
                if from.is_empty() || to.is_empty() {
                    return Err(proto::Error::InvalidInput);
                }
                root.rename(from, &root, to).map_err(convert_error)?;
                Ok(Reply::NoData)
            },
        }
    }

    fn open_file(
        &mut self, path: &str, mut options: OpenOptions,
    ) -> Result<proto::Reply, proto::Error> {
        if options.contains(OpenOptions::APPEND) {
            options |= OpenOptions::WRITE;
        }
        let writable = options.contains(OpenOptions::WRITE);
        let needs_write = OpenOptions::CREATE | OpenOptions::CREATE_NEW | OpenOptions::TRUNCATE;
        if !options.intersects(OpenOptions::READ | OpenOptions::WRITE)
            || (options.intersects(needs_write) && !writable)
        {
            return Err(proto::Error::InvalidInput);
        }

        let path = normalize(path);
        if path.is_empty() {
            return Err(proto::Error::IsADirectory);
        }

        let root = self.fs.root_dir();
        let existing = match root.open_file(path) {
            Ok(file) => Some(file),
            Err(FsError::NotFound) => None,
            Err(e) => return Err(convert_error_or(e, proto::Error::IsADirectory)),
        };

        let mut file = match existing {
            Some(_) if options.contains(OpenOptions::CREATE_NEW) => {
                return Err(proto::Error::AlreadyExists);
            },
            Some(file) => file,
            None if options.intersects(OpenOptions::CREATE | OpenOptions::CREATE_NEW) => {
                root.create_file(path).map_err(convert_error)?
            },
            None => return Err(proto::Error::NotFound),
        };

        if options.contains(OpenOptions::TRUNCATE) {
            file.truncate().map_err(convert_error)?;
        }

        let id = FileId(self.next_id);
        // Not duplicable: copies would share the badge, i.e. the file
        let tx = self
            .file_minter
            .as_ref()
            .expect("FsFile server not set up")
            .mint(id.0, MintPermissions::Transfer)
            .map_err(|e| {
                log::error!("Unable to mint a file sender: {:?}", e);
                proto::Error::Io
            })?;
        self.next_id += 1;
        self.files.insert(id, OpenFile { file, options });

        log::debug!("Opened {:?} as {:?} ({:?})", path, id, options);
        Ok(proto::Reply::Opened { file: tx })
    }

    /// A request to an open file, identified by the badge of its sender
    pub fn file_event(
        &mut self, badge: u64, request: FileRequest,
    ) -> Result<FileReply, proto::Error> {
        let id = FileId(badge);
        let Some(open) = self.files.get_mut(&id) else {
            log::warn!("Request to unknown file {:?}", id);
            return Err(proto::Error::InvalidInput);
        };

        if let FileRequest::Close = request {
            let mut open = self.files.remove(&id).unwrap();
            if let Err(e) = open.file.flush() {
                log::error!("Flushing file on close failed: {:?}", e);
            }
            log::debug!("Closed {:?}", id);
            Ok(FileReply::NoData)
        } else {
            Self::file_request(open, request)
        }
    }

    fn file_request(open: &mut OpenFile, request: FileRequest) -> Result<FileReply, proto::Error> {
        let readable = open.options.contains(OpenOptions::READ);
        let writable = open.options.contains(OpenOptions::WRITE);
        let file = &mut open.file;

        match request {
            FileRequest::Read(n) => {
                if !readable {
                    return Err(proto::Error::PermissionDenied);
                }
                let mut buffer = vec![0u8; (n as usize).min(MAX_IO_BYTES)];
                // A single read may stop at a cluster boundary, so fill as much as possible
                let mut filled = 0;
                while filled < buffer.len() {
                    let r = file.read(&mut buffer[filled..]).map_err(convert_error)?;
                    if r == 0 {
                        break;
                    }
                    filled += r;
                }
                buffer.truncate(filled);
                Ok(FileReply::Read(buffer))
            },
            FileRequest::Write(data) => {
                if !writable {
                    return Err(proto::Error::PermissionDenied);
                }
                if open.options.contains(OpenOptions::APPEND) {
                    file.seek(fatfs::SeekFrom::End(0)).map_err(convert_error)?;
                }
                if data.len() > MAX_IO_BYTES {
                    return Err(proto::Error::InvalidInput);
                }
                if !data.is_empty() {
                    file.write_all(&data).map_err(convert_error)?;
                }
                Ok(FileReply::NoData)
            },
            FileRequest::Seek(pos) => {
                let pos = match pos {
                    proto::SeekFrom::Start(v) => fatfs::SeekFrom::Start(v),
                    proto::SeekFrom::End(v) => fatfs::SeekFrom::End(v),
                    proto::SeekFrom::Current(v) => fatfs::SeekFrom::Current(v),
                };
                Ok(FileReply::Position(file.seek(pos).map_err(convert_error)?))
            },
            FileRequest::Truncate => {
                if !writable {
                    return Err(proto::Error::PermissionDenied);
                }
                file.truncate().map_err(convert_error)?;
                Ok(FileReply::NoData)
            },
            FileRequest::Flush => {
                file.flush().map_err(convert_error)?;
                Ok(FileReply::NoData)
            },
            FileRequest::Metadata => Ok(FileReply::Metadata(Metadata {
                kind: EntryKind::File,
                size: file_size(file).map_err(convert_error)?,
            })),
            FileRequest::Close => unreachable!("Handled by caller"),
        }
    }
}
