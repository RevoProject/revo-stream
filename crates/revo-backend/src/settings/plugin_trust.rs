//! Which user-installed plugins may be loaded.
//!
//! A plugin is native code with all of the engine's rights, so a file that
//! merely appeared in the plugins directory, or changed there, is not loaded
//! until the user enables it. Approval is bound to the file's SHA-256. Plugins
//! present before this existed are approved once, on the first start.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Approved by the user while its file could not be located; pinned to the
/// file found at the next start.
const PIN_ON_LOAD: &str = "*";

pub struct PluginTrust {
    file: PathBuf,
    approved: BTreeMap<String, String>,
    first_run: bool,
    changed: bool,
}

fn fingerprint(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Whether other users could replace the file.
fn writable_by_others(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let open = |path: &Path| {
            std::fs::metadata(path).map_or(true, |meta| meta.permissions().mode() & 0o002 != 0)
        };
        open(path) || path.parent().map_or(true, open)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

impl PluginTrust {
    pub fn load() -> Result<Self, String> {
        Ok(Self::open(
            crate::settings::core::runtime_plugins_dir()?.join("approved.json"),
        ))
    }

    fn open(file: PathBuf) -> Self {
        let raw = std::fs::read_to_string(&file);
        // Only a missing file means first run; a damaged one approves nothing.
        let first_run = matches!(&raw, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        let approved = raw
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Self {
            file,
            approved,
            first_run,
            changed: first_run,
        }
    }

    /// Decides whether the plugin file may be loaded; `Err` carries the reason.
    pub fn check(&mut self, module: &str, path: &Path) -> Result<(), String> {
        if writable_by_others(path) {
            return Err("its file or directory can be changed by other users".into());
        }
        let found = fingerprint(path).map_err(|e| format!("it cannot be read: {e}"))?;
        match self.approved.get(module).map(String::as_str) {
            Some(approved) if approved == found => Ok(()),
            Some(PIN_ON_LOAD) => {
                self.approve(module, Some(found));
                Ok(())
            }
            None if self.first_run => {
                self.approve(module, Some(found));
                Ok(())
            }
            Some(_) => Err("its file changed; enable it again to approve the new one".into()),
            None => Err("it is new; enable it to approve it".into()),
        }
    }

    fn approve(&mut self, module: &str, fingerprint: Option<String>) {
        let value = fingerprint.unwrap_or_else(|| PIN_ON_LOAD.to_string());
        self.changed |= self.approved.insert(module.to_string(), value.clone()) != Some(value);
    }

    pub fn save(&mut self) -> Result<(), String> {
        if !self.changed {
            return Ok(());
        }
        let raw = serde_json::to_string_pretty(&self.approved).map_err(|e| e.to_string())?;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        crate::utils::atomic::write_private(&self.file, raw)
            .map_err(|e| format!("{}: {e}", self.file.display()))?;
        self.changed = false;
        Ok(())
    }
}

/// Approves the plugins the user enabled, in their current form.
pub fn approve_modules(modules: &[String]) -> Result<(), String> {
    let mut trust = PluginTrust::load()?;
    let first_run = trust.first_run;
    for module in modules {
        let path = crate::settings::plugins_profiles::runtime_plugin_file(module);
        trust.approve(module, path.and_then(|path| fingerprint(&path).ok()));
    }
    // Creating the file ends the first run, which has to see every plugin.
    if first_run {
        for plugin in crate::settings::plugins_profiles::list_runtime_plugins_internal()? {
            if !trust.approved.contains_key(&plugin.module_name) {
                trust.approve(&plugin.module_name, None);
            }
        }
    }
    trust.save()
}

/// Approved module names, for defaults. `None` before the first start.
pub fn approved_modules() -> Option<std::collections::HashSet<String>> {
    let trust = PluginTrust::load().ok()?;
    (!trust.first_run).then(|| trust.approved.into_keys().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_approved_unchanged_plugins_load() {
        let dir = std::env::temp_dir().join(format!("revo-trust-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        crate::sources::browser_interact::create_private_dir(&dir).unwrap();
        let file = dir.join("approved.json");
        let (old, new) = (dir.join("old.so"), dir.join("new.so"));
        std::fs::write(&old, "one").unwrap();

        let mut first = PluginTrust::open(file.clone());
        assert!(first.check("old", &old).is_ok(), "present before: approved");
        first.save().unwrap();

        std::fs::write(&new, "two").unwrap();
        let mut trust = PluginTrust::open(file.clone());
        assert!(trust.check("old", &old).is_ok());
        assert!(trust.check("new", &new).unwrap_err().contains("new"));
        trust.approve("new", Some(fingerprint(&new).unwrap()));
        trust.save().unwrap();

        let mut trust = PluginTrust::open(file.clone());
        assert!(trust.check("new", &new).is_ok());
        std::fs::write(&new, "replaced").unwrap();
        assert!(trust.check("new", &new).unwrap_err().contains("changed"));
        trust.approve("new", None);
        assert!(trust.check("new", &new).is_ok(), "pinned to what is there");
        std::fs::write(&new, "again").unwrap();
        assert!(trust.check("new", &new).is_err());

        std::fs::write(&file, "damaged").unwrap();
        assert!(PluginTrust::open(file).check("old", &old).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn world_writable_plugins_are_refused_even_if_approved() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("revo-trust-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        crate::sources::browser_interact::create_private_dir(&dir).unwrap();
        let plugin = dir.join("p.so");
        std::fs::write(&plugin, "x").unwrap();
        let mut trust = PluginTrust::open(dir.join("approved.json"));
        assert!(trust.check("p", &plugin).is_ok());
        std::fs::set_permissions(&plugin, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(trust
            .check("p", &plugin)
            .unwrap_err()
            .contains("other users"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
