//! `keystore::FileStorage` and `keystore::Keystore::new`: where the CLI
//! keeps gruntas-core's keystore, the five slots as files in gruntas's
//! home. The rules are the core's alone; this adds only where the bytes
//! live (R-CLIENT-4).

use gruntas_core::keystore::{KeyStorage, Slot, StorageLock};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The keys as files in gruntas's home: each `0600`, each replaced by rename
/// through gruntas-api's credentials write. A slot's lock is a `.lock` file
/// beside its file: `account-key.lock`, `device-list.lock`.
#[derive(Debug, Clone)]
pub struct FileStorage {
    home: PathBuf,
}

impl FileStorage {
    pub fn new(home: &Path) -> FileStorage {
        FileStorage {
            home: home.to_path_buf(),
        }
    }

    pub fn path(&self, slot: Slot) -> PathBuf {
        self.home.join(slot.file_name())
    }
}

impl KeyStorage for FileStorage {
    fn read(&self, slot: Slot) -> Result<Option<gruntas_core::Zeroizing<Vec<u8>>>, String> {
        let path = self.path(slot);
        match std::fs::read(&path) {
            Ok(raw) => Ok(Some(gruntas_core::Zeroizing::new(raw))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{} cannot be read: {e}", self.describe(slot))),
        }
    }

    fn write(&self, slot: Slot, bytes: &[u8]) -> Result<(), String> {
        gruntas_api::home::make(&self.home)?;
        gruntas_api::creds::write_bytes(&self.path(slot), bytes)
    }

    fn remove(&self, slot: Slot) -> Result<(), String> {
        let path = self.path(slot);
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("could not remove {}: {e}", self.describe(slot)))
            }
            _ => Ok(()),
        }
    }

    fn lock(&self, slot: Slot) -> Result<StorageLock, String> {
        gruntas_api::home::make(&self.home)?;
        gruntas_api::creds::lock(&self.path(slot)).map(StorageLock::new)
    }

    fn describe(&self, slot: Slot) -> String {
        self.path(slot).display().to_string()
    }
}

/// gruntas-core's `Keystore`, with the one constructor the core cannot
/// have: `new`, over the files in a gruntas home. Everything else is the
/// core's own, reached through `Deref`.
#[derive(Clone)]
pub struct Keystore(gruntas_core::keystore::Keystore);

impl Keystore {
    /// The keys kept in `storage`.
    pub fn with(storage: Arc<dyn KeyStorage>) -> Keystore {
        Keystore(gruntas_core::keystore::Keystore::with(storage))
    }

    /// The keys kept as files in the gruntas home `home`.
    pub fn new(home: &Path) -> Keystore {
        Keystore::with(Arc::new(FileStorage::new(home)))
    }
}

impl std::fmt::Debug for Keystore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::ops::Deref for Keystore {
    type Target = gruntas_core::keystore::Keystore;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
