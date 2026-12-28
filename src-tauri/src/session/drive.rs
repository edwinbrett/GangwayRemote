//! Lets an RDP server use folders on this computer, as drives (MS-RDPEFS). The server is not
//! trusted: whatever it asks for has to be inside a folder that the user chose.

use std::{
    collections::HashMap,
    fs::{self, File, Metadata, OpenOptions, ReadDir},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ironrdp::pdu::PduResult;
use ironrdp_rdpdr::{
    pdu::{
        efs::*,
        esc::{ReturnCode, ScardCall, ScardIoCtlCode},
        RdpdrPdu,
    },
    Rdpdr, RdpdrBackend,
};
use ironrdp_svc::SvcMessage;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

/// Far more than a server opens, unless it does so on purpose.
const MAX_OPEN: usize = 10_000;
const MAX_READ: u32 = 16 << 20;

/// A folder that the server sees as a drive.
#[derive(Debug, Clone)]
pub struct Root {
    pub name: String,
    /// Without links in it, for comparing.
    path: PathBuf,
    read_only: bool,
}

impl Root {
    pub fn new(path: &Path, read_only: bool, taken: &[String]) -> io::Result<Self> {
        // Reading it finds out now if that isn't allowed.
        fs::read_dir(path)?;
        let base = match path.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            // "C:\" is the drive "C".
            None => {
                let text = path.to_string_lossy();
                let letter = text.split(':').next().filter(|l| l.len() == 1);
                letter.unwrap_or("Folder").into()
            }
        };
        let used = |name: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(name));
        let name = match used(&base) {
            false => base,
            true => (2..)
                .map(|n| format!("{base} {n}"))
                .find(|name| !used(name))
                .expect("endless"),
        };
        Ok(Self {
            name,
            path: fs::canonicalize(path)?,
            read_only,
        })
    }

    /// Where a path from the server is on this computer.
    fn resolve(&self, path: &str) -> Result<PathBuf> {
        let mut full = self.path.clone();
        for part in path.split(['\\', '/']).filter(|p| !p.is_empty()) {
            // Also keeps out `..`, other streams of a file, and names Windows can't open again.
            if part.ends_with(['.', ' ']) || part.chars().any(|c| c < ' ' || ":*?\"<>|".contains(c))
            {
                return Err(NtStatus::OBJECT_NAME_INVALID.into());
            }
            full.push(part);
        }
        // Links may lead out of the folder.
        let real = match fs::canonicalize(&full) {
            Ok(real) => real,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(&full).is_ok() {
                    return Err(NtStatus::ACCESS_DENIED.into());
                }
                let parent = full.parent().ok_or(NtStatus::OBJECT_PATH_NOT_FOUND)?;
                fs::canonicalize(parent).map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => NtStatus::OBJECT_PATH_NOT_FOUND.into(),
                    _ => Status::from(e),
                })?
            }
            Err(e) => return Err(e.into()),
        };
        if !real.starts_with(&self.path) {
            return Err(NtStatus::ACCESS_DENIED.into());
        }
        Ok(full)
    }
}

#[derive(Debug)]
struct Status(NtStatus);
type Result<T> = std::result::Result<T, Status>;

impl From<NtStatus> for Status {
    fn from(status: NtStatus) -> Self {
        Self(status)
    }
}

impl From<io::Error> for Status {
    fn from(e: io::Error) -> Self {
        use io::ErrorKind::*;
        // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION
        if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) {
            return Self(NtStatus::SHARING_VIOLATION);
        }
        Self(match e.kind() {
            NotFound => NtStatus::NO_SUCH_FILE,
            PermissionDenied => NtStatus::ACCESS_DENIED,
            AlreadyExists => NtStatus::OBJECT_NAME_COLLISION,
            StorageFull | QuotaExceeded => NtStatus::DISK_FULL,
            DirectoryNotEmpty => NtStatus::DIRECTORY_NOT_EMPTY,
            NotADirectory => NtStatus::NOT_A_DIRECTORY,
            IsADirectory => NtStatus::FILE_IS_A_DIRECTORY,
            ReadOnlyFilesystem => NtStatus::MEDIA_WRITE_PROTECTED,
            _ => NtStatus::UNSUCCESSFUL,
        })
    }
}

/// Files are read and written on a thread of their own, so a slow disk doesn't hold up the picture.
#[derive(Debug)]
struct Backend(mpsc::Sender<Option<ServerDriveIoRequest>>);
ironrdp_core::impl_as_any!(Backend);

impl RdpdrBackend for Backend {
    /// The server starts over.
    fn reset(&mut self) -> PduResult<()> {
        let _ = self.0.send(None);
        Ok(())
    }

    fn handle_server_device_announce_response(
        &mut self,
        _: ServerDeviceAnnounceResponse,
    ) -> PduResult<()> {
        Ok(())
    }

    fn handle_scard_call(
        &mut self,
        req: DeviceControlRequest<ScardIoCtlCode>,
        call: ScardCall,
    ) -> PduResult<Vec<SvcMessage>> {
        let response = call.error_response(req, ReturnCode::NoService);
        Ok(vec![RdpdrPdu::DeviceControlResponse(response).into()])
    }

    fn handle_drive_io_request(&mut self, req: ServerDriveIoRequest) -> PduResult<Vec<SvcMessage>> {
        let _ = self.0.send(Some(req));
        Ok(Vec::new())
    }
}

/// The channel for the server, and the answers to send to it.
pub fn start(roots: Vec<Root>, client: &str) -> (Rdpdr, UnboundedReceiver<SvcMessage>) {
    let (requests, incoming) = mpsc::channel();
    let (answers, outgoing) = unbounded_channel();
    let names = (1..).zip(roots.iter().map(|r| r.name.clone())).collect();
    std::thread::spawn(move || {
        let mut drives = Drives::new(roots);
        // Ends with the session.
        for request in incoming {
            match request {
                Some(request) => {
                    if answers.send(drives.answer(request).into()).is_err() {
                        break;
                    }
                }
                None => drives.open.clear(),
            }
        }
    });
    let channel = Rdpdr::new(Box::new(Backend(requests)), client.into()).with_drives(Some(names));
    (channel, outgoing)
}

struct Open {
    device: u32,
    path: PathBuf,
    /// `None` for folders, and for files opened only to look at or delete them.
    file: Option<File>,
    listing: Option<Listing>,
    delete: bool,
}

struct Listing {
    pattern: Vec<char>,
    /// `.` and `..`, which programs expect to find.
    dots: Vec<&'static str>,
    entries: ReadDir,
}

struct Drives {
    roots: Vec<Root>,
    open: HashMap<u32, Open>,
    next: u32,
}

impl Drives {
    fn new(roots: Vec<Root>) -> Self {
        Self {
            roots,
            open: HashMap::new(),
            next: 1,
        }
    }

    fn root(&self, device: u32) -> Result<&Root> {
        let index = (device as usize).wrapping_sub(1);
        self.roots
            .get(index)
            .ok_or(NtStatus::INVALID_PARAMETER.into())
    }

    fn opened(&mut self, request: &DeviceIoRequest) -> Result<&mut Open> {
        let open = self.open.get_mut(&request.file_id);
        open.filter(|o| o.device == request.device_id)
            .ok_or(NtStatus::INVALID_HANDLE.into())
    }

    /// One that may be changed.
    fn writable(&mut self, request: &DeviceIoRequest) -> Result<&mut Open> {
        if self.root(request.device_id)?.read_only {
            return Err(NtStatus::ACCESS_DENIED.into());
        }
        self.opened(request)
    }

    fn file(&mut self, request: &DeviceIoRequest) -> Result<&mut File> {
        let file = self.opened(request)?.file.as_mut();
        file.ok_or(NtStatus::ACCESS_DENIED.into())
    }

    fn answer(&mut self, request: ServerDriveIoRequest) -> RdpdrPdu {
        use ServerDriveIoRequest as Request;
        fn split<T>(result: Result<T>) -> (NtStatus, Option<T>) {
            match result {
                Ok(value) => (NtStatus::SUCCESS, Some(value)),
                Err(Status(status)) => (status, None),
            }
        }
        let reply = DeviceIoResponse::new;
        match request {
            Request::ServerCreateDriveRequest(r) => {
                let (status, made) = split(self.create(&r));
                let (file_id, information) = made.unwrap_or((0, Information::empty()));
                RdpdrPdu::DeviceCreateResponse(DeviceCreateResponse {
                    device_io_reply: reply(r.device_io_request, status),
                    file_id,
                    information,
                })
            }
            Request::DeviceCloseRequest(r) => {
                let (status, _) = split(self.close(&r.device_io_request));
                RdpdrPdu::DeviceCloseResponse(DeviceCloseResponse {
                    device_io_response: reply(r.device_io_request, status),
                })
            }
            Request::DeviceReadRequest(r) => {
                let (status, data) = split(self.read(&r));
                RdpdrPdu::DeviceReadResponse(DeviceReadResponse {
                    device_io_reply: reply(r.device_io_request, status),
                    read_data: data.unwrap_or_default(),
                })
            }
            Request::DeviceWriteRequest(r) => {
                let (status, written) = split(self.write(&r));
                RdpdrPdu::DeviceWriteResponse(DeviceWriteResponse {
                    device_io_reply: reply(r.device_io_request, status),
                    length: written.unwrap_or_default(),
                })
            }
            Request::DeviceFlushBuffersRequest(r) => {
                let flushed = self
                    .file(&r.device_io_request)
                    .and_then(|f| Ok(f.sync_all()?));
                RdpdrPdu::DeviceFlushBuffersResponse(DeviceFlushBuffersResponse {
                    device_io_response: reply(r.device_io_request, split(flushed).0),
                })
            }
            Request::ServerDriveQueryInformationRequest(r) => {
                let (status, buffer) = split(self.information(&r));
                RdpdrPdu::ClientDriveQueryInformationResponse(ClientDriveQueryInformationResponse {
                    device_io_response: reply(r.device_io_request, status),
                    buffer,
                })
            }
            Request::ServerDriveSetInformationRequest(r) => {
                let (status, _) = split(self.change(&r));
                RdpdrPdu::ClientDriveSetInformationResponse(
                    ClientDriveSetInformationResponse::new(&r, status).expect("came in a message"),
                )
            }
            Request::ServerDriveQueryDirectoryRequest(r) => {
                let (status, buffer) = split(self.list(&r));
                RdpdrPdu::ClientDriveQueryDirectoryResponse(ClientDriveQueryDirectoryResponse {
                    device_io_reply: reply(r.device_io_request, status),
                    buffer,
                })
            }
            Request::ServerDriveQueryVolumeInformationRequest(r) => {
                let (status, buffer) = split(self.volume(&r));
                RdpdrPdu::ClientDriveQueryVolumeInformationResponse(
                    ClientDriveQueryVolumeInformationResponse::new(
                        r.device_io_request,
                        status,
                        buffer,
                    ),
                )
            }
            Request::ServerDriveLockControlRequest(r) => {
                let (status, _) = split(self.lock(&r));
                RdpdrPdu::ClientDriveLockControlResponse(ClientDriveLockControlResponse::new(
                    r.device_io_request,
                    status,
                ))
            }
            // The server has to look again by itself then.
            Request::ServerDriveNotifyChangeDirectoryRequest(r) => {
                RdpdrPdu::ClientDriveNotifyChangeDirectoryResponse(
                    ClientDriveNotifyChangeDirectoryResponse::new(
                        r.device_io_request,
                        NtStatus::NOT_SUPPORTED,
                        Vec::new(),
                    ),
                )
            }
            Request::DeviceControlRequest(r) => RdpdrPdu::DeviceControlResponse(
                DeviceControlResponse::new(r, NtStatus::INVALID_DEVICE_REQUEST, None),
            ),
            Request::ServerDriveQuerySecurityRequest(r) => {
                RdpdrPdu::ClientDriveQuerySecurityResponse(ClientDriveQuerySecurityResponse {
                    device_io_response: reply(r.device_io_request, NtStatus::NOT_SUPPORTED),
                    security_descriptor: None,
                })
            }
            Request::ServerDriveSetSecurityRequest(r) => {
                RdpdrPdu::ClientDriveSetSecurityResponse(ClientDriveSetSecurityResponse {
                    device_io_response: reply(r.device_io_request, NtStatus::NOT_SUPPORTED),
                    length: 0,
                })
            }
        }
    }

    fn create(&mut self, r: &DeviceCreateRequest) -> Result<(u32, Information)> {
        type Access = DesiredAccess;
        type Disposition = CreateDisposition;
        let device = r.device_io_request.device_id;
        let root = self.root(device)?;
        let path = root.resolve(&r.path)?;
        let (exists, folder) = match fs::metadata(&path) {
            Ok(found) => (true, found.is_dir()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (false, false),
            Err(e) => return Err(e.into()),
        };
        let how = &r.create_disposition;
        let options = &r.create_options;
        let wants_folder = options.contains(CreateOptions::FILE_DIRECTORY_FILE);
        if exists {
            if *how == Disposition::FILE_CREATE {
                return Err(NtStatus::OBJECT_NAME_COLLISION.into());
            }
            if wants_folder && !folder {
                return Err(NtStatus::NOT_A_DIRECTORY.into());
            }
            if folder && options.contains(CreateOptions::FILE_NON_DIRECTORY_FILE) {
                return Err(NtStatus::FILE_IS_A_DIRECTORY.into());
            }
        } else if [Disposition::FILE_OPEN, Disposition::FILE_OVERWRITE].contains(how) {
            return Err(NtStatus::NO_SUCH_FILE.into());
        }
        let replace =
            exists && !folder && ![Disposition::FILE_OPEN, Disposition::FILE_OPEN_IF].contains(how);
        let write = !folder
            && r.desired_access.intersects(
                Access::FILE_WRITE_DATA_OR_FILE_ADD_FILE
                    | Access::FILE_APPEND_DATA_OR_FILE_ADD_SUBDIRECTORY
                    | Access::GENERIC_WRITE
                    | Access::GENERIC_ALL,
            );
        // As much as there is.
        let whatever = r.desired_access.contains(Access::MAXIMUM_ALLOWED);
        let read = whatever
            || r.desired_access.intersects(
                Access::FILE_READ_DATA_OR_FILE_LIST_DIRECTORY
                    | Access::FILE_EXECUTE
                    | Access::GENERIC_READ
                    | Access::GENERIC_EXECUTE
                    | Access::GENERIC_ALL,
            );
        let delete = options.contains(CreateOptions::FILE_DELETE_ON_CLOSE);
        if root.read_only && (!exists || replace || write || delete) {
            return Err(NtStatus::ACCESS_DENIED.into());
        }
        if delete && exists {
            deletable(root, &path)?;
        }
        if self.open.len() >= MAX_OPEN {
            return Err(NtStatus::INSUFFICIENT_RESOURCES.into());
        }
        let file = if folder {
            None
        } else if wants_folder {
            fs::create_dir(&path)?;
            None
        } else if read || write || replace || !exists {
            let open = |write: bool| {
                OpenOptions::new()
                    .read(read)
                    .write(write)
                    .create_new(!exists)
                    .truncate(replace)
                    .open(&path)
            };
            let changes = write || replace || !exists;
            Some(match open(changes || !root.read_only && whatever) {
                Err(_) if !changes && whatever => open(false)?,
                file => file?,
            })
        } else {
            None
        };
        while self.next == 0 || self.open.contains_key(&self.next) {
            self.next = self.next.wrapping_add(1);
        }
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        let open = Open {
            device,
            path,
            file,
            listing: None,
            delete,
        };
        self.open.insert(id, open);
        let done = match (exists, replace) {
            (false, _) => Information::FILE_CREATED,
            (_, true) if *how == Disposition::FILE_SUPERSEDE => Information::FILE_SUPERSEDED,
            (_, true) => Information::FILE_OVERWRITTEN,
            _ => Information::FILE_OPENED,
        };
        Ok((id, done))
    }

    fn close(&mut self, request: &DeviceIoRequest) -> Result<()> {
        self.opened(request)?;
        let closed = self.open.remove(&request.file_id).expect("found");
        drop(closed.file);
        if closed.delete {
            match fs::symlink_metadata(&closed.path)?.is_dir() {
                true => fs::remove_dir(&closed.path)?,
                false => fs::remove_file(&closed.path)?,
            }
        }
        Ok(())
    }

    fn read(&mut self, r: &DeviceReadRequest) -> Result<Vec<u8>> {
        let file = self.file(&r.device_io_request)?;
        file.seek(SeekFrom::Start(r.offset))?;
        let mut data = Vec::new();
        file.take(r.length.min(MAX_READ).into())
            .read_to_end(&mut data)?;
        Ok(data)
    }

    fn write(&mut self, r: &DeviceWriteRequest) -> Result<u32> {
        self.writable(&r.device_io_request)?;
        let file = self.file(&r.device_io_request)?;
        file.seek(match r.offset {
            u64::MAX => SeekFrom::End(0),
            offset => SeekFrom::Start(offset),
        })?;
        file.write_all(&r.write_data)?;
        Ok(r.write_data.len() as u32)
    }

    fn information(
        &mut self,
        r: &ServerDriveQueryInformationRequest,
    ) -> Result<FileInformationClass> {
        type Level = FileInformationClassLevel;
        let open = self.opened(&r.device_io_request)?;
        let found = match &open.file {
            Some(file) => file.metadata()?,
            None => fs::metadata(&open.path)?,
        };
        let [creation_time, last_access_time, last_write_time] = times(&found);
        Ok(match r.file_info_class_lvl {
            Level::FILE_BASIC_INFORMATION => FileInformationClass::Basic(FileBasicInformation {
                creation_time,
                last_access_time,
                last_write_time,
                change_time: last_write_time,
                file_attributes: attributes(&found),
            }),
            Level::FILE_STANDARD_INFORMATION => {
                FileInformationClass::Standard(FileStandardInformation {
                    allocation_size: size(&found),
                    end_of_file: size(&found),
                    number_of_links: 1,
                    delete_pending: u8::from(open.delete).into(),
                    directory: u8::from(found.is_dir()).into(),
                })
            }
            Level::FILE_ATTRIBUTE_TAG_INFORMATION => {
                FileInformationClass::AttributeTag(FileAttributeTagInformation {
                    file_attributes: attributes(&found),
                    reparse_tag: 0,
                })
            }
            _ => return Err(NtStatus::NOT_SUPPORTED.into()),
        })
    }

    fn change(&mut self, r: &ServerDriveSetInformationRequest) -> Result<()> {
        let request = &r.device_io_request;
        self.writable(request)?;
        let root = self.root(request.device_id)?.clone();
        let length = |n: i64| u64::try_from(n).map_err(|_| NtStatus::INVALID_PARAMETER);
        match &r.set_buffer {
            FileInformationClass::Basic(basic) => set_basic(&self.opened(request)?.path, basic)?,
            FileInformationClass::EndOfFile(to) => {
                self.file(request)?.set_len(length(to.end_of_file)?)?
            }
            FileInformationClass::Allocation(to) => {
                let length = length(to.allocation_size)?;
                let file = self.file(request)?;
                if length < file.metadata()?.len() {
                    file.set_len(length)?;
                }
            }
            FileInformationClass::Disposition(to) => {
                let open = self.opened(request)?;
                if to.delete_pending != 0 {
                    deletable(&root, &open.path)?;
                }
                open.delete = to.delete_pending != 0;
            }
            FileInformationClass::Rename(to) => {
                let target = root.resolve(&to.file_name)?;
                let open = self.opened(request)?;
                if open.path == root.path || target == root.path {
                    return Err(NtStatus::ACCESS_DENIED.into());
                }
                if let Ok(existing) = fs::symlink_metadata(&target) {
                    // Only the case of its own name may change.
                    let same = fs::canonicalize(&target)? == fs::canonicalize(&open.path)?;
                    let replace = to.replace_if_exists == Boolean::True && !existing.is_dir();
                    if !same && !replace {
                        return Err(NtStatus::OBJECT_NAME_COLLISION.into());
                    }
                }
                fs::rename(&open.path, &target)?;
                open.path = target;
            }
            _ => return Err(NtStatus::NOT_SUPPORTED.into()),
        }
        Ok(())
    }

    fn list(&mut self, r: &ServerDriveQueryDirectoryRequest) -> Result<FileInformationClass> {
        type Level = FileInformationClassLevel;
        let top = self.root(r.device_io_request.device_id)?.path.clone();
        let open = self.opened(&r.device_io_request)?;
        let first = r.initial_query != 0 || open.listing.is_none();
        if first {
            let pattern = r.path.rsplit('\\').next().unwrap_or_default();
            open.listing = Some(Listing {
                pattern: pattern.to_lowercase().chars().collect(),
                dots: if open.path == top {
                    Vec::new()
                } else {
                    vec!["..", "."]
                },
                entries: fs::read_dir(&open.path)?,
            });
        }
        let listing = open.listing.as_mut().expect("just set");
        let (name, found) = loop {
            if let Some(dot) = listing.dots.pop() {
                if matches(&listing.pattern, dot) {
                    break (dot.to_owned(), fs::metadata(&open.path)?);
                }
                continue;
            }
            let Some(entry) = listing.entries.next() else {
                return Err(match first {
                    true => NtStatus::NO_SUCH_FILE.into(),
                    false => NtStatus::NO_MORE_FILES.into(),
                });
            };
            // Gone already, or with a name the server couldn't use.
            let Some((name, found)) = entry
                .ok()
                .and_then(|e| Some((e.file_name().into_string().ok()?, e.metadata().ok()?)))
            else {
                continue;
            };
            if matches(&listing.pattern, &name) {
                break (name, found);
            }
        };
        let [made, used, written] = times(&found);
        let (size, attributes) = (size(&found), attributes(&found));
        Ok(match r.file_info_class_lvl {
            Level::FILE_BOTH_DIRECTORY_INFORMATION => {
                FileInformationClass::BothDirectory(FileBothDirectoryInformation::new(
                    made, used, written, written, size, attributes, name,
                ))
            }
            Level::FILE_FULL_DIRECTORY_INFORMATION => {
                FileInformationClass::FullDirectory(FileFullDirectoryInformation::new(
                    made, used, written, written, size, attributes, name,
                ))
            }
            Level::FILE_DIRECTORY_INFORMATION => FileInformationClass::Directory(
                FileDirectoryInformation::new(made, used, written, written, size, attributes, name),
            ),
            Level::FILE_NAMES_INFORMATION => {
                FileInformationClass::Names(FileNamesInformation::new(name))
            }
            _ => return Err(NtStatus::NOT_SUPPORTED.into()),
        })
    }

    fn volume(
        &self,
        r: &ServerDriveQueryVolumeInformationRequest,
    ) -> Result<FileSystemInformationClass> {
        type Level = FileSystemInformationClassLevel;
        const UNIT: u64 = 4096;
        let root = self.root(r.device_io_request.device_id)?;
        let units = || -> Result<[i64; 3]> {
            let space = space(&root.path)?;
            Ok(space.map(|bytes| (bytes / UNIT) as i64))
        };
        Ok(match r.fs_info_class_lvl {
            Level::FILE_FS_VOLUME_INFORMATION => {
                FileSystemInformationClass::FileFsVolumeInformation(FileFsVolumeInformation {
                    volume_creation_time: times(&fs::metadata(&root.path)?)[0],
                    volume_serial_number: r.device_io_request.device_id,
                    supports_objects: Boolean::False,
                    volume_label: root.name.as_str().into(),
                })
            }
            Level::FILE_FS_SIZE_INFORMATION => {
                let [free, total, _] = units()?;
                FileSystemInformationClass::FileFsSizeInformation(FileFsSizeInformation {
                    total_alloc_units: total,
                    available_alloc_units: free,
                    sectors_per_alloc_unit: 8,
                    bytes_per_sector: 512,
                })
            }
            Level::FILE_FS_FULL_SIZE_INFORMATION => {
                let [free, total, all_free] = units()?;
                FileSystemInformationClass::FileFsFullSizeInformation(FileFsFullSizeInformation {
                    total_alloc_units: total,
                    caller_available_alloc_units: free,
                    actual_available_alloc_units: all_free,
                    sectors_per_alloc_unit: 8,
                    bytes_per_sector: 512,
                })
            }
            Level::FILE_FS_ATTRIBUTE_INFORMATION => {
                let mut flags = FileSystemAttributes::FILE_UNICODE_ON_DISK
                    | FileSystemAttributes::FILE_CASE_PRESERVED_NAMES;
                flags.set(FileSystemAttributes::FILE_READ_ONLY_VOLUME, root.read_only);
                FileSystemInformationClass::FileFsAttributeInformation(FileFsAttributeInformation {
                    file_system_attributes: flags,
                    max_component_name_len: 255,
                    // With FAT32, Explorer wouldn't copy files over 4 GB.
                    file_system_name: "NTFS".into(),
                })
            }
            Level::FILE_FS_DEVICE_INFORMATION => {
                let mut flags = Characteristics::empty();
                flags.set(Characteristics::FILE_READ_ONLY_DEVICE, root.read_only);
                FileSystemInformationClass::FileFsDeviceInformation(FileFsDeviceInformation {
                    // FILE_DEVICE_DISK
                    device_type: 7,
                    characteristics: flags,
                })
            }
            _ => return Err(NtStatus::NOT_SUPPORTED.into()),
        })
    }

    fn lock(&mut self, r: &ServerDriveLockControlRequest) -> Result<()> {
        let file = self.file(&r.device_io_request)?;
        for lock in &r.locks {
            set_lock(file, r.operation, lock)?;
        }
        Ok(())
    }
}

fn deletable(root: &Root, path: &Path) -> Result<()> {
    if path == root.path {
        return Err(NtStatus::ACCESS_DENIED.into());
    }
    let found = fs::symlink_metadata(path)?;
    if found.is_dir() {
        if fs::read_dir(path)?.next().is_some() {
            return Err(NtStatus::DIRECTORY_NOT_EMPTY.into());
        }
    } else if found.permissions().readonly() {
        return Err(NtStatus::ACCESS_DENIED.into());
    }
    Ok(())
}

/// 1601 to 1970, in 100 ns as Windows counts.
const EPOCH: i64 = 116_444_736_000_000_000;

fn to_windows(time: SystemTime) -> i64 {
    let ticks = |d: Duration| (d.as_nanos() / 100) as i64;
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => EPOCH + ticks(after),
        Err(before) => EPOCH - ticks(before.duration()),
    }
}

/// `None` for 0 and below, which mean not to change it.
fn from_windows(time: i64) -> Option<SystemTime> {
    if time <= 0 {
        return None;
    }
    let ticks = time.abs_diff(EPOCH);
    let since = Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100);
    match time < EPOCH {
        true => UNIX_EPOCH.checked_sub(since),
        false => UNIX_EPOCH.checked_add(since),
    }
}

/// Created, last used, last written.
fn times(found: &Metadata) -> [i64; 3] {
    let written = found.modified().unwrap_or(UNIX_EPOCH);
    [
        to_windows(found.created().unwrap_or(written)),
        to_windows(found.accessed().unwrap_or(written)),
        to_windows(written),
    ]
}

fn size(found: &Metadata) -> i64 {
    match found.is_dir() {
        true => 0,
        false => found.len() as i64,
    }
}

/// Those that mean something elsewhere. Links and files that are only online look like any other.
const PLAIN: FileAttributes = FileAttributes::FILE_ATTRIBUTE_READONLY
    .union(FileAttributes::FILE_ATTRIBUTE_HIDDEN)
    .union(FileAttributes::FILE_ATTRIBUTE_SYSTEM)
    .union(FileAttributes::FILE_ATTRIBUTE_ARCHIVE);

fn attributes(found: &Metadata) -> FileAttributes {
    #[cfg(windows)]
    let (bits, folder) = {
        use std::os::windows::fs::MetadataExt;
        let bits = found.file_attributes();
        // Links to folders too.
        (bits, bits & 0x10 != 0)
    };
    #[cfg(not(windows))]
    let (bits, folder) = (u32::from(found.permissions().readonly()), found.is_dir());
    let mut out = FileAttributes::from_bits_retain(bits & PLAIN.bits());
    if folder {
        out |= FileAttributes::FILE_ATTRIBUTE_DIRECTORY;
    }
    if out.is_empty() {
        out = FileAttributes::FILE_ATTRIBUTE_NORMAL;
    }
    out
}

/// With the wildcards of Windows, which writes `<`, `>` and `"` for some uses of `*`, `?` and `.`.
fn matches(pattern: &[char], name: &str) -> bool {
    if pattern.is_empty() || pattern == ['*', '.', '*'] {
        return true;
    }
    let name: Vec<char> = name.to_lowercase().chars().collect();
    // Where to go on from if the rest doesn't match: after the last `*`, one character later.
    let (mut p, mut n, mut back) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some('*' | '<') => {
                back = Some((p + 1, n));
                p += 1;
            }
            Some(c) if matches!(c, '?' | '>') || *c == name[n] || (*c == '"' && name[n] == '.') => {
                p += 1;
                n += 1;
            }
            _ => match back {
                Some((after, at)) => {
                    back = Some((after, at + 1));
                    (p, n) = (after, at + 1);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| "*<>\"".contains(*c))
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Free for this user, in total, and free for everyone.
#[cfg(windows)]
fn space(path: &Path) -> io::Result<[u64; 3]> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut out = [0u64; 3];
    let [mine, total, all] = &mut out;
    // SAFETY: the path ends in a zero, and the numbers outlive the call.
    match unsafe { GetDiskFreeSpaceExW(wide(path).as_ptr(), mine, total, all) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(out),
    }
}

/// Not known, so say that there is enough.
#[cfg(not(windows))]
fn space(_: &Path) -> io::Result<[u64; 3]> {
    Ok([1 << 40, 1 << 41, 1 << 40])
}

#[cfg(windows)]
fn set_basic(path: &Path, basic: &FileBasicInformation) -> io::Result<()> {
    use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_WRITE_ATTRIBUTES,
    };
    let made = from_windows(basic.creation_time);
    let used = from_windows(basic.last_access_time);
    let written = from_windows(basic.last_write_time);
    if made.or(used).or(written).is_some() {
        let mut new = fs::FileTimes::new();
        if let Some(made) = made {
            new = new.set_created(made);
        }
        if let Some(used) = used {
            new = new.set_accessed(used);
        }
        if let Some(written) = written {
            new = new.set_modified(written);
        }
        OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            // Needed to open a folder.
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?
            .set_times(new)?;
    }
    if !basic.file_attributes.is_empty() {
        let bits = match basic.file_attributes.bits() & PLAIN.bits() {
            0 => FILE_ATTRIBUTE_NORMAL,
            bits => bits,
        };
        // SAFETY: the path ends in a zero.
        if unsafe { SetFileAttributesW(wide(path).as_ptr(), bits) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn set_basic(path: &Path, basic: &FileBasicInformation) -> io::Result<()> {
    match from_windows(basic.last_write_time) {
        Some(written) => File::open(path)?.set_modified(written),
        None => Ok(()),
    }
}

#[cfg(windows)]
fn set_lock(file: &File, operation: LockOperation, lock: &RdpLockInfo) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Storage::FileSystem::{
            LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
        },
        System::IO::OVERLAPPED,
    };
    let (low, high) = (lock.length as u32, (lock.length >> 32) as u32);
    let mut at = OVERLAPPED::default();
    at.Anonymous.Anonymous.Offset = lock.offset as u32;
    at.Anonymous.Anonymous.OffsetHigh = (lock.offset >> 32) as u32;
    let handle = file.as_raw_handle();
    // Not waiting for it, as that would hold up everything else.
    let flags = match operation {
        LockOperation::Exclusive => LOCKFILE_FAIL_IMMEDIATELY | LOCKFILE_EXCLUSIVE_LOCK,
        _ => LOCKFILE_FAIL_IMMEDIATELY,
    };
    // SAFETY: the handle is open, and isn't for overlapped use, so the calls are done on return.
    let done = unsafe {
        match operation {
            LockOperation::Shared | LockOperation::Exclusive => {
                LockFileEx(handle, flags, 0, low, high, &mut at)
            }
            _ => UnlockFileEx(handle, 0, low, high, &mut at),
        }
    };
    match done {
        0 => Err(NtStatus::LOCK_NOT_GRANTED.into()),
        _ => Ok(()),
    }
}

#[cfg(not(windows))]
fn set_lock(_: &File, _: LockOperation, _: &RdpLockInfo) -> Result<()> {
    Err(NtStatus::NOT_SUPPORTED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome<T> = std::result::Result<T, NtStatus>;

    struct Temp(PathBuf);
    impl Temp {
        /// A folder "shared", with a file next to it that must stay out of reach.
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("gangway-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(dir.join("shared").join("Sub")).unwrap();
            fs::write(dir.join("shared").join("Hello.txt"), "hello").unwrap();
            fs::write(dir.join("secret.txt"), "secret").unwrap();
            Self(dir)
        }
        fn drives(&self, read_only: bool) -> Drives {
            let root = Root::new(&self.0.join("shared"), read_only, &[]);
            Drives::new(vec![root.unwrap()])
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn io(file_id: u32) -> DeviceIoRequest {
        DeviceIoRequest {
            device_id: 1,
            file_id,
            completion_id: 0,
            major_function: MajorFunction::Create,
            minor_function: MinorFunction::from(0),
        }
    }

    fn open(
        drives: &mut Drives,
        path: &str,
        desired_access: DesiredAccess,
        create_disposition: CreateDisposition,
        create_options: CreateOptions,
    ) -> Outcome<u32> {
        let request = DeviceCreateRequest {
            device_io_request: io(0),
            desired_access,
            allocation_size: 0,
            file_attributes: FileAttributes::empty(),
            shared_access: SharedAccess::empty(),
            create_disposition,
            create_options,
            path: path.into(),
        };
        drives.create(&request).map(|made| made.0).map_err(|e| e.0)
    }

    fn look(drives: &mut Drives, path: &str) -> Outcome<u32> {
        let (how, options) = (CreateDisposition::FILE_OPEN, CreateOptions::empty());
        open(drives, path, DesiredAccess::GENERIC_READ, how, options)
    }

    fn make(drives: &mut Drives, path: &str) -> Outcome<u32> {
        let access = DesiredAccess::GENERIC_READ | DesiredAccess::GENERIC_WRITE;
        let (how, options) = (CreateDisposition::FILE_CREATE, CreateOptions::empty());
        open(drives, path, access, how, options)
    }

    fn change(drives: &mut Drives, id: u32, to: FileInformationClass) -> Outcome<()> {
        let request = ServerDriveSetInformationRequest {
            device_io_request: io(id),
            set_buffer: to,
        };
        drives.change(&request).map_err(|e| e.0)
    }

    fn rename(drives: &mut Drives, id: u32, to: &str) -> Outcome<()> {
        let to = FileRenameInformation {
            replace_if_exists: Boolean::False,
            file_name: to.into(),
        };
        change(drives, id, FileInformationClass::Rename(to))
    }

    fn delete(drives: &mut Drives, id: u32) -> Outcome<()> {
        let to = FileDispositionInformation { delete_pending: 1 };
        change(drives, id, FileInformationClass::Disposition(to))
    }

    fn write(drives: &mut Drives, id: u32, offset: u64, data: &str) -> Outcome<u32> {
        let request = DeviceWriteRequest {
            device_io_request: io(id),
            offset,
            write_data: data.into(),
        };
        drives.write(&request).map_err(|e| e.0)
    }

    fn list(drives: &mut Drives, folder: &str, pattern: &str) -> Vec<String> {
        let id = look(drives, folder).unwrap();
        let mut names = Vec::new();
        loop {
            let request = ServerDriveQueryDirectoryRequest {
                device_io_request: io(id),
                file_info_class_lvl: FileInformationClassLevel::FILE_NAMES_INFORMATION,
                initial_query: names.is_empty().into(),
                path: format!("{folder}\\{pattern}"),
            };
            match drives.list(&request) {
                Ok(FileInformationClass::Names(n)) => names.push(n.file_name),
                Ok(_) => panic!("wrong kind"),
                Err(_) => break,
            }
        }
        names.sort();
        names
    }

    #[test]
    fn nothing_outside_the_folder_can_be_reached() {
        let temp = Temp::new();
        let mut drives = temp.drives(false);
        let outside = temp.0.join("secret.txt");
        for path in [
            "\\..\\secret.txt",
            "\\Sub\\..\\..\\secret.txt",
            "/../secret.txt",
            "..",
            "\\.. \\secret.txt",
            "\\Hello.txt:stream",
            outside.to_str().unwrap(),
        ] {
            assert!(look(&mut drives, path).is_err(), "{path}");
            assert!(make(&mut drives, path).is_err(), "{path}");
        }
        let id = look(&mut drives, "\\Hello.txt").unwrap();
        let out = rename(&mut drives, id, "\\..\\out.txt");
        assert_eq!(out, Err(NtStatus::OBJECT_NAME_INVALID));
        let top = look(&mut drives, "\\").unwrap();
        assert_eq!(delete(&mut drives, top), Err(NtStatus::ACCESS_DENIED));
        assert_eq!(
            rename(&mut drives, top, "\\x"),
            Err(NtStatus::ACCESS_DENIED)
        );
        assert_eq!(fs::read(outside).unwrap(), b"secret");
    }

    #[cfg(windows)]
    #[test]
    fn links_that_lead_out_are_not_followed() {
        let temp = Temp::new();
        let mut drives = temp.drives(false);
        // Unlike other links, junctions need no special rights.
        let link = |name: &str, to: PathBuf| {
            let link = temp.0.join("shared").join(name);
            let mut command = std::process::Command::new("cmd");
            command.args(["/c", "mklink", "/J"]).arg(link).arg(to);
            assert!(command.output().unwrap().status.success());
        };
        link("out", temp.0.clone());
        link("in", temp.0.join("shared").join("Sub"));
        link("gone", temp.0.join("missing"));
        let denied = Err(NtStatus::ACCESS_DENIED);
        assert_eq!(look(&mut drives, "\\out\\secret.txt"), denied);
        assert_eq!(look(&mut drives, "\\out"), denied);
        assert_eq!(make(&mut drives, "\\out\\new.txt"), denied);
        assert_eq!(make(&mut drives, "\\gone"), denied);
        assert!(make(&mut drives, "\\in\\new.txt").is_ok());
    }

    #[test]
    fn a_folder_to_read_from_can_not_be_changed() {
        let temp = Temp::new();
        let mut drives = temp.drives(true);
        let denied = Err(NtStatus::ACCESS_DENIED);
        assert_eq!(make(&mut drives, "\\new.txt"), denied);
        let access = DesiredAccess::MAXIMUM_ALLOWED | DesiredAccess::DELETE;
        let (how, options) = (CreateDisposition::FILE_OPEN, CreateOptions::empty());
        let id = open(
            &mut drives,
            "\\Hello.txt",
            access.clone(),
            how.clone(),
            options.clone(),
        )
        .unwrap();
        assert_eq!(delete(&mut drives, id), Err(NtStatus::ACCESS_DENIED));
        assert_eq!(rename(&mut drives, id, "\\x"), Err(NtStatus::ACCESS_DENIED));
        assert_eq!(write(&mut drives, id, 0, "x"), denied);
        for how in [
            CreateDisposition::FILE_SUPERSEDE,
            CreateDisposition::FILE_OVERWRITE_IF,
        ] {
            let access = DesiredAccess::GENERIC_READ;
            let replaced = open(
                &mut drives,
                "\\Hello.txt",
                access.clone(),
                how.clone(),
                options.clone(),
            );
            assert_eq!(replaced, denied);
        }
        let (how, options) = (
            CreateDisposition::FILE_OPEN,
            CreateOptions::FILE_DELETE_ON_CLOSE,
        );
        let deleted = open(
            &mut drives,
            "\\Hello.txt",
            access.clone(),
            how.clone(),
            options.clone(),
        );
        assert_eq!(deleted, denied);
        let kept = fs::read(temp.0.join("shared").join("Hello.txt"));
        assert_eq!(kept.unwrap(), b"hello");
    }

    #[test]
    fn files_and_folders_are_made_changed_and_deleted() {
        let temp = Temp::new();
        let shared = temp.0.join("shared");
        let mut drives = temp.drives(false);
        let taken = Err(NtStatus::OBJECT_NAME_COLLISION);
        let id = make(&mut drives, "\\Sub\\a.txt").unwrap();
        assert_eq!(make(&mut drives, "\\Sub\\a.txt"), taken);
        assert_eq!(write(&mut drives, id, 0, "one"), Ok(3));
        assert_eq!(write(&mut drives, id, u64::MAX, " two"), Ok(4));
        let read = DeviceReadRequest {
            device_io_request: io(id),
            length: 100,
            offset: 4,
        };
        assert_eq!(drives.read(&read).unwrap(), b"two");
        let time = to_windows(UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        let basic = FileInformationClass::Basic(FileBasicInformation {
            creation_time: 0,
            last_access_time: -1,
            last_write_time: time,
            change_time: 0,
            file_attributes: FileAttributes::FILE_ATTRIBUTE_ARCHIVE,
        });
        assert_eq!(change(&mut drives, id, basic), Ok(()));
        let clash = rename(&mut drives, id, "\\Hello.txt");
        assert_eq!(clash, Err(NtStatus::OBJECT_NAME_COLLISION));
        assert_eq!(rename(&mut drives, id, "\\b.txt"), Ok(()));
        assert!(drives.close(&io(id)).is_ok());
        assert_eq!(fs::read(shared.join("b.txt")).unwrap(), b"one two");
        assert_eq!(times(&fs::metadata(shared.join("b.txt")).unwrap())[2], time);

        let folder = look(&mut drives, "\\Sub").unwrap();
        let inner = make(&mut drives, "\\Sub\\c").unwrap();
        let full = delete(&mut drives, folder);
        assert_eq!(full, Err(NtStatus::DIRECTORY_NOT_EMPTY));
        assert_eq!(delete(&mut drives, inner), Ok(()));
        assert!(drives.close(&io(inner)).is_ok());
        assert_eq!(delete(&mut drives, folder), Ok(()));
        assert!(drives.close(&io(folder)).is_ok());
        assert!(!shared.join("Sub").exists());
        assert!(drives.close(&io(folder)).is_err());
    }

    #[test]
    fn lists_what_matches() {
        let temp = Temp::new();
        let mut drives = temp.drives(false);
        assert_eq!(list(&mut drives, "", "*"), ["Hello.txt", "Sub"]);
        assert_eq!(list(&mut drives, "", "h*.TXT"), ["Hello.txt"]);
        assert!(list(&mut drives, "", "nothing").is_empty());
        assert_eq!(list(&mut drives, "\\Sub", "*"), [".", ".."]);
        let matches =
            |pattern: &str, name| super::matches(&pattern.chars().collect::<Vec<_>>(), name);
        assert!(matches("*.*", "no extension"));
        assert!(matches("a?c", "ABC") && !matches("a?c", "abbc"));
        assert!(matches("<\"txt", "a.b.txt") && !matches("<\"txt", "a.txt.b"));
        assert!(matches("*a*b", "xaxbxb") && !matches("*a*b", "xaxbx"));
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_part_is_locked_for_others() {
        let temp = Temp::new();
        let mut drives = temp.drives(false);
        let access = DesiredAccess::GENERIC_READ | DesiredAccess::GENERIC_WRITE;
        let (how, options) = (CreateDisposition::FILE_OPEN, CreateOptions::empty());
        let [a, b] = [0; 2].map(|_| {
            open(
                &mut drives,
                "\\Hello.txt",
                access.clone(),
                how.clone(),
                options.clone(),
            )
            .unwrap()
        });
        let mut lock = |id, operation| {
            let request = ServerDriveLockControlRequest {
                device_io_request: io(id),
                operation,
                wait: true,
                locks: vec![RdpLockInfo {
                    length: 2,
                    offset: 1,
                }],
            };
            drives.lock(&request).map_err(|e| e.0)
        };
        assert_eq!(lock(a, LockOperation::Exclusive), Ok(()));
        assert_eq!(
            lock(b, LockOperation::Shared),
            Err(NtStatus::LOCK_NOT_GRANTED)
        );
        assert_eq!(lock(a, LockOperation::Unlock), Ok(()));
        assert_eq!(lock(b, LockOperation::Exclusive), Ok(()));
    }

    #[test]
    fn names_are_told_apart() {
        let temp = Temp::new();
        let taken = ["Shared".to_string(), "shared 2".to_string()];
        let root = Root::new(&temp.0.join("shared"), false, &taken).unwrap();
        assert_eq!(root.name, "shared 3");
        if cfg!(windows) {
            assert_eq!(Root::new(Path::new("C:\\"), true, &[]).unwrap().name, "C");
        }
    }
}
