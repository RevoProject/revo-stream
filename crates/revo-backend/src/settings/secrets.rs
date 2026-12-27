//! Where the stream key and other credentials live.
//!
//! Secrets go to the system password store (Secret Service, Keychain,
//! Credential Manager). When there is none, or `REVO_SECRET_STORE=file` asks
//! for it, they go to `secrets.json` in the data directory, readable by its
//! owner only. They are never written to profiles.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::utils::fs::{OLD_APP_ID as OLD_SERVICE, STANDALONE_APP_ID as SERVICE};

/// A locked store may wait for the user to unlock it; the engine cannot.
const STORE_TIMEOUT: Duration = Duration::from_secs(10);

/// Password-store access, replaceable in tests.
trait Keyring: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    /// `None` deletes.
    fn set(&self, account: &str, value: Option<&str>) -> Result<(), String>;
}

struct SystemKeyring {
    /// Set after a timeout, so later calls do not stall as well.
    unresponsive: AtomicBool,
}

impl SystemKeyring {
    fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, system::Error> + Send + 'static,
    ) -> Result<T, String> {
        if self.unresponsive.load(Ordering::Acquire) {
            return Err("the system password store does not respond".into());
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("revo-keyring".into())
            .spawn(move || {
                let _ = sender.send(operation().map_err(|error| error.to_string()));
            })
            .map_err(|error| error.to_string())?;
        receiver.recv_timeout(STORE_TIMEOUT).unwrap_or_else(|_| {
            self.unresponsive.store(true, Ordering::Release);
            Err("the system password store does not respond".into())
        })
    }
}

impl Keyring for SystemKeyring {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        let account = account.to_owned();
        self.run(
            // Versions until 0.6.1 stored it under their own name.
            move || {
                for service in [SERVICE, OLD_SERVICE] {
                    if let Some(value) = system::read(service, &account)? {
                        return Ok(Some(value));
                    }
                }
                Ok(None)
            },
        )
    }

    fn set(&self, account: &str, value: Option<&str>) -> Result<(), String> {
        let (account, value) = (account.to_owned(), value.map(str::to_owned));
        self.run(move || {
            if let Some(value) = value {
                return system::write(SERVICE, &account, &value);
            }
            // The old one too, or it would come back.
            for service in [SERVICE, OLD_SERVICE] {
                system::delete(service, &account)?;
            }
            Ok(())
        })
    }
}

/// Keychain and Credential Manager.
#[cfg(not(target_os = "linux"))]
mod system {
    pub use keyring::Error;
    use keyring::{Entry, Result};

    pub fn read(service: &str, account: &str) -> Result<Option<String>> {
        match Entry::new(service, account)?.get_password() {
            Err(Error::NoEntry) => Ok(None),
            other => other.map(Some),
        }
    }

    pub fn write(service: &str, account: &str, value: &str) -> Result<()> {
        Entry::new(service, account)?.set_password(value)
    }

    pub fn delete(service: &str, account: &str) -> Result<()> {
        match Entry::new(service, account)?.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            other => other,
        }
    }
}

/// Secret Service. Versions until 0.6.0 used the keyring crate here, so the
/// entries keep its attributes, and either version finds those of the other.
#[cfg(target_os = "linux")]
mod system {
    use secret_service::blocking::{Item, SecretService};
    use secret_service::EncryptionType;
    use std::collections::HashMap;

    pub type Error = Box<dyn std::error::Error + Send + Sync>;
    type Result<T> = std::result::Result<T, Error>;

    fn attributes<'a>(service: &'a str, account: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("service", service),
            ("username", account),
            ("target", "default"),
        ])
    }

    /// Runs `operation` on every entry, unlocked. There is one, unless another
    /// program made copies.
    fn each<T>(
        store: &SecretService,
        service: &str,
        account: &str,
        operation: impl Fn(&Item) -> Result<T>,
    ) -> Result<Vec<T>> {
        let found = store.search_items(attributes(service, account))?;
        for item in &found.locked {
            item.unlock()?;
        }
        let items = found.unlocked.iter().chain(&found.locked);
        items.map(operation).collect()
    }

    pub fn read(service: &str, account: &str) -> Result<Option<String>> {
        let store = SecretService::connect(EncryptionType::Dh)?;
        let mut values = each(&store, service, account, |item| {
            Ok(String::from_utf8(item.get_secret()?)?)
        })?;
        values.dedup();
        match values.len() {
            0 | 1 => Ok(values.pop()),
            _ => Err("the password store has several entries for the same secret".into()),
        }
    }

    pub fn write(service: &str, account: &str, value: &str) -> Result<()> {
        let store = SecretService::connect(EncryptionType::Dh)?;
        let changed = each(&store, service, account, |item| {
            Ok(item.set_secret(value.as_bytes(), "text/plain")?)
        })?;
        if !changed.is_empty() {
            return Ok(());
        }
        let collection = match store.get_default_collection() {
            Err(secret_service::Error::NoResult) => store.create_collection("default", "default"),
            other => other,
        }?;
        collection
            .ensure_unlocked()
            .or_else(|_| collection.unlock())?;
        let mut attributes = attributes(service, account);
        attributes.insert("application", "rust-keyring");
        let label = format!("{account}@{service}");
        collection.create_item(&label, attributes, value.as_bytes(), true, "text/plain")?;
        Ok(())
    }

    pub fn delete(service: &str, account: &str) -> Result<()> {
        let store = SecretService::connect(EncryptionType::Dh)?;
        each(&store, service, account, |item| Ok(item.delete()?))?;
        Ok(())
    }
}

pub struct SecretStore {
    keyring: Option<Box<dyn Keyring>>,
    file: PathBuf,
    /// Keeps two installations with different data directories apart.
    scope: String,
    cache: Mutex<HashMap<String, Option<String>>>,
}

impl SecretStore {
    fn new(dir: &Path, keyring: Option<Box<dyn Keyring>>) -> Self {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(dir.to_string_lossy().as_bytes());
        Self {
            keyring,
            file: dir.join("secrets.json"),
            scope: digest[..6].iter().map(|b| format!("{b:02x}")).collect(),
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn account(&self, profile: &str, field: &str) -> String {
        format!("{profile}/{field}@{}", self.scope)
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<String, Option<String>>> {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn read_file(&self) -> Result<HashMap<String, String>, String> {
        match std::fs::read_to_string(&self.file) {
            Ok(raw) => {
                serde_json::from_str(&raw).map_err(|e| format!("{}: {e}", self.file.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(e) => Err(format!("{}: {e}", self.file.display())),
        }
    }

    fn write_file(&self, account: &str, value: Option<&str>) -> Result<(), String> {
        let mut secrets = self.read_file()?;
        let changed = match value {
            Some(value) => {
                secrets.insert(account.to_owned(), value.to_owned()) != Some(value.to_owned())
            }
            None => secrets.remove(account).is_some(),
        };
        if !changed {
            return Ok(());
        }
        let raw = serde_json::to_string_pretty(&secrets).map_err(|e| e.to_string())?;
        crate::utils::atomic::write_private(&self.file, raw)
            .map_err(|e| format!("{}: {e}", self.file.display()))
    }

    /// `Err` means the value is unknown (the store is locked, say), which is
    /// not the same as there being none.
    pub fn get(&self, profile: &str, field: &str) -> Result<Option<String>, String> {
        let account = self.account(profile, field);
        if let Some(known) = self.cache().get(&account) {
            return Ok(known.clone());
        }
        // A value in the file was saved while the password store was
        // unavailable, so it is the newer one.
        let value = match self.read_file()?.remove(&account) {
            Some(value) => {
                if let Some(keyring) = &self.keyring {
                    if keyring.set(&account, Some(&value)).is_ok() {
                        let _ = self.write_file(&account, None);
                    }
                }
                Some(value)
            }
            None => match &self.keyring {
                Some(keyring) => keyring.get(&account)?,
                None => None,
            },
        };
        self.cache().insert(account, value.clone());
        Ok(value)
    }

    /// As [`Self::get`], but leaves everything where it is.
    fn peek(&self, profile: &str, field: &str) -> Result<Option<String>, String> {
        let account = self.account(profile, field);
        match (self.read_file()?.remove(&account), &self.keyring) {
            (Some(value), _) => Ok(Some(value)),
            (None, Some(keyring)) => keyring.get(&account),
            (None, None) => Ok(None),
        }
    }

    /// Stores a secret; `None` or an empty value deletes it.
    pub fn set(&self, profile: &str, field: &str, value: Option<&str>) -> Result<(), String> {
        let account = self.account(profile, field);
        let value = value.filter(|value| !value.is_empty());
        if self.cache().get(&account) == Some(&value.map(str::to_owned)) {
            return Ok(());
        }
        let kept = match &self.keyring {
            Some(keyring) => keyring.set(&account, value),
            None => Err("no system password store".into()),
        };
        match (kept, value) {
            // The file must not keep a copy the password store replaced.
            (Ok(()), _) => self.write_file(&account, None)?,
            (Err(_), Some(value)) => self.write_file(&account, Some(value))?,
            // Refused before anything changes: the value in the password store
            // would come back, and a copy in the file may be the only good one.
            (Err(error), None) if self.keyring.is_some() => {
                return Err(format!("the secret could not be deleted: {error}"));
            }
            (Err(_), None) => self.write_file(&account, None)?,
        }
        self.cache().insert(account, value.map(str::to_owned));
        Ok(())
    }

    /// Every secret this process has seen, for log redaction. Logging happens
    /// on libobs threads, so it never waits.
    fn known_values(&self) -> Vec<String> {
        match self.cache.try_lock() {
            Ok(cache) => cache.values().flatten().cloned().collect(),
            Err(_) => Vec::new(),
        }
    }
}

static STORES: OnceLock<Mutex<HashMap<PathBuf, &'static SecretStore>>> = OnceLock::new();

fn stores() -> std::sync::MutexGuard<'static, HashMap<PathBuf, &'static SecretStore>> {
    STORES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The store of the current data directory.
pub fn store() -> Result<&'static SecretStore, String> {
    Ok(store_of(&crate::settings::core::runtime_data_dir()?))
}

/// Takes over the secrets of another data directory. A profile without one
/// loses its own, which belonged to a server that is no longer set.
pub(super) fn copy(from: &Path, to: &Path, profiles: &[String]) -> Result<(), String> {
    copy_between(store_of(from), store_of(to), profiles)
}

fn copy_between(from: &SecretStore, to: &SecretStore, profiles: &[String]) -> Result<(), String> {
    let mut result = Ok(());
    for profile in profiles {
        for field in super::core::SECRETS {
            let copied = from.peek(profile, field);
            let copied = copied.and_then(|value| to.set(profile, field, value.as_deref()));
            result = result.and(copied);
        }
    }
    result
}

fn store_of(dir: &Path) -> &'static SecretStore {
    *stores().entry(dir.to_path_buf()).or_insert_with(|| {
        let file_only = cfg!(test)
            || std::env::var("REVO_SECRET_STORE").is_ok_and(|kind| kind.trim() == "file");
        let keyring: Option<Box<dyn Keyring>> = if file_only {
            None
        } else {
            Some(Box::new(SystemKeyring {
                unresponsive: AtomicBool::new(false),
            }))
        };
        Box::leak(Box::new(SecretStore::new(dir, keyring)))
    })
}

/// Secrets that must never reach a log. Never blocks on the password store.
pub fn known_values() -> Vec<String> {
    let known: Vec<&'static SecretStore> = match STORES.get().map(Mutex::try_lock) {
        Some(Ok(stores)) => stores.values().copied().collect(),
        _ => return Vec::new(),
    };
    known
        .iter()
        .flat_map(|store| store.known_values())
        .collect()
}

#[cfg(test)]
pub(super) fn file_store(dir: &Path) -> SecretStore {
    SecretStore::new(dir, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Default)]
    struct Fake {
        values: Mutex<HashMap<String, String>>,
        locked: AtomicBool,
    }

    impl Keyring for Arc<Fake> {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            if self.locked.load(Ordering::SeqCst) {
                return Err("locked".into());
            }
            Ok(self.values.lock().unwrap().get(account).cloned())
        }
        fn set(&self, account: &str, value: Option<&str>) -> Result<(), String> {
            if self.locked.load(Ordering::SeqCst) {
                return Err("locked".into());
            }
            let mut values = self.values.lock().unwrap();
            match value {
                Some(value) => values.insert(account.into(), value.into()),
                None => values.remove(account),
            };
            Ok(())
        }
    }

    fn setup() -> (PathBuf, Arc<Fake>, impl Fn() -> SecretStore) {
        let dir = std::env::temp_dir().join(format!("revo-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let fake = Arc::new(Fake::default());
        let (d, f) = (dir.clone(), fake.clone());
        (dir, fake, move || {
            SecretStore::new(&d, Some(Box::new(f.clone())))
        })
    }

    #[test]
    fn secrets_stay_in_the_password_store_and_out_of_files() {
        let (dir, _, open) = setup();
        open().set("p", "stream_key", Some("s3cret")).unwrap();
        assert_eq!(
            open().get("p", "stream_key").unwrap().as_deref(),
            Some("s3cret")
        );
        assert_eq!(open().get("other", "stream_key").unwrap(), None);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        open().set("p", "stream_key", Some("")).unwrap();
        assert_eq!(open().get("p", "stream_key").unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_locked_store_falls_back_to_a_private_file_and_catches_up() {
        let (dir, fake, open) = setup();
        open().set("p", "k", Some("old")).unwrap();
        fake.locked.store(true, Ordering::SeqCst);
        assert!(open().get("p", "k").is_err(), "unknown is not absent");
        assert!(
            open().set("p", "k", None).is_err(),
            "cannot promise deletion"
        );
        open().set("p", "k", Some("new")).unwrap();
        assert_eq!(open().get("p", "k").unwrap().as_deref(), Some("new"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("secrets.json")).unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        }
        // A refused deletion changes nothing, neither here nor after a restart.
        let store = open();
        assert_eq!(store.get("p", "k").unwrap().as_deref(), Some("new"));
        assert!(store.set("p", "k", None).is_err());
        store.set("p", "k", Some("new")).unwrap();
        assert_eq!(open().get("p", "k").unwrap().as_deref(), Some("new"));
        fake.locked.store(false, Ordering::SeqCst);
        assert_eq!(open().get("p", "k").unwrap().as_deref(), Some("new"));
        let file = std::fs::read_to_string(dir.join("secrets.json")).unwrap();
        assert!(!file.contains("new"), "moved to the password store");
        assert_eq!(open().get("p", "k").unwrap().as_deref(), Some("new"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Uses the real password store; run inside a throwaway D-Bus session.
    #[test]
    #[ignore = "writes to the system password store"]
    fn the_system_password_store_round_trips() {
        let dir = std::env::temp_dir().join(format!("revo-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let open = || {
            let keyring = SystemKeyring {
                unresponsive: AtomicBool::new(false),
            };
            SecretStore::new(&dir, Some(Box::new(keyring)))
        };
        open().set("test", "stream_key", Some("s3cret")).unwrap();
        assert!(!dir.join("secrets.json").exists(), "must not need the file");
        assert_eq!(
            open().get("test", "stream_key").unwrap().as_deref(),
            Some("s3cret")
        );
        open().set("test", "stream_key", None).unwrap();
        assert_eq!(open().get("test", "stream_key").unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The value comes from another program, the keyring crate say, which stored
    /// the secrets of 0.6.0.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "reads REVO_TEST_ACCOUNT of the system password store"]
    fn the_system_password_store_keeps_older_entries() {
        let account = std::env::var("REVO_TEST_ACCOUNT").unwrap();
        for service in [OLD_SERVICE, SERVICE] {
            let read = || system::read(service, &account).unwrap();
            assert_eq!(read().as_deref(), Some("of 0.6.0"), "{service}");
            system::write(service, &account, "of 0.6.3").unwrap();
            assert_eq!(read().as_deref(), Some("of 0.6.3"));
        }
        system::delete(OLD_SERVICE, &account).unwrap();
        assert_eq!(system::read(OLD_SERVICE, &account).unwrap(), None);
    }

    #[test]
    fn secrets_follow_the_data_to_another_directory() {
        let temp = std::env::temp_dir().join(format!("revo-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(temp.join("old")).unwrap();
        std::fs::create_dir_all(temp.join("new")).unwrap();
        let (old, new) = (file_store(&temp.join("old")), file_store(&temp.join("new")));
        old.set("default", "stream_key", Some("old key")).unwrap();
        new.set("default", "stream_key", Some("new key")).unwrap();
        new.set("live", "stream_key", Some("of another server"))
            .unwrap();
        let profiles = ["default".to_string(), "live".to_string()];
        copy_between(&file_store(&temp.join("old")), &new, &profiles).unwrap();
        let key = |store: &SecretStore, profile| store.get(profile, "stream_key").unwrap();
        assert_eq!(key(&new, "default").as_deref(), Some("old key"));
        assert_eq!(key(&new, "live"), None);
        // The older version still finds its own.
        assert_eq!(
            key(&file_store(&temp.join("old")), "default").as_deref(),
            Some("old key")
        );
        std::fs::remove_dir_all(temp).unwrap();
    }
}
