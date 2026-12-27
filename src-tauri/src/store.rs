//! Loads and saves JSON files, replacing them atomically so a crash can't truncate them.

use std::{fs, io, io::Write, path::PathBuf};

use serde::{de::DeserializeOwned, Serialize};

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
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
