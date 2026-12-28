//! Files on SSH servers, over SFTP on the connection that the terminal already has.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

use futures_util::{stream, StreamExt, TryStreamExt};
use russh::{client::Handle, ChannelMsg};
use russh_sftp::{
    client::{error::Error as SftpError, RawSftpSession},
    protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode},
};
use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{oneshot, Notify, Semaphore},
};

use super::{ssh::Client, SessionEvent, SessionIo, Sessions};

/// Every server accepts blocks of this size.
const BLOCK: usize = 32 * 1024;
/// Blocks asked for at once, so that a slow answer doesn't leave the line idle.
const BLOCKS_AT_ONCE: usize = 64;
const FILES_AT_ONCE: usize = 4;
const TRANSFERS_AT_ONCE: usize = 2;

type Sftp = Arc<RawSftpSession>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    name: String,
    /// Also true for a link to a folder.
    folder: bool,
    link: bool,
    size: u64,
    /// Seconds since 1970.
    modified: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// Absolute, whatever was asked for.
    path: String,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferState {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    id: String,
    name: String,
    upload: bool,
    state: TransferState,
    done: u64,
    total: u64,
    error: Option<String>,
    /// The file or folder on this computer.
    local: String,
    /// The folder on the server.
    remote: String,
}

enum Work {
    Upload { local: PathBuf, folder: String },
    Download { remote: String, folder: PathBuf },
}

pub struct Files {
    io: SessionIo,
    handle: Arc<Handle<Client>>,
    /// Opened when files are first asked for.
    sftp: tokio::sync::Mutex<Option<Sftp>>,
    transfers: Mutex<HashMap<String, Arc<Notify>>>,
    slots: Semaphore,
    ended: AtomicBool,
}

/// Offers a session's files to the UI until it is dropped.
pub struct Shared(Arc<Files>);

pub fn share(io: &SessionIo, handle: Arc<Handle<Client>>) -> Shared {
    let files = Arc::new(Files {
        io: io.clone(),
        handle,
        sftp: Default::default(),
        transfers: Default::default(),
        slots: Semaphore::new(TRANSFERS_AT_ONCE),
        ended: AtomicBool::new(false),
    });
    let sessions = io.app.state::<Sessions>();
    let mut all = sessions.files.lock().unwrap();
    all.insert(io.id.clone(), files.clone());
    Shared(files)
}

impl Drop for Shared {
    fn drop(&mut self) {
        let files = &self.0;
        files.ended.store(true, Ordering::Relaxed);
        let sessions = files.io.app.state::<Sessions>();
        sessions.files.lock().unwrap().remove(&files.io.id);
        for cancel in files.transfers.lock().unwrap().values() {
            cancel.notify_one();
        }
    }
}

fn explain(error: SftpError) -> String {
    match error {
        SftpError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => "It doesn't exist on the server.".into(),
            StatusCode::PermissionDenied => "You don't have permission.".into(),
            StatusCode::OpUnsupported => "The server doesn't support this.".into(),
            code => match status.error_message.trim() {
                "" | "Failure" => "The server couldn't do this.".into(),
                message => format!("The server reported: {message} ({code})"),
            },
        },
        SftpError::Timeout => "The server didn't answer in time.".into(),
        _ => "The connection was lost.".into(),
    }
}

fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// A name from a server, made safe to create on this computer. It can't leave its folder, and
/// Windows can store it.
pub fn safe_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    safe.truncate(safe.trim_end_matches(['.', ' ']).len());
    let stem = safe.split('.').next().unwrap_or("").trim_end();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || ["COM", "LPT"].iter().any(|d| {
            stem.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(d)) && stem.chars().count() == 4
        });
    if safe.is_empty() || device {
        safe.insert(0, '_');
    }
    safe
}

/// `name.txt`, then `name (1).txt` and so on.
fn numbered(path: &Path, n: usize) -> PathBuf {
    if n == 0 {
        return path.into();
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match path.extension() {
        Some(extension) => format!("{stem} ({n}).{}", extension.to_string_lossy()),
        None => format!("{stem} ({n})"),
    };
    path.with_file_name(name)
}

/// Held to claim a name or to finish a file under it. Otherwise one download could find a name free,
/// another finish under it, and the first then replace that.
static NAMES: Mutex<()> = Mutex::new(());

fn finish(part: &Path, path: &Path) -> std::io::Result<()> {
    let _names = NAMES.lock().unwrap();
    std::fs::rename(part, path)
}

/// Claims a name that isn't taken, by creating the file that the download is written to first.
fn reserve(wanted: &Path) -> Result<(PathBuf, PathBuf, std::fs::File), String> {
    let _names = NAMES.lock().unwrap();
    for n in 0..10_000 {
        let path = numbered(wanted, n);
        let mut part = path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        if path.exists() {
            continue;
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
        {
            Ok(file) => return Ok((path, part, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{} can't be created: {e}", path.display())),
        }
    }
    Err(format!("{} already exists.", wanted.display()))
}

fn reserve_folder(wanted: &Path) -> Result<PathBuf, String> {
    for n in 0..10_000 {
        let path = numbered(wanted, n);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{} can't be created: {e}", path.display())),
        }
    }
    Err(format!("{} already exists.", wanted.display()))
}

enum Partial {
    Local(PathBuf),
    Remote(String),
}

/// Reports a transfer to its tab, and remembers unfinished files.
struct Progress {
    io: SessionIo,
    transfer: Mutex<(Transfer, Instant)>,
    partial: Mutex<HashMap<String, Partial>>,
}

impl Progress {
    fn change(&self, now: bool, change: impl FnOnce(&mut Transfer)) {
        let mut held = self.transfer.lock().unwrap();
        change(&mut held.0);
        if now || held.1.elapsed() > Duration::from_millis(100) {
            held.1 = Instant::now();
            self.io.event(SessionEvent::Transfer(held.0.clone()));
        }
    }

    fn add(&self, bytes: usize) {
        self.change(false, |t| t.done += bytes as u64);
    }

    fn begin(&self, partial: Partial) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.partial.lock().unwrap().insert(id.clone(), partial);
        id
    }

    fn complete(&self, id: &str) {
        self.partial.lock().unwrap().remove(id);
    }
}

async fn read_block(sftp: Sftp, handle: SftpHandle, offset: u64) -> Result<Vec<u8>, String> {
    let mut block = Vec::new();
    // Servers may send less than was asked for.
    while block.len() < BLOCK {
        let at = offset + block.len() as u64;
        match sftp
            .read(handle.clone(), at, (BLOCK - block.len()) as u32)
            .await
        {
            Ok(data) if data.data.is_empty() => break,
            Ok(data) => block.extend(data.data),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => break,
            Err(e) => return Err(explain(e)),
        }
    }
    Ok(block)
}

async fn download_file(
    sftp: Sftp,
    remote: String,
    wanted: PathBuf,
    attributes: FileAttributes,
    progress: Arc<Progress>,
) -> Result<PathBuf, String> {
    let failed = |e: std::io::Error| format!("{} can't be saved: {e}", wanted.display());
    let handle = sftp
        .open(remote.as_str(), OpenFlags::READ, FileAttributes::empty())
        .await
        .map_err(|e| format!("{}: {}", base_name(&remote), explain(e)))?
        .handle;
    let (path, part, file) = reserve(&wanted)?;
    let partial = progress.begin(Partial::Local(part.clone()));
    let mut file = tokio::fs::File::from_std(file);
    // Small files don't need many requests. Files such as those in /proc claim to be empty.
    let at_once = (attributes.size.unwrap_or(0) / BLOCK as u64 + 2).min(BLOCKS_AT_ONCE as u64);
    let copy = async {
        let requests = (0u64..).map(|n| read_block(sftp.clone(), handle.clone(), n * BLOCK as u64));
        let mut blocks = stream::iter(requests).buffered(at_once as usize);
        while let Some(block) = blocks.next().await {
            let block = block?;
            file.write_all(&block).await.map_err(failed)?;
            progress.add(block.len());
            if block.len() < BLOCK {
                break;
            }
        }
        file.flush().await.map_err(failed)
    };
    let copied = copy.await;
    let _ = sftp.close(handle).await;
    copied?;
    let file = file.into_std().await;
    if let Some(seconds) = attributes.mtime {
        let _ = file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.into()));
    }
    drop(file);
    finish(&part, &path).map_err(failed)?;
    progress.complete(&partial);
    Ok(path)
}

async fn upload_file(
    sftp: Sftp,
    local: PathBuf,
    remote: String,
    progress: Arc<Progress>,
) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{} can't be read: {e}", local.display());
    let refused = |e| format!("{}: {}", base_name(&remote), explain(e));
    let file = tokio::fs::File::open(&local).await.map_err(failed)?;
    let existed = sftp.lstat(remote.as_str()).await.is_ok();
    // Written in place, which keeps the owner and permissions of a file that is replaced.
    let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    let handle = sftp
        .open(remote.as_str(), flags, FileAttributes::empty())
        .await
        .map_err(refused)?
        .handle;
    let partial = (!existed).then(|| progress.begin(Partial::Remote(remote.clone())));
    let blocks = stream::try_unfold((file, 0u64), |(mut file, offset)| async move {
        let mut block = vec![0; BLOCK];
        let mut length = 0;
        while length < BLOCK {
            match file.read(&mut block[length..]).await? {
                0 => break,
                n => length += n,
            }
        }
        block.truncate(length);
        let next = offset + length as u64;
        Ok::<_, std::io::Error>((length > 0).then_some(((offset, block), (file, next))))
    });
    let copied = blocks
        .map(|block| {
            let (sftp, handle) = (sftp.clone(), handle.clone());
            let block = block.map_err(failed);
            async move {
                let (offset, data) = block?;
                let length = data.len();
                sftp.write(handle, offset, data).await.map_err(explain)?;
                Ok::<_, String>(length)
            }
        })
        .buffer_unordered(BLOCKS_AT_ONCE)
        .try_for_each(|length| {
            progress.add(length);
            std::future::ready(Ok(()))
        })
        .await;
    let closed = sftp.close(handle).await;
    copied?;
    // Some servers only notice a full disk now.
    closed.map_err(refused)?;
    if let Some(partial) = partial {
        progress.complete(&partial);
    }
    Ok(())
}

struct Found {
    /// Names from the starting folder down.
    names: Vec<String>,
    attributes: FileAttributes,
    folder: bool,
}

async fn read_folder(sftp: &Sftp, path: &str) -> Result<Vec<(String, FileAttributes)>, String> {
    let handle = sftp.opendir(path).await.map_err(explain)?.handle;
    let mut found = Vec::new();
    let result = loop {
        match sftp.readdir(handle.clone()).await {
            Ok(names) => found.extend(
                names
                    .files
                    .into_iter()
                    .map(|f| (f.filename.to_string(), f.attrs))
                    .filter(|(name, _)| name != "." && name != ".."),
            ),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => break Ok(found),
            Err(e) => break Err(explain(e)),
        }
    };
    let _ = sftp.close(handle).await;
    result
}

/// Everything below a folder, parents first. Links to folders are left out, as they may lead
/// back up. `follow` looks up what links to files point at.
async fn walk(sftp: &Sftp, root: &str, follow: bool) -> Result<Vec<Found>, String> {
    let mut found = Vec::new();
    let mut open = vec![(root.to_string(), Vec::new())];
    while let Some((path, names)) = open.pop() {
        for (name, mut attributes) in read_folder(sftp, &path).await? {
            let child = join(&path, &name);
            let names: Vec<String> = names.iter().cloned().chain([name]).collect();
            if attributes.file_type().is_symlink() && follow {
                match sftp.stat(child.as_str()).await {
                    Ok(target) if !target.attrs.is_dir() => attributes = target.attrs,
                    _ => continue,
                }
            }
            let folder = attributes.is_dir();
            if folder {
                open.push((child, names.clone()));
            }
            found.push(Found {
                names,
                attributes,
                folder,
            });
        }
    }
    Ok(found)
}

/// Folders and files below a local folder, parents first, with sizes.
fn walk_local(root: &Path) -> std::io::Result<Vec<(PathBuf, Option<u64>)>> {
    let mut found = Vec::new();
    let mut open = vec![root.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                found.push((path.clone(), None));
                open.push(path);
            } else if let Ok(data) = std::fs::metadata(&path) {
                if data.is_file() {
                    found.push((path, Some(data.len())));
                }
            }
        }
    }
    Ok(found)
}

async fn make_folder(sftp: &Sftp, path: &str) -> Result<(), String> {
    match sftp.mkdir(path, FileAttributes::empty()).await {
        Ok(_) => Ok(()),
        // Uploading into a folder that is already there adds to it.
        Err(e) => match sftp.stat(path).await {
            Ok(found) if found.attrs.is_dir() => Ok(()),
            _ => Err(format!("{}: {}", base_name(path), explain(e))),
        },
    }
}

async fn upload(
    sftp: Sftp,
    local: PathBuf,
    folder: String,
    progress: Arc<Progress>,
) -> Result<(), String> {
    let unreadable = |e: std::io::Error| format!("{} can't be read: {e}", local.display());
    let name = local.file_name().ok_or("This can't be uploaded.")?;
    let remote = join(&folder, &name.to_string_lossy());
    let data = tokio::fs::metadata(&local).await.map_err(unreadable)?;
    if !data.is_dir() {
        progress.change(true, |t| t.total = data.len());
        return upload_file(sftp, local.clone(), remote, progress).await;
    }
    let root = local.clone();
    let found = tokio::task::spawn_blocking(move || walk_local(&root))
        .await
        .map_err(|e| e.to_string())?
        .map_err(unreadable)?;
    let total = found.iter().filter_map(|(_, size)| *size).sum();
    progress.change(true, |t| t.total = total);
    make_folder(&sftp, &remote).await?;
    let mut files = Vec::new();
    for (path, size) in found {
        let mut target = remote.clone();
        for part in path.strip_prefix(&local).into_iter().flatten() {
            target = join(&target, &part.to_string_lossy());
        }
        if size.is_some() {
            files.push(upload_file(sftp.clone(), path, target, progress.clone()));
        } else {
            make_folder(&sftp, &target).await?;
        }
    }
    stream::iter(files)
        .buffer_unordered(FILES_AT_ONCE)
        .try_collect()
        .await
}

/// Returns where it was saved.
async fn download(
    sftp: Sftp,
    remote: String,
    folder: PathBuf,
    progress: Arc<Progress>,
) -> Result<PathBuf, String> {
    let wanted = folder.join(safe_name(base_name(&remote)));
    let attributes = sftp.stat(remote.as_str()).await.map_err(explain)?.attrs;
    if !attributes.is_dir() {
        progress.change(true, |t| t.total = attributes.size.unwrap_or(0));
        return download_file(sftp, remote, wanted, attributes, progress).await;
    }
    let found = walk(&sftp, &remote, true).await?;
    let sizes = found.iter().filter(|f| !f.folder);
    let total = sizes.filter_map(|f| f.attributes.size).sum();
    progress.change(true, |t| t.total = total);
    let root = reserve_folder(&wanted)?;
    let mut files = Vec::new();
    for item in found {
        let path = item.names.iter().fold(remote.clone(), |p, n| join(&p, n));
        let local = item
            .names
            .iter()
            .fold(root.clone(), |p, n| p.join(safe_name(n)));
        if item.folder {
            std::fs::create_dir_all(&local)
                .map_err(|e| format!("{} can't be created: {e}", local.display()))?;
        } else {
            let (sftp, progress) = (sftp.clone(), progress.clone());
            files.push(download_file(sftp, path, local, item.attributes, progress));
        }
    }
    stream::iter(files)
        .buffer_unordered(FILES_AT_ONCE)
        .try_for_each(|_| std::future::ready(Ok(())))
        .await?;
    Ok(root)
}

impl Files {
    async fn sftp(&self) -> Result<Sftp, String> {
        let mut open = self.sftp.lock().await;
        if let Some(sftp) = &*open {
            return Ok(sftp.clone());
        }
        let lost = |_: russh::Error| "The connection was lost.".to_string();
        let mut channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(|e| format!("The server didn't open a channel for files: {e}"))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(lost)?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure | ChannelMsg::Close) | None => {
                    return Err("This server doesn't offer file transfer (SFTP).".into())
                }
                Some(_) => {}
            }
        }
        let sftp = Arc::new(RawSftpSession::new(channel.into_stream()));
        // Long, because many blocks wait their turn on a slow line. Keepalives notice a dead one.
        sftp.set_timeout(600);
        sftp.init().await.map_err(explain)?;
        *open = Some(sftp.clone());
        Ok(sftp)
    }

    async fn list(&self, path: &str) -> Result<Listing, String> {
        let sftp = self.sftp().await?;
        let path = if path.is_empty() { "." } else { path };
        let real = match sftp.realpath(path).await {
            Ok(names) => names.files.into_iter().next(),
            Err(e) => {
                // A broken channel is opened again next time.
                if !matches!(e, SftpError::Status(_)) {
                    *self.sftp.lock().await = None;
                }
                return Err(explain(e));
            }
        };
        let path = real.map_or(path.to_string(), |f| f.filename.to_string());
        let entries = stream::iter(read_folder(&sftp, &path).await?)
            .map(|(name, mut attributes)| {
                let (sftp, target) = (sftp.clone(), join(&path, &name));
                async move {
                    let link = attributes.file_type().is_symlink();
                    if link {
                        // A broken link keeps its own details.
                        if let Ok(found) = sftp.stat(target).await {
                            attributes = found.attrs;
                        }
                    }
                    Entry {
                        name,
                        folder: attributes.is_dir(),
                        link,
                        size: attributes.size.unwrap_or(0),
                        modified: attributes.mtime,
                    }
                }
            })
            .buffered(16)
            .collect()
            .await;
        Ok(Listing { path, entries })
    }

    /// Deletes a file, or a folder with everything in it. Links are deleted, never followed.
    async fn remove(&self, path: &str) -> Result<(), String> {
        let sftp = self.sftp().await?;
        let failed = |path: &str, e| format!("{}: {}", base_name(path), explain(e));
        let found = sftp.lstat(path).await.map_err(|e| failed(path, e))?;
        if !found.attrs.is_dir() {
            let removed = sftp.remove(path).await;
            return removed.map(drop).map_err(|e| failed(path, e));
        }
        for item in walk(&sftp, path, false).await?.iter().rev() {
            let child = item.names.iter().fold(path.to_string(), |p, n| join(&p, n));
            let removed = if item.folder {
                sftp.rmdir(child.as_str()).await
            } else {
                sftp.remove(child.as_str()).await
            };
            removed.map_err(|e| failed(&child, e))?;
        }
        let removed = sftp.rmdir(path).await;
        removed.map(drop).map_err(|e| failed(path, e))
    }

    fn start(self: Arc<Self>, work: Work) {
        let id = uuid::Uuid::new_v4().to_string();
        let (name, upload_it, local, remote) = match &work {
            Work::Upload { local, folder } => {
                let name = local.file_name().unwrap_or_default().to_string_lossy();
                (name.into(), true, local.clone(), folder.clone())
            }
            Work::Download { remote, folder } => {
                let name = base_name(remote).to_string();
                (name, false, folder.clone(), remote.clone())
            }
        };
        let transfer = Transfer {
            id: id.clone(),
            name,
            upload: upload_it,
            state: TransferState::Queued,
            done: 0,
            total: 0,
            error: None,
            local: local.to_string_lossy().into(),
            remote,
        };
        let progress = Arc::new(Progress {
            io: self.io.clone(),
            transfer: Mutex::new((transfer, Instant::now())),
            partial: Default::default(),
        });
        progress.change(true, |_| {});
        let cancel = Arc::new(Notify::new());
        let mut transfers = self.transfers.lock().unwrap();
        transfers.insert(id.clone(), cancel.clone());
        drop(transfers);

        let files = self;
        tauri::async_runtime::spawn(async move {
            let work = async {
                let _slot = files.slots.acquire().await.map_err(|e| e.to_string())?;
                progress.change(true, |t| t.state = TransferState::Running);
                let sftp = files.sftp().await?;
                match work {
                    Work::Upload { local, folder } => {
                        upload(sftp, local, folder, progress.clone()).await?;
                        Ok(None)
                    }
                    Work::Download { remote, folder } => {
                        let saved = download(sftp, remote, folder, progress.clone()).await?;
                        Ok(Some(saved))
                    }
                }
            };
            let result: Option<Result<Option<PathBuf>, String>> = tokio::select! {
                result = work => Some(result),
                _ = cancel.notified() => None,
            };
            files.transfers.lock().unwrap().remove(&id);
            if !matches!(result, Some(Ok(_))) {
                files.tidy(&progress).await;
            }
            let ended = files.ended.load(Ordering::Relaxed);
            progress.change(true, |t| match result {
                Some(Ok(saved)) => {
                    t.state = TransferState::Done;
                    if let Some(saved) = saved {
                        t.local = saved.to_string_lossy().into();
                    }
                }
                None if !ended => t.state = TransferState::Cancelled,
                other => {
                    t.state = TransferState::Failed;
                    let error = other.and_then(Result::err);
                    t.error = Some(error.unwrap_or("The connection ended.".into()));
                }
            });
        });
    }

    /// Deletes files that were only partly copied.
    async fn tidy(&self, progress: &Progress) {
        let partial: Vec<Partial> = {
            let mut partial = progress.partial.lock().unwrap();
            partial.drain().map(|(_, p)| p).collect()
        };
        for partial in partial {
            match partial {
                Partial::Local(path) => {
                    let _ = std::fs::remove_file(path);
                }
                Partial::Remote(path) if !self.ended.load(Ordering::Relaxed) => {
                    if let Ok(sftp) = self.sftp().await {
                        let _ = sftp.remove(path).await;
                    }
                }
                Partial::Remote(_) => {}
            }
        }
    }
}

fn files(app: &AppHandle, id: &str) -> Result<Arc<Files>, String> {
    let sessions = app.state::<Sessions>();
    let found = sessions.files.lock().unwrap().get(id).cloned();
    found.ok_or("This session isn't connected.".into())
}

/// An empty path is the user's home folder.
#[tauri::command]
pub async fn files_list(app: AppHandle, id: String, path: String) -> Result<Listing, String> {
    files(&app, &id)?.list(&path).await
}

#[tauri::command]
pub async fn files_make_folder(app: AppHandle, id: String, path: String) -> Result<(), String> {
    let sftp = files(&app, &id)?.sftp().await?;
    if sftp.lstat(path.as_str()).await.is_ok() {
        return Err(format!("\"{}\" already exists.", base_name(&path)));
    }
    let made = sftp.mkdir(path, FileAttributes::empty()).await;
    made.map(drop).map_err(explain)
}

#[tauri::command]
pub async fn files_rename(
    app: AppHandle,
    id: String,
    from: String,
    to: String,
) -> Result<(), String> {
    let sftp = files(&app, &id)?.sftp().await?;
    // Some servers would replace it without a word.
    if sftp.lstat(to.as_str()).await.is_ok() {
        return Err(format!("\"{}\" already exists.", base_name(&to)));
    }
    let renamed = sftp.rename(from, to).await;
    renamed.map(drop).map_err(explain)
}

#[tauri::command]
pub async fn files_delete(app: AppHandle, id: String, paths: Vec<String>) -> Result<(), String> {
    let files = files(&app, &id)?;
    for path in paths {
        files.remove(&path).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn files_upload(
    app: AppHandle,
    id: String,
    paths: Vec<PathBuf>,
    folder: String,
) -> Result<(), String> {
    let files = files(&app, &id)?;
    for local in paths {
        let folder = folder.clone();
        files.clone().start(Work::Upload { local, folder });
    }
    Ok(())
}

/// Saves to the Downloads folder unless another is given.
#[tauri::command]
pub async fn files_download(
    app: AppHandle,
    id: String,
    paths: Vec<String>,
    folder: Option<PathBuf>,
) -> Result<(), String> {
    let files = files(&app, &id)?;
    let folder = match (folder, std::env::var_os("GANGWAY_DOWNLOADS")) {
        (Some(folder), _) => folder,
        (None, Some(folder)) => folder.into(),
        (None, None) => app
            .path()
            .download_dir()
            .map_err(|_| "This computer has no Downloads folder.")?,
    };
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("{} can't be used: {e}", folder.display()))?;
    for remote in paths {
        let folder = folder.clone();
        files.clone().start(Work::Download { remote, folder });
    }
    Ok(())
}

#[tauri::command]
pub async fn files_cancel(app: AppHandle, id: String, transfer: String) -> Result<(), String> {
    if let Some(cancel) = files(&app, &id)?.transfers.lock().unwrap().get(&transfer) {
        cancel.notify_one();
    }
    Ok(())
}

/// Shows a downloaded file in the system's file manager.
#[tauri::command]
pub async fn show_local(path: PathBuf) -> Result<(), String> {
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())
}

/// Lets the user choose files to upload. Empty if they cancel.
#[tauri::command]
pub async fn pick_files(window: WebviewWindow) -> Result<Vec<PathBuf>, String> {
    let (tx, rx) = oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Upload files")
        .pick_files(|files| drop(tx.send(files)));
    let files = rx.await.ok().flatten().unwrap_or_default();
    let paths = files.into_iter().map(|f| f.into_path());
    paths.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pick_folder(window: WebviewWindow) -> Result<Option<PathBuf>, String> {
    let (tx, rx) = oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Download to")
        .pick_folder(|folder| drop(tx.send(folder)));
    let folder = rx.await.ok().flatten().map(|f| f.into_path());
    folder.transpose().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_servers_stay_in_their_folder() {
        for (name, safe) in [
            ("notes.txt", "notes.txt"),
            ("..\\..\\evil.exe", ".._.._evil.exe"),
            ("..", "_"),
            (".", "_"),
            ("", "_"),
            ("C:\\x", "C__x"),
            ("file:stream", "file_stream"),
            ("trailing. ", "trailing"),
            ("con.txt", "_con.txt"),
            ("COM1", "_COM1"),
            ("common", "common"),
            (".bashrc", ".bashrc"),
            ("a\nb", "a_b"),
            ("émile", "émile"),
        ] {
            assert_eq!(safe_name(name), safe, "{name:?}");
            let joined = Path::new("base").join(safe_name(name));
            assert_eq!(joined.parent(), Some(Path::new("base")), "{name:?}");
        }
    }

    #[test]
    fn existing_files_are_never_replaced() {
        let folder = std::env::temp_dir().join(format!("sm-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let wanted = folder.join("a.tar");
        let (first, part, _file) = reserve(&wanted).unwrap();
        assert_eq!((&first, part), (&wanted, folder.join("a.tar.part")));
        // Still being written.
        assert_eq!(reserve(&wanted).unwrap().0, folder.join("a (1).tar"));
        std::fs::write(&first, "done").unwrap();
        assert_eq!(reserve(&wanted).unwrap().0, folder.join("a (2).tar"));
        assert_eq!(reserve_folder(&folder.join("d")).unwrap(), folder.join("d"));
        let second = reserve_folder(&folder.join("d")).unwrap();
        assert_eq!(second, folder.join("d (1)"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn downloads_that_end_as_others_start_keep_every_file() {
        let folder = std::env::temp_dir().join(format!("sm-race-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let wanted = folder.join("a.txt");
        std::thread::scope(|threads| {
            for _ in 0..8 {
                threads.spawn(|| {
                    for _ in 0..40 {
                        let (path, part, file) = reserve(&wanted).unwrap();
                        drop(file);
                        finish(&part, &path).unwrap();
                    }
                });
            }
        });
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 320);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn joins_and_splits_remote_paths() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/home/ana/", "x"), "/home/ana/x");
        assert_eq!(base_name("/home/ana/"), "ana");
        assert_eq!(base_name("/"), "");
    }
}
