use std::path::PathBuf;

static APP_START_CWD: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static APP_RESOURCE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static APP_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_app_paths(resource_dir: PathBuf, data_dir: PathBuf) {
    let _ = APP_RESOURCE_DIR.set(resource_dir);
    let _ = APP_DATA_DIR.set(data_dir);
}

// Development-mode workspace anchor, injected by the GUI adapter (the legacy
// adapter's source directory name). unset for non-adapter embedders.
static ADAPTER_DEV_DIR_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_adapter_dev_dir_name(name: &str) {
    let _ = ADAPTER_DEV_DIR_NAME.set(name.to_string());
}

pub fn adapter_dev_dir_name() -> Option<String> {
    ADAPTER_DEV_DIR_NAME.get().cloned()
}

/// Returns `Some(name)` when the startup cwd is the adapter's development
/// source directory.
fn startup_cwd_is_dev_dir(cwd: &std::path::Path) -> bool {
    let Some(name) = adapter_dev_dir_name() else {
        return false;
    };
    cwd.file_name()
        .and_then(|s| s.to_str())
        .map(|s| s == name)
        .unwrap_or(false)
}

pub fn resource_dir() -> Option<&'static PathBuf> {
    APP_RESOURCE_DIR.get()
}

pub fn app_data_dir() -> Option<&'static PathBuf> {
    APP_DATA_DIR.get()
}

fn runtime_app_data_dir_for(
    development: bool,
    data_dir: Option<&PathBuf>,
) -> Result<Option<&PathBuf>, String> {
    if development {
        return Ok(None);
    }
    data_dir
        .map(Some)
        .ok_or_else(|| "app data directory is not initialized".to_string())
}

pub fn runtime_app_data_dir() -> Result<Option<&'static PathBuf>, String> {
    runtime_app_data_dir_for(cfg!(debug_assertions), app_data_dir())
}

pub fn set_startup_cwd(path: PathBuf) {
    let _ = APP_START_CWD.set(path);
}

/// Names the per-user data directory, and the passwords in the system's store.
pub const STANDALONE_APP_ID: &str = "com.revoproject.stream";
/// The same until 0.6.1; `settings::migration` takes that data over.
pub const OLD_APP_ID: &str = "com.klubuntuprojects.revo";

/// Where versions until 0.6.1 kept their data unless told otherwise.
pub fn old_data_dirs() -> Vec<PathBuf> {
    let usual = user_data_dir_from(None, standalone_home());
    let mut dirs: Vec<PathBuf> = usual
        .map(|dir| dir.with_file_name(OLD_APP_ID))
        .into_iter()
        .collect();
    // What the launcher of the Windows packages names.
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.insert(0, PathBuf::from(local).join(OLD_APP_ID));
    }
    dirs.dedup();
    dirs
}

/// Per-user data directory for a process that has no GUI framework to ask:
/// the environment variable wins, then the platform standard location.
fn user_data_dir_from(
    override_dir: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        let path = PathBuf::from(dir);
        if path.as_os_str() != "" {
            return Some(path);
        }
    }
    let home = home?;
    #[cfg(target_os = "macos")]
    {
        return Some(
            home.join("Library")
                .join("Application Support")
                .join(STANDALONE_APP_ID),
        );
    }
    #[cfg(target_os = "windows")]
    {
        return Some(home.join(STANDALONE_APP_ID));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Some(home.join(".local").join("share").join(STANDALONE_APP_ID))
    }
}

fn standalone_home() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Resource directory for a standalone process: inside a macOS `.app` the
/// runtime lives in `Contents/Resources`, elsewhere next to the binary.
fn standalone_resource_dir(exe_dir: &std::path::Path) -> PathBuf {
    if exe_dir.file_name().and_then(|name| name.to_str()) == Some("MacOS") {
        if let Some(parent) = exe_dir.parent() {
            let resources = parent.join("Resources");
            if resources.is_dir() {
                return resources;
            }
        }
    }
    exe_dir.to_path_buf()
}

/// Wires the paths a GUI adapter would normally provide. Called by the engine
/// process (and by any future standalone host) before it touches settings or
/// logs; a release build refuses to write without them.
pub fn init_standalone_app_paths() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("failed to locate exe: {e}"))?;
    let exe_dir = exe.parent().ok_or("executable has no parent directory")?;
    let data_dir = user_data_dir_from(std::env::var_os("REVO_DATA_DIR"), standalone_home())
        .ok_or("no per-user data directory is available")?;
    set_startup_cwd(std::env::current_dir().unwrap_or_else(|_| exe_dir.to_path_buf()));
    set_app_paths(
        std::env::var_os("REVO_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| standalone_resource_dir(exe_dir)),
        data_dir,
    );
    Ok(())
}

pub fn startup_cwd() -> Result<PathBuf, String> {
    if let Some(path) = APP_START_CWD.get() {
        return Ok(path.clone());
    }
    std::env::current_dir().map_err(|e| format!("failed to get current dir: {e}"))
}

pub fn runtime_logs_root_dir() -> Result<PathBuf, String> {
    if let Some(data_dir) = runtime_app_data_dir()? {
        return Ok(data_dir.join("logs"));
    }
    let cwd = startup_cwd()?;
    if startup_cwd_is_dev_dir(&cwd) {
        if let Some(parent) = cwd.parent() {
            return Ok(parent.join("logs"));
        }
        return Ok(cwd.join("..").join("logs"));
    }

    if let Some(dev_name) = adapter_dev_dir_name() {
        let dev_dir = cwd.join(&dev_name);
        if dev_dir.is_dir() {
            return Ok(cwd.join("logs"));
        }
    }

    let data_dir = crate::settings::core::runtime_data_dir()?;
    if let Some(parent) = data_dir.parent() {
        if startup_cwd_is_dev_dir(parent) {
            if let Some(grand_parent) = parent.parent() {
                return Ok(grand_parent.join("logs"));
            }
        }
        return Ok(parent.join("logs"));
    }
    Ok(data_dir.join("..").join("logs"))
}

/// Bytes the current user may still write on the disk holding `path`.
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    let dir = if path.is_dir() { path } else { path.parent()? };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let dir = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: `stat` is written by a successful call before it is read.
        unsafe {
            let mut stat: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(dir.as_ptr(), &mut stat) != 0 {
                return None;
            }
            #[allow(clippy::unnecessary_cast)] // the field types differ by platform
            Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        extern "system" {
            fn GetDiskFreeSpaceExW(
                directory: *const u16,
                available: *mut u64,
                total: *mut u64,
                free: *mut u64,
            ) -> i32;
        }
        let dir: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut available = 0;
        // SAFETY: a terminated string and one valid out pointer.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                dir.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(available)
    }
}

/// Largest document accepted for import.
const MAX_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Reads a file the user picked for import, refusing oversized ones and
/// anything that is not a regular file (a pipe would block the engine).
pub fn read_limited(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut text = String::new();
    let read = std::fs::File::open(path)?
        .take(MAX_IMPORT_BYTES + 1)
        .read_to_string(&mut text)?;
    if read as u64 > MAX_IMPORT_BYTES {
        return Err(std::io::Error::other("the file is larger than 16 MiB"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_requires_initialized_app_data_without_cwd_fallback() {
        let data = PathBuf::from("/user/app-data");
        assert_eq!(
            runtime_app_data_dir_for(false, Some(&data)).unwrap(),
            Some(&data)
        );
        assert!(runtime_app_data_dir_for(false, None).is_err());
    }

    #[test]
    fn standalone_data_dir_prefers_the_override() {
        let home = PathBuf::from("/home/user");
        let override_dir = std::ffi::OsString::from("/mnt/revo-data");
        assert_eq!(
            user_data_dir_from(Some(override_dir), Some(home.clone())).unwrap(),
            PathBuf::from("/mnt/revo-data")
        );
    }

    #[test]
    fn standalone_data_dir_falls_back_to_the_platform_standard() {
        let home = PathBuf::from("/home/user");
        let resolved =
            user_data_dir_from(None, Some(home.clone())).expect("a home directory resolves");
        #[cfg(target_os = "macos")]
        let expected = home.join("Library").join("Application Support");
        #[cfg(target_os = "windows")]
        let expected = home.clone();
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let expected = home.join(".local").join("share");
        assert_eq!(resolved, expected.join(STANDALONE_APP_ID));
    }

    #[test]
    fn standalone_data_dir_needs_a_home_or_an_override() {
        assert!(user_data_dir_from(None, None).is_none());
    }

    #[test]
    fn a_macos_bundle_takes_its_resources_directory() {
        let root = std::env::temp_dir().join(format!(
            "revo-app-paths-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let macos = root.join("Contents").join("MacOS");
        let resources = root.join("Contents").join("Resources");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&resources).unwrap();
        assert_eq!(standalone_resource_dir(&macos), resources);
        // A loose binary keeps its own directory as the resource root.
        assert_eq!(standalone_resource_dir(&root), root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn free_space_is_known_for_existing_directories_only() {
        let file = std::env::temp_dir().join("revo-not-created");
        assert!(free_space(&file).is_some_and(|free| free > 0));
        assert_eq!(free_space(std::path::Path::new("/no/such/dir/x")), None);
    }

    #[test]
    fn imports_are_bounded_regular_files() {
        let path = std::env::temp_dir().join(format!("revo-import-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(read_limited(&path).unwrap(), "{}");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_IMPORT_BYTES + 1)
            .unwrap();
        assert!(read_limited(&path).is_err());
        assert!(read_limited(&std::env::temp_dir()).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn development_keeps_existing_paths() {
        let data = PathBuf::from("/user/app-data");
        assert_eq!(runtime_app_data_dir_for(true, Some(&data)).unwrap(), None);
        assert_eq!(runtime_app_data_dir_for(true, None).unwrap(), None);
    }
}
