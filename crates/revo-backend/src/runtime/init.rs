#[derive(Debug)]
struct ModuleCandidate {
    name: String,
    bin_path: String,
    data_path: String,
}

/// OBS parses several paths itself (including shader includes and module globs).
/// Keep filesystem paths native for Rust, but pass normalized paths over FFI.
fn obs_path(path: &std::path::Path, trailing_separator: bool) -> Result<std::ffi::CString, String> {
    let mut value = path.to_string_lossy().into_owned();
    if let Some(stripped) = value.strip_prefix("\\\\?\\") {
        value = stripped.to_owned();
    }
    if cfg!(windows) {
        value = value.replace('\\', "/");
    }
    if trailing_separator {
        while value.ends_with('/') {
            value.pop();
        }
        value.push('/');
    }
    std::ffi::CString::new(value).map_err(|_| "OBS path contains an embedded NUL".to_string())
}

fn obs_env_path(path: &std::path::Path) -> String {
    obs_path(path, false)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn resolve_obs_dir(root: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let Some(raw) = std::env::var_os("REVO_OBS_PATH") else {
        return Ok(root.join("core"));
    };
    let supplied = std::path::PathBuf::from(raw);
    let candidate = if supplied.is_file() {
        supplied
            .parent()
            .and_then(std::path::Path::parent)
            .map(std::path::Path::to_path_buf)
            .ok_or_else(|| {
                "--obs-path must point to libobs or its installation directory".to_string()
            })?
    } else if supplied.is_dir() {
        if supplied.join("libobs.so").is_file() || supplied.join("obs.dll").is_file() {
            if supplied.file_name().and_then(|name| name.to_str()) == Some("lib") {
                supplied.parent().unwrap_or(&supplied).to_path_buf()
            } else {
                supplied
            }
        } else if supplied.join("lib/libobs.so").is_file() || supplied.join("lib/obs.dll").is_file()
        {
            supplied
                .join("lib")
                .parent()
                .unwrap_or(&supplied)
                .to_path_buf()
        } else {
            return Err(format!(
                "--obs-path does not contain libobs.so or obs.dll: {}",
                supplied.display()
            ));
        }
    } else {
        return Err(format!("--obs-path does not exist: {}", supplied.display()));
    };

    let mut paths = Vec::new();
    if let Some(existing) = std::env::var_os(if cfg!(windows) {
        "PATH"
    } else {
        "LD_LIBRARY_PATH"
    }) {
        paths.extend(std::env::split_paths(&existing));
    }
    if !paths.iter().any(|path| path == &candidate) {
        paths.insert(0, candidate.clone());
    }
    let joined = std::env::join_paths(paths)
        .map_err(|error| format!("invalid OBS library path: {error}"))?;
    if cfg!(windows) {
        std::env::set_var("PATH", joined);
    } else {
        std::env::set_var("LD_LIBRARY_PATH", joined);
    }
    eprintln!("[obs] using manual libobs path: {}", candidate.display());
    Ok(candidate)
}

#[cfg(test)]
mod obs_path_tests {
    use super::{obs_path, should_shutdown};
    use std::path::Path;

    #[test]
    fn obs_paths_have_forward_slashes_and_optional_trailing_separator() {
        let path = if cfg!(windows) {
            Path::new(r"\\?\C:\revo\data\obs")
        } else {
            Path::new("/revo/data/obs")
        };
        let value = obs_path(path, true).unwrap().into_string().unwrap();
        assert!(value.ends_with('/'));
        assert!(!value.ends_with("//"));
        if cfg!(windows) {
            assert_eq!(value, "C:/revo/data/obs/");
        }
    }

    #[test]
    fn shutdown_is_required_for_initialized_or_partially_started_core() {
        assert!(!should_shutdown(false, false));
        assert!(should_shutdown(true, false));
        assert!(should_shutdown(false, true));
        assert!(should_shutdown(true, true));
    }
}

fn should_shutdown(initialized: bool, core_started: bool) -> bool {
    initialized || core_started
}

unsafe extern "C" fn collect_module_candidate(
    param: *mut std::os::raw::c_void,
    info: *const revo_lib::obs::obs_module_info2,
) {
    if param.is_null() || info.is_null() {
        return;
    }

    let info_ref = unsafe { &*info };
    if info_ref.bin_path.is_null() || info_ref.data_path.is_null() || info_ref.name.is_null() {
        return;
    }

    let name = unsafe { std::ffi::CStr::from_ptr(info_ref.name) }
        .to_string_lossy()
        .to_string();
    let bin_path = unsafe { std::ffi::CStr::from_ptr(info_ref.bin_path) }
        .to_string_lossy()
        .to_string();
    let data_path = unsafe { std::ffi::CStr::from_ptr(info_ref.data_path) }
        .to_string_lossy()
        .to_string();

    let out = unsafe { &mut *(param as *mut Vec<ModuleCandidate>) };
    out.push(ModuleCandidate {
        name,
        bin_path,
        data_path,
    });
}

#[cfg(target_os = "linux")]
fn linux_library_available(name: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(name) else {
        return false;
    };
    unsafe {
        let handle = libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if handle.is_null() {
            false
        } else {
            libc::dlclose(handle);
            true
        }
    }
}

/// Removes the `[obs-websocket]` section earlier versions wrote, password
/// included. The module is never loaded, so the section only exposed a secret.
fn remove_websocket_config(conf_dir: &std::path::Path) -> Result<(), String> {
    let path = conf_dir.join("global.ini");
    let existing = match std::fs::read_to_string(&path) {
        Ok(existing) => existing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let mut in_section = false;
    let mut found = false;
    let kept: Vec<&str> = existing
        .lines()
        .filter(|line| {
            let line = line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                in_section = line.eq_ignore_ascii_case("[obs-websocket]");
                found |= in_section;
            }
            !in_section
        })
        .collect();
    if !found {
        return Ok(());
    }
    crate::utils::atomic::write(&path, format!("{}\n", kept.join("\n").trim_end()))
        .map_err(|e| format!("write {}: {e}", path.display()))
}

#[cfg(test)]
#[test]
fn stored_websocket_password_is_removed() {
    let dir = std::env::temp_dir().join(format!("revo-ws-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    remove_websocket_config(&dir).unwrap();
    let ini = dir.join("global.ini");
    std::fs::write(
        &ini,
        "[A]\nx=1\n\n[obs-websocket]\nServerPassword=s\n[B]\ny=2\n",
    )
    .unwrap();
    remove_websocket_config(&dir).unwrap();
    assert_eq!(
        std::fs::read_to_string(&ini).unwrap(),
        "[A]\nx=1\n\n[B]\ny=2\n"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

pub fn start_with_platform(
    runtime: &mut crate::ObsRuntime,
    platform: &dyn super::lifecycle::ObsPlatform,
    root_dir: Option<String>,
) -> Result<String, String> {
    if runtime.initialized {
        return Ok("OBS already initialized".to_string());
    }
    if runtime.core_started {
        shutdown_with_platform(runtime, platform)?;
    }

    #[cfg(target_os = "linux")]
    let has_display =
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    #[cfg(target_os = "linux")]
    if !has_display {
        return Err("No display found (DISPLAY/WAYLAND_DISPLAY). Run under a desktop session or set DISPLAY.".to_string());
    }
    #[cfg(target_os = "linux")]
    eprintln!(
        "[capture] session={} DISPLAY={} WAYLAND_DISPLAY={} XDG_CURRENT_DESKTOP={}",
        std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".to_string()),
        std::env::var("DISPLAY").unwrap_or_else(|_| "unset".to_string()),
        std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "unset".to_string()),
        std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".to_string()),
    );

    #[cfg(target_os = "linux")]
    if std::env::var_os("REVO_FORCE_SOFTWARE_GL").is_some() {
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        std::env::set_var("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe");
    }

    let saved_settings = crate::settings::core::settings_get()
        .unwrap_or_else(|_| revo_core::settings::default_settings());
    let video_config = crate::settings::output_config::VideoConfig::from_settings(&saved_settings);
    let audio_config = crate::settings::output_config::AudioConfig::from_settings(&saved_settings);
    let mut obs_vst_enabled = false;
    let mut built_in_browser_enabled = false;
    if let Ok(settings) = crate::settings::core::settings_get() {
        let pref = settings
            .encoder_preference
            .unwrap_or_else(|| "hardware".to_string())
            .trim()
            .to_lowercase();
        runtime.video_encoder_preference = match pref.as_str() {
            "nvenc_legacy" | "nvenc-legacy" | "nvenclegacy" | "nvidia_legacy" => {
                crate::VideoEncoderPreference::NvencLegacy
            }
            "nvenc" | "nvidia" | "obs_nvenc_h264" | "obs_nvenc_h264_tex" => {
                crate::VideoEncoderPreference::Nvenc
            }
            "software" | "x264" | "obs_x264" | "legacy" | "legacy_x264" => {
                crate::VideoEncoderPreference::Software
            }
            _ => crate::VideoEncoderPreference::Hardware,
        };
        obs_vst_enabled = settings.obs_vst_enabled.unwrap_or(false);
        built_in_browser_enabled = settings.built_in_browser_enabled.unwrap_or(false);
    }

    let root = crate::settings::core::resolve_root_dir(root_dir)?;
    let data_dir = if root.join("data/share/obs/libobs/default.effect").exists() {
        root.join("data")
    } else {
        root.clone()
    };
    let core_dir = resolve_obs_dir(&root)?;
    let data_ffmpeg_bin = data_dir.join("bin");
    let core_ffmpeg_bin = core_dir.join("bin");
    let ffmpeg_bin = if data_ffmpeg_bin.is_dir() {
        data_ffmpeg_bin.clone()
    } else {
        core_ffmpeg_bin.clone()
    };
    #[cfg(target_os = "macos")]
    {
        // libobs dlopens the graphics module string directly and macOS
        // dyld neither appends .dylib nor searches the staged core/lib,
        // so record absolute paths of the staged modules. A previously
        // winning module (or an external override) is tried first.
        let mut candidates: Vec<String> = Vec::new();
        if let Some(existing) = std::env::var_os("REVO_GRAPHICS_MODULE") {
            candidates.push(existing.to_string_lossy().into_owned());
        }
        for module in ["libobs-metal.dylib", "libobs-opengl.dylib"] {
            let candidate = core_dir.join("lib").join(module);
            if candidate.is_file() {
                candidates.push(candidate.display().to_string());
            }
        }
        std::env::set_var("REVO_GRAPHICS_MODULE_CANDIDATES", candidates.join("\n"));
        eprintln!(
            "[init] graphics module candidates: {}",
            candidates.join(" | ")
        );
    }
    let conf_dir =
        if !cfg!(debug_assertions) || cfg!(any(target_os = "windows", target_os = "macos")) {
            crate::settings::core::runtime_data_dir()?.join("conf")
        } else {
            data_dir.join("conf")
        };
    std::fs::create_dir_all(&conf_dir)
        .map_err(|e| format!("failed to create OBS config directory: {e}"))?;
    let data_plugins_dir = data_dir.join("lib/obs-plugins");
    let data_plugin_data_dir = data_dir.join("share/obs/obs-plugins/%module%");
    let core_plugins_dir = core_dir.join("lib/obs-plugins");
    let core_plugin_data_dir = core_dir.join("share/obs/obs-plugins/%module%");
    let bundled_plugins_dir = if core_plugins_dir.is_dir() {
        core_plugins_dir.clone()
    } else {
        data_plugins_dir.clone()
    };
    let bundled_plugin_data_dir = if core_plugins_dir.is_dir() {
        core_plugin_data_dir.clone()
    } else {
        data_plugin_data_dir.clone()
    };
    #[cfg(target_os = "macos")]
    let bundled_plugins_dir = bundled_plugins_dir.join("%module%.plugin/Contents/MacOS");
    let runtime_plugins_dir = crate::settings::core::runtime_plugins_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("data/plugins"));
    #[cfg(target_os = "macos")]
    let runtime_plugins_dir = runtime_plugins_dir.join("%module%.plugin/Contents/MacOS");
    let legacy_runtime_plugins_dir = crate::settings::core::legacy_runtime_plugins_dir()
        .unwrap_or_else(|_| {
            if cfg!(debug_assertions) {
                match crate::utils::fs::adapter_dev_dir_name() {
                    Some(dev_dir) => std::path::PathBuf::from(format!("{dev_dir}/data/plugins")),
                    None => std::path::PathBuf::from("data/plugins"),
                }
            } else {
                std::path::PathBuf::from("data/plugins")
            }
        });
    let runtime_plugin_data_dir = if runtime_plugins_dir.join("data").is_dir() {
        runtime_plugins_dir.join("data").join("%module%")
    } else {
        runtime_plugins_dir.join("%module%")
    };
    let configured_plugins_dir = crate::settings::core::settings_get()
        .ok()
        .and_then(|s| s.obs_plugins_path)
        .map(|raw| raw.trim().to_string())
        .filter(|raw| !raw.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir());
    let custom_plugins_dir = configured_plugins_dir;
    let custom_plugin_data_dir = custom_plugins_dir.as_ref().and_then(|dir| {
        if dir.join("data").is_dir() {
            Some(dir.join("data").join("%module%"))
        } else {
            Some(dir.join("%module%"))
        }
    });
    let legacy_runtime_plugin_data_dir = if legacy_runtime_plugins_dir.join("data").is_dir() {
        legacy_runtime_plugins_dir.join("data").join("%module%")
    } else {
        legacy_runtime_plugins_dir.join("%module%")
    };

    let runtime_plugins =
        crate::settings::plugins_profiles::list_runtime_plugins_internal().unwrap_or_default();
    eprintln!(
        "[plugins] obs_start runtime_plugins_dir={} discovered_count={}",
        runtime_plugins_dir.to_string_lossy(),
        runtime_plugins.len()
    );
    let active_plugin_profile =
        crate::settings::plugins_profiles::plugin_profile_active_name_internal()
            .unwrap_or_else(|_| "default".to_string());
    let enabled_plugin_modules: std::collections::HashSet<String> =
        crate::settings::plugins_profiles::plugin_profile_get_internal(&active_plugin_profile)
            .ok()
            .map(|p| {
                p.enabled_modules
                    .into_iter()
                    .collect::<std::collections::HashSet<_>>()
            })
            .unwrap_or_else(|| {
                runtime_plugins
                    .iter()
                    .map(|p| p.module_name.clone())
                    .collect()
            });
    eprintln!(
        "[plugins] obs_start active_profile={} enabled_count={}",
        active_plugin_profile,
        enabled_plugin_modules.len()
    );
    let core_data_dir = core_dir.join("share/obs");
    let data_share_dir = data_dir.join("share/obs");

    ensure_libobs_effects(&data_dir, &core_dir)?;
    let _ = std::env::set_current_dir(&data_dir);

    let locale = std::ffi::CString::new("en-US").map_err(|_| "locale string".to_string())?;
    let conf = obs_path(&conf_dir, false)?;
    let path_separator = if cfg!(windows) { ";" } else { ":" };

    let data_path = [
        obs_env_path(&data_share_dir),
        obs_env_path(&data_share_dir.join("libobs")),
        obs_env_path(&core_data_dir),
    ]
    .join(path_separator);
    std::env::set_var("OBS_DATA_PATH", data_path);
    let mut plugin_path_parts = vec![
        obs_env_path(&bundled_plugins_dir),
        obs_env_path(&runtime_plugins_dir),
    ];
    if legacy_runtime_plugins_dir != runtime_plugins_dir {
        plugin_path_parts.push(obs_env_path(&legacy_runtime_plugins_dir));
    }
    let plugin_path = plugin_path_parts.join(path_separator);
    std::env::set_var("OBS_PLUGIN_PATH", plugin_path);
    if ffmpeg_bin.exists() {
        let mut path_parts: Vec<String> = Vec::new();
        path_parts.push(obs_env_path(&ffmpeg_bin));
        if cfg!(windows) && core_dir.join("lib").is_dir() {
            path_parts.push(obs_env_path(&core_dir.join("lib")));
        }
        #[cfg(windows)]
        add_library_directory(&core_dir.join("lib"));
        if core_ffmpeg_bin != ffmpeg_bin && core_ffmpeg_bin.exists() {
            path_parts.push(obs_env_path(&core_ffmpeg_bin));
        }
        if data_ffmpeg_bin != ffmpeg_bin && data_ffmpeg_bin.exists() {
            path_parts.push(obs_env_path(&data_ffmpeg_bin));
        }
        if let Ok(old_path) = std::env::var("PATH") {
            path_parts.push(old_path);
            let new_path = path_parts.join(path_separator);
            std::env::set_var("PATH", new_path);
        }
        std::env::set_var("OBS_FFMPEG_PATH", &ffmpeg_bin);
        let mux = ffmpeg_bin.join(if cfg!(windows) {
            "obs-ffmpeg-mux.exe"
        } else {
            "obs-ffmpeg-mux"
        });
        if mux.is_file() {
            place_mux_helper(&mux);
            std::env::set_var("OBS_FFMPEG_MUX_PATH", mux);
        }
    }

    if let Err(err) = remove_websocket_config(&conf_dir) {
        eprintln!("[websocket] stale config not removed: {err}");
    }

    unsafe {
        // Must match the `obs_logger` module gate in `logging/mod.rs`:
        // `obs_log_handler` has no macOS `VaListParam` layout, so macOS builds
        // keep libobs' own logging.
        #[cfg(any(
            target_os = "windows",
            all(target_os = "linux", target_arch = "x86_64")
        ))]
        revo_lib::obs::base_set_log_handler(
            Some(crate::logging::obs_logger::obs_log_handler),
            std::ptr::null_mut(),
        );
    }

    platform.startup(&locale, &conf)?;
    runtime.core_started = true;
    eprintln!("[init] obs_startup ok");
    crate::sources::alsa::guard_destruction();

    let setup_result = (|| -> Result<(), String> {
        unsafe {
            let data_share_c = obs_path(&data_share_dir, true)?;
            revo_lib::obs::obs_add_data_path(data_share_c.as_ptr());

            let data_share_libobs = obs_path(&data_share_dir.join("libobs"), true)?;
            revo_lib::obs::obs_add_data_path(data_share_libobs.as_ptr());

            let core_data_c = obs_path(&core_data_dir, true)?;
            revo_lib::obs::obs_add_data_path(core_data_c.as_ptr());

            let libobs_core = obs_path(&core_data_dir.join("libobs"), true)?;
            revo_lib::obs::obs_add_data_path(libobs_core.as_ptr());

            let libobs_data = obs_path(&data_share_dir.join("libobs"), true)?;
            revo_lib::obs::obs_add_data_path(libobs_data.as_ptr());

            let bin_dir_c = obs_path(&bundled_plugins_dir, true)?;
            let data_dir_c = obs_path(&bundled_plugin_data_dir, true)?;
            revo_lib::obs::obs_add_module_path(bin_dir_c.as_ptr(), data_dir_c.as_ptr());

            let runtime_bin_dir_c = obs_path(&runtime_plugins_dir, true)?;
            let runtime_data_dir_c = obs_path(&runtime_plugin_data_dir, true)?;
            revo_lib::obs::obs_add_module_path(
                runtime_bin_dir_c.as_ptr(),
                runtime_data_dir_c.as_ptr(),
            );

            if legacy_runtime_plugins_dir != runtime_plugins_dir {
                let legacy_runtime_bin_dir_c = obs_path(&legacy_runtime_plugins_dir, true)?;
                let legacy_runtime_data_dir_c = obs_path(&legacy_runtime_plugin_data_dir, true)?;
                revo_lib::obs::obs_add_module_path(
                    legacy_runtime_bin_dir_c.as_ptr(),
                    legacy_runtime_data_dir_c.as_ptr(),
                );
            }

            if let (Some(custom_dir), Some(custom_data)) =
                (custom_plugins_dir.as_ref(), custom_plugin_data_dir.as_ref())
            {
                let custom_bin_dir_c = obs_path(custom_dir, true)?;
                let custom_data_dir_c = obs_path(custom_data, true)?;
                revo_lib::obs::obs_add_module_path(
                    custom_bin_dir_c.as_ptr(),
                    custom_data_dir_c.as_ptr(),
                );
            }
        }

        eprintln!(
            "[init] calling reset_video_audio with candidates: {:?}",
            super::helpers::graphics_module_candidates()
                .iter()
                .map(|c| c.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        );
        if let Err(error) = reset_video_audio(&video_config, &audio_config) {
            // obs_startup already created the core, so retrying without a
            // teardown would hit "Tried to call obs_startup more than once".
            eprintln!("[init] reset_video_audio failed, releasing obs core");
            return Err(error);
        }
        runtime.scene_resolution = format!("{}x{}", video_config.base.0, video_config.base.1);
        runtime.video_config = Some(video_config);
        eprintln!("[init] reset_video_audio ok: {video_config:?}");

        unsafe {
            crate::sources::browser_native::prepare(
                &core_plugins_dir,
                saved_settings.ui_profile.as_ref(),
            );
            let snapshots =
                built_in_browser_enabled && !crate::sources::browser_native::available();
            crate::sources::browser::set_enabled(snapshots);

            let mut candidates: Vec<ModuleCandidate> = Vec::new();
            let mut loaded_module_paths = std::collections::HashSet::new();
            let mut duplicate_module_paths = 0usize;
            revo_lib::obs::obs_find_modules2(
                Some(collect_module_candidate),
                &mut candidates as *mut _ as *mut std::os::raw::c_void,
            );

            let blocked_modules = [
                "decklink",
                "obs-browser",
                "frontend-tools",
                "libcef",
                "libegl",
                "libglesv2",
                "libvk_swiftshader",
                "chrome_elf",
                "dxcompiler",
                "dxil",
                // obs-websocket reads its settings through the frontend config
                // API (obs_frontend_get_app_config). The engine runs headless and
                // never registers frontend callbacks, so that call returns NULL
                // and the module segfaults inside config_has_user_value during
                // obs_init_module — taking the whole engine down on boot
                // (coredump: pthread_mutex_lock <- config_has_user_value <-
                // obs-websocket module_load). The websocket server cannot work
                // without the frontend API, so the module is skipped entirely.
                "obs-websocket",
            ];

            let mut plugin_trust = crate::settings::plugin_trust::PluginTrust::load()?;
            let plugin_roots: Vec<std::path::PathBuf> = [
                crate::settings::core::runtime_plugins_dir().ok(),
                crate::settings::core::legacy_runtime_plugins_dir().ok(),
                custom_plugins_dir.clone(),
            ]
            .into_iter()
            .flatten()
            .filter_map(|dir| std::fs::canonicalize(dir).ok())
            .collect();
            for module in candidates {
                let module_path = std::path::Path::new(&module.bin_path);
                let module_key = std::fs::canonicalize(module_path)
                    .unwrap_or_else(|_| module_path.to_path_buf())
                    .to_string_lossy()
                    .to_string();
                if !loaded_module_paths.insert(module_key) {
                    duplicate_module_paths += 1;
                    continue;
                }
                let normalized_name = module.name.to_lowercase();

                if normalized_name.contains("obs-vst") && !obs_vst_enabled {
                    eprintln!(
                        "[plugins] obs-vst disabled in settings (enable in Settings -> Other)"
                    );
                    continue;
                }
                #[cfg(target_os = "linux")]
                if normalized_name.contains("vlc-video") && !linux_library_available("libvlc.so.5")
                {
                    eprintln!("[plugins] skipped vlc-video because libvlc.so.5 is unavailable");
                    continue;
                }

                let blocked = blocked_modules
                    .iter()
                    .any(|entry| normalized_name == *entry || normalized_name.contains(entry))
                    || (cfg!(target_os = "linux")
                        && ["obs-qsv11", "obs-nvenc"]
                            .iter()
                            .any(|entry| normalized_name.contains(entry)));
                let own_browser = std::fs::canonicalize(module_path)
                    .is_ok_and(|path| crate::sources::browser_native::is_module(&path));
                if blocked && !own_browser {
                    eprintln!("[plugins] skipped blocked module {}", module.name);
                    continue;
                }

                // Compared as paths: a sibling directory sharing the prefix is
                // not inside.
                let real_path = std::fs::canonicalize(module_path)
                    .unwrap_or_else(|_| module_path.to_path_buf());
                let is_runtime_plugin = plugin_roots
                    .iter()
                    .any(|root| real_path.starts_with(root) || module_path.starts_with(root));
                if is_runtime_plugin && !enabled_plugin_modules.contains(&module.name) {
                    eprintln!("[plugins] skipped disabled runtime module {}", module.name);
                    continue;
                }
                if is_runtime_plugin {
                    if let Err(reason) = plugin_trust.check(&module.name, &real_path) {
                        eprintln!("[plugins] not loading {}: {reason}", module.name);
                        crate::push_debug_log_entry(
                            "[plugins] refused".to_string(),
                            Some(serde_json::json!({ "module": module.name, "reason": reason })),
                        );
                        continue;
                    }
                }

                let bin = match std::ffi::CString::new(module.bin_path.as_str()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let data = match std::ffi::CString::new(module.data_path.as_str()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

                let mut mod_ptr: *mut revo_lib::obs::obs_module_t = std::ptr::null_mut();
                let open_result = revo_lib::obs::obs_open_module(
                    &mut mod_ptr as *mut _,
                    bin.as_ptr(),
                    data.as_ptr(),
                );
                if open_result == revo_lib::obs::MODULE_SUCCESS as i32 && !mod_ptr.is_null() {
                    if !revo_lib::obs::obs_init_module(mod_ptr) {
                        eprintln!("[plugins] failed to initialize {}", module.name);
                    }
                } else {
                    eprintln!(
                        "[plugins] failed to open {} (code {})",
                        module.name, open_result
                    );
                }
            }
            if let Err(error) = plugin_trust.save() {
                eprintln!("[plugins] approvals not saved: {error}");
            }
            if duplicate_module_paths > 0 {
                eprintln!("[plugins] skipped {duplicate_module_paths} duplicate module paths");
            }

            revo_lib::obs::obs_post_load_modules();
            // The macOS target extends this list with its platform capture
            // types; on the other targets the binding is never mutated.
            #[allow(unused_mut)]
            let mut capture_types = [
                "xshm_input_v2",
                "xshm_input",
                "xcomposite_input",
                "window_capture",
                "monitor_capture",
                "pipewire_screen_capture",
            ]
            .to_vec();
            #[cfg(target_os = "macos")]
            capture_types.extend(["screen_capture", "display_capture"]);
            let mut registered_capture_types = Vec::new();
            for expected in capture_types {
                let id = std::ffi::CString::new(expected).unwrap();
                let mut found = false;
                let mut index = 0;
                loop {
                    let mut current: *const std::os::raw::c_char = std::ptr::null();
                    if !revo_lib::obs::obs_enum_input_types(index, &mut current) {
                        break;
                    }
                    if !current.is_null()
                        && std::ffi::CStr::from_ptr(current).to_bytes() == id.as_bytes()
                    {
                        found = true;
                        break;
                    }
                    index += 1;
                }
                if found {
                    registered_capture_types.push(expected);
                } else {
                    eprintln!("[capture] source unavailable: {expected} (required OBS module or portal integration is not registered)");
                }
            }
            eprintln!(
                "[capture] registered source types: {}",
                if registered_capture_types.is_empty() {
                    "none".to_string()
                } else {
                    registered_capture_types.join(", ")
                }
            );
            if snapshots {
                if let Err(err) = crate::sources::browser::register() {
                    eprintln!("[browser] source registration unavailable: {err}");
                }
            }

            // Stworz transition source PO zaladowaniu modulow (cut_transition z obs-transitions)
            if runtime.transition_source.is_null() {
                let transition_id = std::ffi::CString::new("cut_transition").unwrap();
                let transition_name = std::ffi::CString::new("revo_transition").unwrap();
                let transition = revo_lib::obs::obs_source_create(
                    transition_id.as_ptr(),
                    transition_name.as_ptr(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                if !transition.is_null() {
                    revo_lib::obs::obs_set_output_source(0, transition);
                    runtime.transition_source = transition;
                    runtime.live_transition_kind = "cut".to_string();
                }
            }
        }

        ensure_scene(runtime, &root)?;
        Ok(())
    })();
    if let Err(error) = setup_result {
        if let Err(cleanup_error) = shutdown_with_platform(runtime, platform) {
            eprintln!("[init] failed to clean up partially started OBS core: {cleanup_error}");
        }
        return Err(error);
    }

    crate::devices::levels::init_audio_volmeters();

    runtime.initialized = true;
    revo_lib::runtime::set_initialized(true);
    Ok("OBS initialized".to_string())
}

pub fn shutdown_with_platform(
    runtime: &mut crate::ObsRuntime,
    platform: &dyn super::lifecycle::ObsPlatform,
) -> Result<String, String> {
    if !should_shutdown(runtime.initialized, runtime.core_started) {
        return Ok("OBS already shut down".to_string());
    }
    super::replay::stop(runtime);
    super::virtual_camera::stop(runtime);
    super::helpers::stop_recording_internal(runtime);
    super::helpers::stop_streaming_internal(runtime);
    // Disabled first, so no source reopens a browser that was just closed.
    crate::sources::browser::set_enabled(false);
    crate::sources::browser_interact::close_all();
    cleanup_scene(runtime);
    crate::sources::browser::shutdown_all();
    crate::devices::levels::cleanup_audio_volmeters();
    super::global_audio::release(runtime);
    unsafe {
        if !runtime.transition_source.is_null() {
            revo_lib::obs::obs_source_release(runtime.transition_source);
            runtime.transition_source = std::ptr::null_mut();
        }
    }
    let shutdown_result = platform.shutdown();
    runtime.core_started = false;
    runtime.initialized = false;
    revo_lib::runtime::set_initialized(false);
    shutdown_result?;
    Ok("OBS shut down".to_string())
}

pub fn ensure_scene(
    runtime: &mut crate::ObsRuntime,
    root: &std::path::PathBuf,
) -> Result<(), String> {
    if !runtime.scenes.is_empty() {
        return Ok(());
    }

    let scene_name = std::ffi::CString::new("revo_scene").map_err(|_| "scene name".to_string())?;
    let scene = unsafe { revo_lib::obs::obs_scene_create(scene_name.as_ptr()) };
    if scene.is_null() {
        return Err("failed to create scene".to_string());
    }

    let mut accent_item: *mut revo_lib::obs::obs_scene_item = std::ptr::null_mut();
    let mut text_item: *mut revo_lib::obs::obs_scene_item = std::ptr::null_mut();

    unsafe {
        if cfg!(debug_assertions) {
            let accent = create_color_source("revo_accent", 0xFF1E90FF, 420, 220);
            let text = create_text_source("RevoStream", 32);

            accent_item = revo_lib::obs::obs_scene_add(scene, accent);
            if !accent_item.is_null() {
                let pos = revo_lib::obs::vec2 {
                    __bindgen_anon_1: revo_lib::obs::vec2__bindgen_ty_1 {
                        __bindgen_anon_1: revo_lib::obs::vec2__bindgen_ty_1__bindgen_ty_1 {
                            x: 60.0,
                            y: 60.0,
                        },
                    },
                };
                revo_lib::obs::obs_sceneitem_set_pos(accent_item, &pos);
                revo_lib::obs::obs_sceneitem_set_visible(accent_item, true);
            }
            text_item = revo_lib::obs::obs_scene_add(scene, text);
            if !text_item.is_null() {
                let pos = revo_lib::obs::vec2 {
                    __bindgen_anon_1: revo_lib::obs::vec2__bindgen_ty_1 {
                        __bindgen_anon_1: revo_lib::obs::vec2__bindgen_ty_1__bindgen_ty_1 {
                            x: 640.0,
                            y: 360.0,
                        },
                    },
                };
                revo_lib::obs::obs_sceneitem_set_pos(text_item, &pos);
                revo_lib::obs::obs_sceneitem_set_alignment(
                    text_item,
                    revo_lib::obs::OBS_ALIGN_CENTER,
                );
                revo_lib::obs::obs_sceneitem_set_visible(text_item, true);
            }

            if !accent.is_null() {
                revo_lib::obs::obs_source_release(accent);
            }
            if !text.is_null() {
                revo_lib::obs::obs_source_release(text);
            }
        }

        let scene_source = revo_lib::obs::obs_scene_get_source(scene);
        if !runtime.transition_source.is_null() {
            revo_lib::obs::obs_transition_set(runtime.transition_source, scene_source);
        } else {
            revo_lib::obs::obs_set_output_source(0, scene_source);
            revo_lib::obs::obs_source_inc_showing(scene_source);
        }

        let mut state = crate::SceneState::new("revo_scene".to_string(), scene, scene_source);
        state.item_accent = accent_item;
        state.item_text = text_item;
        runtime.scenes.insert(state.name.clone(), state);
        if !runtime.scene_order.iter().any(|n| n == "revo_scene") {
            runtime.scene_order.push("revo_scene".to_string());
        }
        runtime.current_scene = Some("revo_scene".to_string());
    }

    let _ = root;
    Ok(())
}

pub fn cleanup_scene(runtime: &mut crate::ObsRuntime) {
    super::preview::destroy_preview_renderer(runtime);
    unsafe {
        if !runtime.preview_view.is_null() {
            revo_lib::obs::obs_view_destroy(runtime.preview_view);
        }
        revo_lib::obs::obs_set_output_source(0, std::ptr::null_mut());
        for state in runtime.scenes.values() {
            if !state.scene_source.is_null() {
                revo_lib::obs::obs_source_dec_showing(state.scene_source);
            }
            if !state.scene.is_null() {
                revo_lib::obs::obs_scene_enum_items(
                    state.scene,
                    Some(crate::scenes::scene_items::remove_scene_item_cb),
                    std::ptr::null_mut(),
                );
                revo_lib::obs::obs_scene_release(state.scene);
            }
        }
    }
    runtime.scenes.clear();
    runtime.current_scene = None;
    runtime.locked_scenes.clear();
    runtime.scene_order.clear();
    runtime.preview_view = std::ptr::null_mut();
    runtime.preview_texrender = std::ptr::null_mut();
    runtime.last_record_path = None;
}

/// libobs starts the muxer from the directory of the running executable, not
/// from where the OBS runtime is. Packages put it there; everywhere else it is
/// linked when that is possible, and recording falls back to FFmpeg's own
/// encoders when it is not.
fn place_mux_helper(mux: &std::path::Path) {
    // Adding files would break the signature of a macOS bundle.
    if cfg!(target_os = "macos") {
        return;
    }
    let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(mux.file_name()?)))
    else {
        return;
    };
    // A dangling link, e.g. to an OBS that was removed, does not count.
    if beside.exists() || !mux.is_file() {
        return;
    }
    let _ = std::fs::remove_file(&beside);
    let mux = std::fs::canonicalize(mux).unwrap_or_else(|_| mux.to_path_buf());
    #[cfg(unix)]
    let placed = std::os::unix::fs::symlink(&mux, &beside);
    #[cfg(not(unix))]
    let placed = std::fs::copy(&mux, &beside).map(|_| ());
    if let Err(error) = placed {
        eprintln!("[record] cannot place {}: {error}", beside.display());
    }
}

/// Lets libobs find its own libraries. Since OBS 33 it loads them without
/// looking at `PATH`: beside the program, in the system, and in the directories
/// named here.
#[cfg(windows)]
fn add_library_directory(dir: &std::path::Path) {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn AddDllDirectory(directory: *const u16) -> *mut std::ffi::c_void;
    }
    static ADDED: std::sync::Once = std::sync::Once::new();
    ADDED.call_once(|| {
        let result = std::path::absolute(dir).and_then(|dir| {
            let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: a string ending in zero that outlives the call.
            match unsafe { AddDllDirectory(wide.as_ptr()) }.is_null() {
                true => Err(std::io::Error::last_os_error()),
                false => Ok(()),
            }
        });
        if let Err(error) = result {
            eprintln!("[init] {} not added for libraries: {error}", dir.display());
        }
    });
}

pub fn reset_video_audio(
    config: &crate::settings::output_config::VideoConfig,
    audio: &crate::settings::output_config::AudioConfig,
) -> Result<(), String> {
    unsafe {
        let mut ovi = super::helpers::video_info(config);

        // Try each staged graphics module; on macOS the VM/hardware split
        // makes Metal device creation flaky, so fall back to OpenGL.
        let candidates = super::helpers::graphics_module_candidates();
        let mut video_ok = false;
        let mut missing = false;
        for module in &candidates {
            ovi.graphics_module = module.as_ptr();
            let mut code = revo_lib::obs::obs_reset_video(&mut ovi as *mut _);
            // The first adapter of a virtual machine may have no Direct3D 11,
            // while the software adapter of Windows after it does.
            while cfg!(windows)
                && ovi.adapter < 3
                && (code == revo_lib::obs::OBS_VIDEO_FAIL
                    || code == revo_lib::obs::OBS_VIDEO_NOT_SUPPORTED)
            {
                eprintln!("[init] graphics adapter {} failed: {code}", ovi.adapter);
                ovi.adapter += 1;
                code = revo_lib::obs::obs_reset_video(&mut ovi as *mut _);
            }
            missing |= code == revo_lib::obs::OBS_VIDEO_MODULE_NOT_FOUND;
            eprintln!(
                "[init] obs_reset_video with {} -> {code}",
                module.to_string_lossy()
            );
            if code == revo_lib::obs::OBS_VIDEO_SUCCESS as i32 {
                std::env::set_var("REVO_GRAPHICS_MODULE", module.to_string_lossy().as_ref());
                video_ok = true;
                break;
            }
        }
        if !video_ok {
            return Err(match (missing, cfg!(windows)) {
                (true, true) => {
                    "libobs-d3d11.dll or a library it needs was not found; install RevoStream \
                     again, or the Visual C++ Redistributable (x64) of Microsoft"
                }
                (true, false) => "the graphics library of OBS was not found",
                (false, true) => {
                    "the graphics could not be set up; check the graphics driver (Direct3D 11)"
                }
                (false, false) => {
                    "the graphics could not be set up; check the graphics driver (OpenGL 3.3)"
                }
            }
            .into());
        }

        let mut oai: revo_lib::obs::obs_audio_info2 = std::mem::zeroed();
        oai.samples_per_sec = audio.sample_rate;
        oai.speakers = audio.speakers;
        if audio.low_latency {
            // As OBS' own low latency mode.
            oai.max_buffering_ms = 20;
            oai.fixed_buffering = true;
        }
        match revo_lib::obs::obs_reset_audio2(&oai) {
            true => Ok(()),
            false => Err("the audio could not be set up".into()),
        }
    }
}

fn ensure_libobs_effects(
    data_dir: &std::path::PathBuf,
    core_dir: &std::path::PathBuf,
) -> Result<(), String> {
    let dst = data_dir.join("share/obs/libobs");
    if dst.join("default.effect").exists() {
        return Ok(());
    }
    // OBS already searches core_data_dir; never copy into installed resources.
    if core_dir.join("share/obs/libobs/default.effect").is_file() {
        return Ok(());
    }
    Err("Missing libobs shader effects: stage share/obs/libobs/default.effect in data or core resources".to_string())
}

#[cfg(test)]
mod effects_tests {
    use super::ensure_libobs_effects;

    #[test]
    fn effects_lookup_never_creates_or_copies_resource_directories() {
        let temp = std::env::temp_dir().join(format!("revo-effects-{}", uuid::Uuid::new_v4()));
        let data = temp.join("data");
        let core = temp.join("core");
        assert!(ensure_libobs_effects(&data, &core).is_err());
        assert!(!temp.exists());
        let core_effects = core.join("share/obs/libobs");
        std::fs::create_dir_all(&core_effects).unwrap();
        std::fs::write(core_effects.join("default.effect"), "core").unwrap();
        ensure_libobs_effects(&data, &core).unwrap();
        assert!(!data.exists());
        let data_effects = data.join("share/obs/libobs");
        std::fs::create_dir_all(&data_effects).unwrap();
        std::fs::write(data_effects.join("default.effect"), "data").unwrap();
        std::fs::remove_dir_all(&core).unwrap();
        ensure_libobs_effects(&data, &core).unwrap();
        assert_eq!(
            std::fs::read_to_string(data_effects.join("default.effect")).unwrap(),
            "data"
        );
        assert!(!core.exists());
        std::fs::remove_dir_all(temp).unwrap();
    }
}

fn create_color_source(
    name: &str,
    abgr: u32,
    width: i64,
    height: i64,
) -> *mut revo_lib::obs::obs_source {
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if !settings.is_null() {
            let key = std::ffi::CString::new("color").unwrap();
            revo_lib::obs::obs_data_set_int(settings, key.as_ptr(), abgr as i64);

            let width_key = std::ffi::CString::new("width").unwrap();
            revo_lib::obs::obs_data_set_int(settings, width_key.as_ptr(), width);
            let height_key = std::ffi::CString::new("height").unwrap();
            revo_lib::obs::obs_data_set_int(settings, height_key.as_ptr(), height);
        }
        let id = std::ffi::CString::new("color_source").unwrap();
        let name = std::ffi::CString::new(name).unwrap();
        let source = revo_lib::obs::obs_source_create(
            id.as_ptr(),
            name.as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        source
    }
}

fn create_text_source(text: &str, size: i64) -> *mut revo_lib::obs::obs_source {
    unsafe {
        let settings = revo_lib::obs::obs_data_create();
        if !settings.is_null() {
            let text_key = std::ffi::CString::new("text").unwrap();
            let text_val = std::ffi::CString::new(text).unwrap();
            revo_lib::obs::obs_data_set_string(settings, text_key.as_ptr(), text_val.as_ptr());

            let color_key = std::ffi::CString::new("color1").unwrap();
            revo_lib::obs::obs_data_set_int(settings, color_key.as_ptr(), 0xFFFFFFFFu32 as i64);

            let font_key = std::ffi::CString::new("font").unwrap();
            let font_settings = revo_lib::obs::obs_data_create();
            if !font_settings.is_null() {
                let face_key = std::ffi::CString::new("face").unwrap();
                let face_val = std::ffi::CString::new("DejaVu Sans").unwrap();
                revo_lib::obs::obs_data_set_string(
                    font_settings,
                    face_key.as_ptr(),
                    face_val.as_ptr(),
                );

                let size_key = std::ffi::CString::new("size").unwrap();
                revo_lib::obs::obs_data_set_int(font_settings, size_key.as_ptr(), size);
                revo_lib::obs::obs_data_set_obj(settings, font_key.as_ptr(), font_settings);
                revo_lib::obs::obs_data_release(font_settings);
            }
        }
        let id = std::ffi::CString::new("text_ft2_source").unwrap();
        let name = std::ffi::CString::new("revo_text").unwrap();
        let source = revo_lib::obs::obs_source_create(
            id.as_ptr(),
            name.as_ptr(),
            settings,
            std::ptr::null_mut(),
        );
        if !settings.is_null() {
            revo_lib::obs::obs_data_release(settings);
        }
        source
    }
}
