pub fn data_dir_from_root(root: &std::path::PathBuf) -> std::path::PathBuf {
    if root.join("data/share/obs/libobs/default.effect").exists() {
        root.join("data")
    } else {
        root.clone()
    }
}

pub fn settings_path(root: &std::path::PathBuf) -> Result<std::path::PathBuf, String> {
    let data_dir = match crate::utils::fs::runtime_app_data_dir()? {
        Some(dir) => dir.join("data"),
        None => data_dir_from_root(root),
    };
    Ok(data_dir.join("conf").join("profile.json"))
}

pub fn legacy_settings_path(root: &std::path::PathBuf) -> std::path::PathBuf {
    data_dir_from_root(root).join("conf").join("settings.json")
}

pub use revo_core::settings::{
    default_active_profile, default_encoder_preference, default_preview_quality,
    default_record_path, default_scene_resolution, default_settings, default_whep_url,
    default_whip_url, is_valid_resolution, normalize_optional_trimmed, normalize_settings,
    parse_settings_raw, sanitize_profile_name,
};

pub fn find_file_upwards(
    start: &std::path::PathBuf,
    relative_path: &str,
) -> Option<std::path::PathBuf> {
    for ancestor in start.ancestors() {
        let candidate = ancestor.join(relative_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_rtmp_services_json_path() -> Option<std::path::PathBuf> {
    let mut relative_candidates = vec!["data/conf/rtmp-services/services.json".to_string()];
    if let Some(dev_name) = crate::utils::fs::adapter_dev_dir_name() {
        relative_candidates.push(format!(
            "revo-ui/{dev_name}/resources/revo-root/data/conf/rtmp-services/services.json"
        ));
        relative_candidates.push(format!(
            "{dev_name}/resources/revo-root/data/conf/rtmp-services/services.json"
        ));
    }

    let mut starts: Vec<std::path::PathBuf> = Vec::new();

    // Never in a release: whoever controls the working directory, or a
    // directory named like the build machine's, would supply the file.
    if cfg!(debug_assertions) {
        if let Ok(cwd) = std::env::current_dir() {
            starts.push(cwd);
        }
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        starts.push(manifest.clone());
        starts.push(manifest.join(".."));
        starts.push(manifest.join("..").join(".."));
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            starts.push(dir.to_path_buf());
        }
    }

    for start in starts {
        for rel in &relative_candidates {
            if let Some(found) = find_file_upwards(&start, rel) {
                return Some(found);
            }
        }
    }

    None
}

pub fn load_rtmp_services_json() -> Result<String, String> {
    let path = resolve_rtmp_services_json_path().ok_or_else(|| {
        "Could not locate data/conf/rtmp-services/services.json from current runtime directory"
            .to_string()
    })?;

    std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "failed to read services.json from {}: {e}",
            path.to_string_lossy()
        )
    })
}

use revo_core::settings::KEPT_SECRET;

const STREAM_KEY: &str = "stream_key";
const WEBSOCKET_PASSWORD: &str = "obs_websocket_password";
pub(super) const SECRETS: [&str; 2] = [STREAM_KEY, WEBSOCKET_PASSWORD];

fn profile_of(settings: &crate::AppSettings) -> &str {
    settings.active_profile.as_deref().unwrap_or("default")
}

/// Moves secrets from `settings` into the store and returns what may be written
/// to a profile file. Placeholders leave the stored value alone.
fn detach_secrets(
    settings: &crate::AppSettings,
    store: &crate::settings::secrets::SecretStore,
) -> Result<crate::AppSettings, String> {
    let profile = profile_of(settings);
    let key = settings.stream_key.trim();
    if key != KEPT_SECRET {
        if key.contains('\u{2022}') {
            return Err("the stream key still contains its placeholder; enter it again".into());
        }
        store.set(profile, STREAM_KEY, Some(key))?;
    }
    if let Some(password) = &settings.obs_websocket_password {
        store.set(profile, WEBSOCKET_PASSWORD, Some(password))?;
    }
    Ok(without_secrets(settings))
}

fn without_secrets(settings: &crate::AppSettings) -> crate::AppSettings {
    crate::AppSettings {
        stream_key: String::new(),
        obs_websocket_password: None,
        ..settings.clone()
    }
}

/// Fills in the stored key, or its placeholder while the store is locked:
/// saving an empty key instead would delete it.
fn attach_secrets(
    settings: &mut crate::AppSettings,
    store: &crate::settings::secrets::SecretStore,
) {
    settings.stream_key = match store.get(profile_of(settings), STREAM_KEY) {
        Ok(key) => key.unwrap_or_default(),
        Err(error) => {
            eprintln!("[settings] stream key unavailable: {error}");
            KEPT_SECRET.to_string()
        }
    };
}

/// The settings as the UI may see them.
pub fn redact_settings(settings: &crate::AppSettings) -> crate::AppSettings {
    let mut redacted = without_secrets(settings);
    if !settings.stream_key.is_empty() {
        redacted.stream_key = KEPT_SECRET.to_string();
    }
    redacted
}

/// Moves the secrets of one profile document written by an earlier version into
/// the store. `None` when there was nothing to move.
fn migrate_document(
    raw: &str,
    profile: Option<&str>,
    store: &crate::settings::secrets::SecretStore,
) -> Result<Option<String>, String> {
    let Ok(serde_json::Value::Object(mut document)) = serde_json::from_str(raw) else {
        return Ok(None);
    };
    let profile = profile
        .or_else(|| document.get("active_profile").and_then(|v| v.as_str()))
        .unwrap_or("default")
        .to_string();
    let mut moved = false;
    for (field, empty) in [
        (STREAM_KEY, serde_json::Value::String(String::new())),
        (WEBSOCKET_PASSWORD, serde_json::Value::Null),
    ] {
        let secret = document
            .get(field)
            .and_then(|value| value.as_str())
            .map(|value| value.trim().to_string())
            .unwrap_or_default();
        if secret.is_empty() {
            continue;
        }
        if secret != KEPT_SECRET {
            store.set(&profile, field, Some(&secret))?;
        }
        document.insert(field.to_string(), empty);
        moved = true;
    }
    if !moved {
        return Ok(None);
    }
    serde_json::to_string_pretty(&document)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Migrates every profile, the active one last: it is the most recent copy when
/// several files describe the same profile. Plaintext is only removed once the
/// store has accepted it.
fn migrate_profiles(
    active: &std::path::Path,
    profiles_dir: &std::path::Path,
    store: &crate::settings::secrets::SecretStore,
) {
    let mut documents: Vec<(std::path::PathBuf, Option<String>)> = Vec::new();
    for entry in std::fs::read_dir(profiles_dir)
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        if path.is_dir() {
            documents.push((path.join("profile.json"), Some(stem)));
        } else if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            documents.push((path, Some(stem)));
        }
    }
    // The backup holds an older key, which the current document replaces.
    documents.push((settings_backup_path(active), None));
    documents.push((active.to_path_buf(), None));
    for (path, profile) in documents {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let migrated =
            migrate_document(&raw, profile.as_deref(), store).and_then(|migrated| match migrated {
                Some(clean) => crate::utils::atomic::write_private(&path, clean)
                    .map_err(|e| format!("{}: {e}", path.display())),
                None => Ok(()),
            });
        if let Err(error) = migrated {
            eprintln!(
                "[settings] secrets of {} not moved: {error}",
                path.display()
            );
        }
    }
}

/// Migration runs once per profile location and process.
fn migrate_once(active: &std::path::Path, store: &crate::settings::secrets::SecretStore) {
    static DONE: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
    let mut done = DONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if done.iter().any(|path| path == active) {
        return;
    }
    if let Ok(profiles) = runtime_profiles_dir() {
        migrate_profiles(active, &profiles, store);
    }
    done.push(active.to_path_buf());
}

pub fn settings_get() -> Result<crate::AppSettings, String> {
    let root = resolve_root_dir(None)?;
    let path = settings_path(&root)?;
    let resource_profile = data_dir_from_root(&root).join("conf/profile.json");
    let legacy_path = legacy_settings_path(&root);
    let store = crate::settings::secrets::store()?;
    migrate_once(&path, store);
    let mut settings = load_settings_from_paths(&path, &resource_profile, &legacy_path, store)?;
    attach_secrets(&mut settings, store);
    Ok(settings)
}

fn load_settings_from_paths(
    path: &std::path::PathBuf,
    resource_profile: &std::path::PathBuf,
    legacy_path: &std::path::PathBuf,
    store: &crate::settings::secrets::SecretStore,
) -> Result<crate::AppSettings, String> {
    // Installed resource profiles are seeds only; normalization always writes user state.
    let source = [path, resource_profile, legacy_path]
        .into_iter()
        .find(|p| p.exists());
    let settings = match source {
        Some(source) => {
            let raw = std::fs::read_to_string(source)
                .map_err(|e| format!("failed to read profile {}: {e}", source.display()))?;
            if serde_json::from_str::<serde_json::Value>(&raw)
                .map_or(true, |value| !value.is_object())
            {
                // Never replace an unreadable user profile without keeping it:
                // it may be the only copy of the stream key.
                if source == path {
                    let copy = crate::utils::atomic::preserve(path, "corrupt")
                        .map_err(|e| format!("failed to preserve corrupt profile: {e}"))?;
                    eprintln!("[settings] unreadable profile kept as {}", copy.display());
                }
                recover_settings(path).unwrap_or_else(default_settings)
            } else {
                parse_settings_raw(&raw)
            }
        }
        None => default_settings(),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create profile dir: {e}"))?;
    }
    // A seed or recovered profile may still carry secrets. They stay in the
    // file only if no store takes them: losing the key would be worse.
    let has_secrets = !settings.stream_key.is_empty() || settings.obs_websocket_password.is_some();
    let stored = if has_secrets {
        detach_secrets(&settings, store).unwrap_or_else(|error| {
            eprintln!("[settings] secrets not moved out of the profile: {error}");
            settings.clone()
        })
    } else {
        settings.clone()
    };
    write_profile(path, &stored)?;
    let _ = sync_active_profile_file(&stored);
    Ok(settings)
}

fn write_profile(path: &std::path::Path, settings: &crate::AppSettings) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("failed to serialize profile: {e}"))?;
    if std::fs::read(path).is_ok_and(|current| current == raw.as_bytes()) {
        return Ok(());
    }
    crate::utils::atomic::write_private(path, raw)
        .map_err(|e| format!("failed to write profile: {e}"))
}

fn settings_backup_path(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension("json.bak")
}

/// Last valid profile saved before the current one, when it still parses.
fn recover_settings(path: &std::path::Path) -> Option<crate::AppSettings> {
    let raw = std::fs::read_to_string(settings_backup_path(path)).ok()?;
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .filter(|value| value.is_object())?;
    Some(parse_settings_raw(&raw))
}

/// Keeps the current valid profile as `.bak` before replacing it.
fn replace_settings(path: &std::path::Path, raw: &str) -> std::io::Result<()> {
    if let Ok(previous) = std::fs::read(path) {
        let valid = serde_json::from_slice::<serde_json::Value>(&previous)
            .is_ok_and(|value| value.is_object());
        if valid && previous != raw.as_bytes() {
            crate::utils::atomic::write_private(settings_backup_path(path), &previous)?;
        }
    }
    if std::fs::read(path).is_ok_and(|current| current == raw.as_bytes()) {
        return Ok(());
    }
    crate::utils::atomic::write_private(path, raw)
}

pub fn settings_save(settings: crate::AppSettings) -> Result<String, String> {
    let mut normalized_settings = settings;
    normalize_settings(&mut normalized_settings);

    let root = resolve_root_dir(normalized_settings.root_dir.clone())?;
    let path = settings_path(&root)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create profile dir: {e}"))?;
    }
    let store = crate::settings::secrets::store()?;
    // Before the file is replaced, so the backup cannot pick up a secret.
    migrate_once(&path, store);
    let stored = detach_secrets(&normalized_settings, store)?;
    let raw = serde_json::to_string_pretty(&stored)
        .map_err(|e| format!("failed to serialize profile: {e}"))?;
    replace_settings(&path, &raw).map_err(|e| format!("failed to write profile: {e}"))?;
    let _ = sync_active_profile_file(&stored);
    Ok(format!("Profile saved to {}", path.to_string_lossy()))
}

pub fn runtime_data_dir() -> Result<std::path::PathBuf, String> {
    if let Some(data_dir) = crate::utils::fs::runtime_app_data_dir()? {
        return Ok(data_dir.join("data"));
    }
    let cwd = crate::utils::fs::startup_cwd()?;
    if crate::utils::fs::adapter_dev_dir_name()
        .as_deref()
        .and_then(|dev| cwd.file_name().map(|n| n == std::ffi::OsStr::new(dev)))
        .unwrap_or(false)
    {
        if let Some(parent) = cwd.parent() {
            return Ok(parent.join("data"));
        }
    }
    Ok(cwd.join("data"))
}

pub fn runtime_plugins_dir() -> Result<std::path::PathBuf, String> {
    if cfg!(debug_assertions) {
        let cwd = crate::utils::fs::startup_cwd()?;
        if crate::utils::fs::adapter_dev_dir_name()
            .as_deref()
            .map(|dev| {
                cwd.file_name()
                    .is_some_and(|n| n == std::ffi::OsStr::new(dev))
            })
            .unwrap_or(false)
        {
            if let Some(parent) = cwd.parent() {
                return Ok(parent.join("data").join("plugins"));
            }
        }
    }

    Ok(runtime_data_dir()?.join("plugins"))
}

pub fn legacy_runtime_plugins_dir() -> Result<std::path::PathBuf, String> {
    if !cfg!(debug_assertions) {
        return runtime_plugins_dir();
    }
    let cwd = crate::utils::fs::startup_cwd()?;
    let dev_name = crate::utils::fs::adapter_dev_dir_name();
    if dev_name.is_some() {
        if let Some(dev) = dev_name.as_deref() {
            if cwd
                .file_name()
                .is_some_and(|n| n == std::ffi::OsStr::new(dev))
            {
                return Ok(cwd.join("data").join("plugins"));
            }
        }
    }
    if cfg!(debug_assertions) {
        if let Some(dev) = dev_name.as_deref() {
            let dev_data = cwd.join(dev).join("data");
            if dev_data.is_dir() {
                return Ok(dev_data.join("plugins"));
            }
        }
    }
    Ok(cwd.join("data").join("plugins"))
}

pub fn runtime_plugin_profiles_dir() -> Result<std::path::PathBuf, String> {
    Ok(runtime_plugins_dir()?.join("profiles"))
}

pub fn runtime_plugin_profile_dir(name: &str) -> Result<std::path::PathBuf, String> {
    let safe = sanitize_profile_name(name);
    if safe.is_empty() {
        return Err("Invalid plugin profile name".to_string());
    }
    Ok(runtime_plugin_profiles_dir()?.join(safe))
}

pub fn runtime_plugin_profile_file(name: &str) -> Result<std::path::PathBuf, String> {
    Ok(runtime_plugin_profile_dir(name)?.join("profile.json"))
}

pub fn runtime_plugin_active_profile_file() -> Result<std::path::PathBuf, String> {
    Ok(runtime_plugin_profiles_dir()?.join("active_profile.txt"))
}

pub fn runtime_profiles_dir() -> Result<std::path::PathBuf, String> {
    Ok(runtime_data_dir()?.join("profiles"))
}

pub fn runtime_profile_dir(name: &str) -> Result<std::path::PathBuf, String> {
    let safe = sanitize_profile_name(name);
    if safe.is_empty() {
        return Err("Invalid profile name".to_string());
    }
    Ok(runtime_profiles_dir()?.join(safe))
}

pub fn runtime_profile_file(name: &str) -> Result<std::path::PathBuf, String> {
    Ok(runtime_profile_dir(name)?.join("profile.json"))
}

pub fn legacy_runtime_profile_file(name: &str) -> Result<std::path::PathBuf, String> {
    let safe = sanitize_profile_name(name);
    if safe.is_empty() {
        return Err("Invalid profile name".to_string());
    }
    Ok(runtime_profiles_dir()?.join(format!("{safe}.json")))
}

pub fn sync_active_profile_file(settings: &crate::AppSettings) -> Result<(), String> {
    let profile_name = settings
        .active_profile
        .clone()
        .unwrap_or_else(|| "default".to_string());
    let file = runtime_profile_file(&profile_name)?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create profiles dir: {e}"))?;
    }
    write_profile(&file, settings)?;
    Ok(())
}

pub fn ensure_runtime_data_dirs() -> Result<(), String> {
    let data_dir = runtime_data_dir()?;
    std::fs::create_dir_all(&data_dir).map_err(|e| format!("failed to create data dir: {e}"))?;

    for name in ["plugins", "scenes", "profiles", "themes", "templates"] {
        let dir = data_dir.join(name);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create data subdir '{}': {e}", name))?;
    }

    let primary_plugins_dir = runtime_plugins_dir()?;
    std::fs::create_dir_all(primary_plugins_dir.join("data"))
        .map_err(|e| format!("failed to create plugins data subdir: {e}"))?;

    let legacy_plugins_dir = legacy_runtime_plugins_dir()?;
    if legacy_plugins_dir != primary_plugins_dir {
        std::fs::create_dir_all(legacy_plugins_dir.join("data"))
            .map_err(|e| format!("failed to create legacy plugins data subdir: {e}"))?;
    }

    let logs_root = crate::utils::fs::runtime_logs_root_dir()?;
    std::fs::create_dir_all(&logs_root).map_err(|e| format!("failed to create logs dir: {e}"))?;

    Ok(())
}

pub fn is_valid_root(root: &std::path::PathBuf) -> bool {
    let data_effect = root.join("data/share/obs/libobs/default.effect");
    if data_effect.exists() {
        return true;
    }
    let direct_effect = root.join("share/obs/libobs/default.effect");
    if direct_effect.exists() {
        return true;
    }
    // macOS staging mirrors the framework-hosted effects into core/share.
    let core_effect = root.join("core/share/obs/libobs/default.effect");
    core_effect.exists()
}

pub fn find_root_from(start: &std::path::PathBuf) -> Option<std::path::PathBuf> {
    for ancestor in start.ancestors() {
        let candidate = ancestor.to_path_buf();
        if is_valid_root(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_root_dir(root_dir: Option<String>) -> Result<std::path::PathBuf, String> {
    if let Some(root) = root_dir {
        let path = std::path::PathBuf::from(root);
        if path.exists() && is_valid_root(&path) {
            return Ok(path);
        }
        return Err(format!("Root path does not exist or is invalid: {path:?}"));
    }

    if let Ok(root) = std::env::var("REVO_ROOT") {
        let path = std::path::PathBuf::from(root);
        if path.exists() && is_valid_root(&path) {
            return Ok(path);
        }
    }

    if let Some(resources) = crate::utils::fs::resource_dir() {
        for relative in ["resources/revo-root", "revo-root", ""] {
            let candidate = resources.join(relative);
            if is_valid_root(&candidate) {
                return Ok(candidate);
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // Packaged layouts without a Tauri resource directory: the runtime
            // sits next to the binary (portable tree, AppImage, FHS install)
            // or inside a macOS bundle one level up.
            for relative in [
                "revo-root",
                "../Resources/revo-root",
                "../Resources/resources/revo-root",
                "../lib/revo-stream/revo-root",
            ] {
                let candidate = dir.join(relative);
                if is_valid_root(&candidate) {
                    return Ok(candidate);
                }
            }
            if let Some(found) = find_root_from(&dir.to_path_buf()) {
                return Ok(found);
            }
        }
    }

    // Native libraries are loaded from the root, so a release must not take it
    // from the working directory or from the build machine's path.
    if cfg!(debug_assertions) {
        if let Ok(cwd) = std::env::current_dir() {
            if let Some(found) = find_root_from(&cwd) {
                return Ok(found);
            }
        }
        let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        if is_valid_root(&repo_root) {
            return Ok(repo_root);
        }
    }

    Err("Unable to resolve RevoStream root directory containing libobs effects".to_string())
}

#[cfg(test)]
mod writable_state_tests {
    use super::*;
    use crate::settings::secrets::{self, SecretStore};

    fn file_store(dir: &std::path::Path) -> SecretStore {
        std::fs::create_dir_all(dir).unwrap();
        secrets::file_store(dir)
    }

    #[test]
    fn shipped_settings_seed_user_config_without_modifying_resources() {
        let temp = std::env::temp_dir().join(format!("revo-settings-{}", uuid::Uuid::new_v4()));
        let store = file_store(&temp.join("secrets"));
        let resources = temp.join("resources/conf");
        std::fs::create_dir_all(&resources).unwrap();
        let user_profile = temp.join("user/data/conf/profile.json");
        let resource_profile = resources.join("profile.json");
        let legacy = resources.join("settings.json");
        let legacy_raw = r#"{"stream_url":" legacy "}"#;
        std::fs::write(&legacy, legacy_raw).unwrap();
        let migrated =
            load_settings_from_paths(&user_profile, &resource_profile, &legacy, &store).unwrap();
        assert_eq!(migrated.stream_url, "legacy");
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), legacy_raw);

        std::fs::remove_file(&user_profile).unwrap();
        let shipped_raw = r#"{"stream_url":" shipped "}"#;
        std::fs::write(&resource_profile, shipped_raw).unwrap();
        let seeded =
            load_settings_from_paths(&user_profile, &resource_profile, &legacy, &store).unwrap();
        assert_eq!(seeded.stream_url, "shipped");
        assert!(user_profile.is_file());
        std::fs::write(&user_profile, r#"{"stream_url":" user "}"#).unwrap();
        let loaded =
            load_settings_from_paths(&user_profile, &resource_profile, &legacy, &store).unwrap();
        assert_eq!(loaded.stream_url, "user");
        assert_eq!(
            std::fs::read_to_string(&resource_profile).unwrap(),
            shipped_raw
        );
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), legacy_raw);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn corrupt_profile_is_preserved_and_recovered_from_backup() {
        let temp = std::env::temp_dir().join(format!("revo-corrupt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let store = file_store(&temp.join("secrets"));
        let profile = temp.join("profile.json");
        let missing = temp.join("missing.json");
        replace_settings(&profile, r#"{"stream_key":"first"}"#).unwrap();
        replace_settings(&profile, r#"{"stream_key":"second"}"#).unwrap();
        std::fs::write(&profile, r#"{"stream_key":"sec"#).unwrap();

        let loaded = load_settings_from_paths(&profile, &missing, &missing, &store).unwrap();
        assert_eq!(loaded.stream_key, "first");
        let kept = std::fs::read_dir(&temp)
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
            .expect("corrupt original is kept");
        assert_eq!(
            std::fs::read_to_string(kept.path()).unwrap(),
            r#"{"stream_key":"sec"#
        );
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn secrets_of_every_profile_move_out_of_the_files() {
        let temp = std::env::temp_dir().join(format!("revo-migrate-{}", uuid::Uuid::new_v4()));
        let store = file_store(&temp.join("secrets"));
        let active = temp.join("conf/profile.json");
        let profiles = temp.join("profiles");
        std::fs::create_dir_all(profiles.join("gaming")).unwrap();
        std::fs::create_dir_all(temp.join("conf")).unwrap();
        let write = |path: &std::path::Path, raw: &str| std::fs::write(path, raw).unwrap();
        write(
            &active,
            r#"{"stream_key":"AAA","active_profile":"main","other":1}"#,
        );
        write(
            &temp.join("conf/profile.json.bak"),
            r#"{"stream_key":"OLD","active_profile":"main"}"#,
        );
        write(
            &profiles.join("gaming/profile.json"),
            r#"{"stream_key":"BBB","active_profile":"main"}"#,
        );
        write(
            &profiles.join("old.json"),
            r#"{"stream_key":"","obs_websocket_password":"PPP"}"#,
        );
        migrate_profiles(&active, &profiles, &store);
        let key = |profile: &str| store.get(profile, STREAM_KEY).unwrap();
        assert_eq!(key("main").as_deref(), Some("AAA"));
        assert_eq!(key("gaming").as_deref(), Some("BBB"));
        assert_eq!(
            store.get("old", WEBSOCKET_PASSWORD).unwrap().as_deref(),
            Some("PPP")
        );
        for path in [
            "conf/profile.json",
            "conf/profile.json.bak",
            "profiles/gaming/profile.json",
            "profiles/old.json",
        ] {
            let raw = std::fs::read_to_string(temp.join(path)).unwrap();
            for secret in ["AAA", "OLD", "BBB", "PPP"] {
                assert!(!raw.contains(secret), "{path}");
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(temp.join(path))
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o777, 0o600, "{path}");
            }
        }
        // Unknown fields survive.
        assert!(std::fs::read_to_string(&active)
            .unwrap()
            .contains("\"other\": 1"));
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn the_placeholder_keeps_the_key_and_anything_mixed_with_it_is_refused() {
        let temp = std::env::temp_dir().join(format!("revo-kept-{}", uuid::Uuid::new_v4()));
        let store = file_store(&temp);
        let mut settings = default_settings();
        let save = |settings: &crate::AppSettings| detach_secrets(settings, &store);
        settings.stream_key = "first".into();
        assert_eq!(save(&settings).unwrap().stream_key, "");
        settings.stream_key = redact_settings(&settings).stream_key;
        assert_eq!(settings.stream_key, KEPT_SECRET);
        save(&settings).unwrap();
        let stored = || store.get("default", STREAM_KEY).unwrap();
        assert_eq!(stored().as_deref(), Some("first"));
        settings.stream_key = format!("{KEPT_SECRET}x");
        assert!(save(&settings).is_err());
        assert_eq!(stored().as_deref(), Some("first"));
        settings.stream_key.clear();
        save(&settings).unwrap();
        assert_eq!(stored(), None);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    #[cfg(debug_assertions)]
    fn development_config_preserves_resource_root_layout() {
        let root = std::env::temp_dir().join(format!("revo-paths-{}", uuid::Uuid::new_v4()));
        assert_eq!(
            settings_path(&root).unwrap(),
            root.join("conf/profile.json")
        );
        let effects = root.join("data/share/obs/libobs");
        std::fs::create_dir_all(&effects).unwrap();
        std::fs::write(effects.join("default.effect"), "").unwrap();
        assert_eq!(
            settings_path(&root).unwrap(),
            root.join("data/conf/profile.json")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
