//! Loads and saves JSON files, replacing them atomically so a crash can't truncate them.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{de::DeserializeOwned, Serialize};

/// Copies the files of an older version to its new folder, once, and says which folder to use.
/// `main` goes last, so a copy that was cut short is made again. If copying fails, the old folder
/// stays in use rather than showing an empty list.
pub fn carry_over(old: PathBuf, new: PathBuf, main: &str) -> PathBuf {
    if new.join(main).exists() || !old.join(main).exists() {
        return new;
    }
    let copy = |from: &Path, name: &std::ffi::OsStr| -> io::Result<()> {
        let temp = new.join("copying.tmp");
        fs::copy(from, &temp)?;
        fs::rename(&temp, new.join(name))
    };
    let copy_all = || -> io::Result<()> {
        fs::create_dir_all(&new)?;
        for entry in fs::read_dir(&old)? {
            let entry = entry?;
            let name = entry.file_name();
            let text = name.to_string_lossy();
            if text != main && (text.ends_with(".json") || text.ends_with(".json.bak")) {
                copy(&entry.path(), &name)?;
            }
        }
        copy(&old.join(main), main.as_ref())
    };
    match copy_all() {
        Ok(()) => new,
        Err(_) => old,
    }
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `None` if the file doesn't exist. A damaged file is an error, never silently replaced.
    pub fn load<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, String> {
        let path = self.dir.join(name);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("{} can't be read: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{} can't be opened: {e}", path.display())),
        }
    }

    pub fn save<T: Serialize>(&self, name: &str, value: &T) -> Result<(), String> {
        let path = self.dir.join(name);
        let temp = self.dir.join(format!("{name}.tmp"));
        let backup = self.dir.join(format!("{name}.bak"));
        let write = || -> io::Result<()> {
            let bytes = serde_json::to_vec_pretty(value)?;
            let mut file = fs::File::create(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            if path.exists() {
                fs::copy(&path, &backup)?;
            }
            fs::rename(&temp, &path)
        };
        write().map_err(|e| format!("{} can't be saved: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_an_older_versions_files_over_once() {
        let dir = std::env::temp_dir().join(format!("sm-carry-{}", uuid::Uuid::new_v4()));
        let (old, new) = (dir.join("old"), dir.join("new"));
        let carry = || carry_over(old.clone(), new.clone(), "a.json");
        let read = |folder: &Path, name: &str| fs::read_to_string(folder.join(name)).unwrap();
        // Nothing to bring.
        assert_eq!(carry(), new);
        assert!(!new.exists());

        fs::create_dir_all(&old).unwrap();
        for name in ["a.json", "a.json.bak", "hosts.json", "a.json.tmp"] {
            fs::write(old.join(name), name).unwrap();
        }
        // Interrupted before the main file.
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("hosts.json"), "part").unwrap();
        assert_eq!(carry(), new);
        for name in ["a.json", "a.json.bak", "hosts.json"] {
            assert_eq!(read(&new, name), name);
            assert_eq!(read(&old, name), name);
        }
        assert_eq!(fs::read_dir(&new).unwrap().count(), 3);

        // Later changes are never overwritten.
        fs::write(new.join("a.json"), "changed").unwrap();
        assert_eq!(carry(), new);
        assert_eq!(read(&new, "a.json"), "changed");

        // The new folder can't be made, as a file has its name.
        let blocked = dir.join("blocked");
        fs::write(&blocked, "").unwrap();
        assert_eq!(carry_over(old.clone(), blocked, "a.json"), old);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn round_trips_and_reports_damage() {
        let dir = std::env::temp_dir().join(format!("sm-store-{}", uuid::Uuid::new_v4()));
        let store = Store::new(dir.clone()).unwrap();
        assert_eq!(store.load::<Vec<u8>>("a.json").unwrap(), None);
        store.save("a.json", &vec![1u8, 2]).unwrap();
        store.save("a.json", &vec![3u8]).unwrap();
        assert_eq!(store.load::<Vec<u8>>("a.json").unwrap(), Some(vec![3]));
        assert_eq!(
            store.load::<Vec<u8>>("a.json.bak").unwrap(),
            Some(vec![1, 2])
        );
        fs::write(dir.join("a.json"), b"{oops").unwrap();
        assert!(store.load::<Vec<u8>>("a.json").is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
