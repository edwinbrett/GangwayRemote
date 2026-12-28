//! Reading and replacing a file that other computers use too, on a network drive or in a folder
//! that OneDrive or something like it keeps the same everywhere.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

use super::vault::random_name;

/// How long to wait for someone else who is saving.
const PATIENCE: Duration = Duration::from_secs(5);

/// Changes whenever the file does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp(SystemTime, u64);

pub fn stamp(path: &Path) -> io::Result<Stamp> {
    let data = fs::metadata(path)?;
    Ok(Stamp(data.modified()?, data.len()))
}

/// Tries again while another program, such as a virus scanner or OneDrive, has the file.
fn retry<T>(mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        match work() {
            Err(e) if busy(&e) && Instant::now() < end => sleep(Duration::from_millis(50)),
            result => return result,
        }
    }
}

fn busy(e: &io::Error) -> bool {
    // On Windows, being used by another program or about to be deleted.
    e.kind() == io::ErrorKind::PermissionDenied || cfg!(windows) && e.raw_os_error() == Some(32)
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    retry(|| fs::read(path))
}

/// Names that start like this aren't copied by OneDrive.
fn beside(path: &Path, end: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("~${name}{end}"))
}

/// Held while reading, merging and replacing, so that two computers don't do so at once. The system
/// lets go of it if this computer or the network fails. It means nothing to OneDrive, where the
/// history of each copy has to do.
pub struct Lock(#[allow(dead_code)] fs::File);

pub fn lock(path: &Path) -> io::Result<Lock> {
    let path = beside(path, ".lock");
    let end = Instant::now() + PATIENCE;
    loop {
        match try_lock(&path) {
            Ok(file) => return Ok(Lock(file)),
            // Without the right to write here, this never works.
            Err(e) if e.kind() == io::ErrorKind::NotFound || Instant::now() > end => return Err(e),
            Err(_) => sleep(Duration::from_millis(60)),
        }
    }
}

#[cfg(windows)]
fn try_lock(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const HIDDEN: u32 = 2;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .access_mode(WRITE_AND_DELETE)
        .share_mode(0)
        .custom_flags(DELETE_ON_CLOSE)
        .attributes(HIDDEN)
        .open(path)
}

#[cfg(not(windows))]
fn try_lock(path: &Path) -> io::Result<fs::File> {
    // Stays behind, because deleting it could let two in at once.
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

/// Puts a whole new file in its place, so that nobody ever reads half of one.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = beside(path, &format!(".{}.tmp", random_name()));
    let write = || -> io::Result<()> {
        let mut file = fs::File::create_new(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        retry(|| fs::rename(&temp, path))
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// For people, without the system's own wording.
pub fn explain(e: &io::Error, path: &Path) -> String {
    let there = path.parent().is_some_and(Path::exists);
    match e.kind() {
        io::ErrorKind::NotFound if there => {
            format!(
                "{} isn't there any more. It was moved, renamed or deleted.",
                path.display()
            )
        }
        io::ErrorKind::PermissionDenied if there => {
            format!("You aren't allowed to use {}.", path.display())
        }
        _ => format!("{} can't be reached right now.", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_at_once_never_lose_or_tear_anything() {
        let dir = std::env::temp_dir().join(format!("gw-disk-{}", random_name()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("team.gangway");
        replace(&path, b"0").unwrap();
        let count = |path: &Path| -> usize {
            let text = String::from_utf8(read(path).unwrap()).unwrap();
            text.parse().unwrap()
        };
        std::thread::scope(|threads| {
            for _ in 0..4 {
                threads.spawn(|| {
                    for _ in 0..15 {
                        let held = lock(&path).unwrap();
                        let next = count(&path) + 1;
                        replace(&path, next.to_string().as_bytes()).unwrap();
                        drop(held);
                    }
                });
            }
            // Reading takes no lock.
            for _ in 0..60 {
                count(&path);
            }
        });
        assert_eq!(count(&path), 60);
        #[cfg(windows)]
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(
            lock(&dir.join("gone").join("x")).err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
