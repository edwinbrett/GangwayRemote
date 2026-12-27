// SFTP over the folder in SFTP_ROOT, whose home/user is the home folder. Some names are special,
// for what Windows can't store or a server shouldn't do:
//   `x@`       a link called x, to the path from the root that the file contains
//   `=`        a backslash in the name that the client sees
//   `locked`   may not be opened
//   `slow…`    takes 30 ms for each read
// Reads return less than what was asked for, as servers may.
use russh_sftp::{
    protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode},
    server::Handler,
};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

const MOST_READ: usize = 20_000;

enum Open {
    File { file: fs::File, slow: bool },
    Folder(Option<Vec<File>>),
}

pub struct Remote {
    root: PathBuf,
    open: HashMap<Vec<u8>, Open>,
    next: u32,
}

fn code(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

fn absolute(path: &str) -> String {
    let full = if path.starts_with('/') { path.to_string() } else { format!("/home/user/{path}") };
    let mut parts = Vec::new();
    for part in full.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

fn attributes(path: &PathBuf, link: bool) -> Result<FileAttributes, StatusCode> {
    let data = fs::metadata(path).map_err(code)?;
    let mode = if link { 0o120777 } else if data.is_dir() { 0o040755 } else { 0o100644 };
    let modified = data.modified().map_err(code)?.duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    let mut found = FileAttributes::empty();
    found.size = Some(data.len());
    found.permissions = Some(mode);
    found.atime = Some(modified);
    found.mtime = Some(modified);
    Ok(found)
}

impl Remote {
    pub fn new() -> Self {
        let root = std::env::var_os("SFTP_ROOT").expect("SFTP_ROOT").into();
        Self { root, open: HashMap::new(), next: 0 }
    }

    /// The local path, and whether it is a link itself.
    fn find(&self, path: &SftpString, follow: bool) -> (PathBuf, bool) {
        let path = absolute(&path.to_string());
        let parts: Vec<_> = path.split('/').filter(|p| !p.is_empty()).collect();
        let mut at = self.root.clone();
        for (i, part) in parts.iter().enumerate() {
            let name = part.replace('\\', "=");
            let link = at.join(format!("{name}@"));
            if link.exists() {
                if i + 1 == parts.len() && !follow {
                    return (link, true);
                }
                at = self.root.join(fs::read_to_string(link).unwrap());
            } else {
                at = at.join(name);
            }
        }
        (at, false)
    }

    fn keep(&mut self, id: u32, open: Open) -> Handle {
        self.next += 1;
        let handle = format!("h{}", self.next).into_bytes();
        self.open.insert(handle.clone(), open);
        Handle { id, handle: handle.into() }
    }
}

impl Handler for Remote {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        Ok(Name { id, files: vec![File::dummy(absolute(&path.to_string()))] })
    }

    async fn open(&mut self, id: u32, path: SftpString, flags: OpenFlags, _: FileAttributes) -> Result<Handle, StatusCode> {
        let slow = path.to_string().contains("/slow");
        let file = fs::OpenOptions::from(flags).open(self.find(&path, true).0).map_err(code)?;
        println!("sftp open {path} {flags:?}");
        Ok(self.keep(id, Open::File { file, slow }))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(handle.as_bytes()).map(|_| ok(id)).ok_or(StatusCode::Failure)
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, StatusCode> {
        let Some(Open::File { file, slow }) = self.open.get_mut(handle.as_bytes()) else { return Err(StatusCode::Failure) };
        if *slow {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let mut data = vec![0; (len as usize).min(MOST_READ)];
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        let n = file.read(&mut data).map_err(code)?;
        data.truncate(n);
        if n == 0 { Err(StatusCode::Eof) } else { Ok(Data { id, data }) }
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, StatusCode> {
        let Some(Open::File { file, .. }) = self.open.get_mut(handle.as_bytes()) else { return Err(StatusCode::Failure) };
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        file.write_all(&data).map_err(code)?;
        Ok(ok(id))
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: attributes(&self.find(&path, true).0, false)? })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let (path, link) = self.find(&path, false);
        Ok(Attrs { id, attrs: attributes(&path, link)? })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        if path.to_string().ends_with("/locked") {
            return Err(StatusCode::PermissionDenied);
        }
        let mut files = vec![File::new(".", FileAttributes::empty()), File::new("..", FileAttributes::empty())];
        for entry in fs::read_dir(self.find(&path, true).0).map_err(code)? {
            let entry = entry.map_err(code)?;
            let name = entry.file_name().to_string_lossy().replace('=', "\\");
            let link = name.ends_with('@');
            files.push(File::new(name.trim_end_matches('@').to_string(), attributes(&entry.path(), link)?));
        }
        Ok(self.keep(id, Open::Folder(Some(files))))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let Some(Open::Folder(files)) = self.open.get_mut(handle.as_bytes()) else { return Err(StatusCode::Failure) };
        files.take().map(|files| Name { id, files }).ok_or(StatusCode::Eof)
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, StatusCode> {
        fs::create_dir(self.find(&path, true).0).map(|_| ok(id)).map_err(code)
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        println!("sftp remove {path}");
        fs::remove_file(self.find(&path, false).0).map(|_| ok(id)).map_err(code)
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        fs::remove_dir(self.find(&path, false).0).map(|_| ok(id)).map_err(code)
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, StatusCode> {
        fs::rename(self.find(&from, false).0, self.find(&to, false).0).map(|_| ok(id)).map_err(code)
    }
}
