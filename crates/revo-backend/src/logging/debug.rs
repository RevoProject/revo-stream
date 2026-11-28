static DEBUG_LOG_ENTRIES: std::sync::OnceLock<std::sync::Mutex<Vec<crate::LibObsActionEvent>>> =
    std::sync::OnceLock::new();
static DEBUG_LOG_FILE_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static DEBUG_START_TS_SECS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

fn debug_log_entries() -> &'static std::sync::Mutex<Vec<crate::LibObsActionEvent>> {
    DEBUG_LOG_ENTRIES.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn sensitive_placeholder(key: &str) -> Option<&'static str> {
    let normalized = key.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    if normalized == "stream_url" || normalized == "streamurl" {
        return Some("{stream_url}");
    }
    if normalized == "stream_key" || normalized == "streamkey" || normalized == "key" {
        return Some("{stream_key}");
    }
    if normalized.contains("password")
        || normalized.contains("token")
        || normalized.contains("secret")
        || normalized.contains("authorization")
        || normalized.contains("auth")
    {
        return Some("{redacted}");
    }
    None
}

fn sanitize_log_detail(value: serde_json::Value) -> serde_json::Value {
    fn sanitize_value(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut next = serde_json::Map::new();
                for (key, val) in map {
                    if let Some(mask) = sensitive_placeholder(&key) {
                        next.insert(key, serde_json::Value::String(mask.to_string()));
                    } else {
                        next.insert(key, sanitize_value(val));
                    }
                }
                serde_json::Value::Object(next)
            }
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.into_iter().map(sanitize_value).collect())
            }
            other => other,
        }
    }

    sanitize_value(value)
}

pub fn init_debug_log_file() -> Result<std::path::PathBuf, String> {
    let start_ts = *DEBUG_START_TS_SECS.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    });

    let year = crate::utils::time::current_year_local();
    let dir = crate::utils::fs::runtime_logs_root_dir()?.join(year.to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create logs dir: {e}"))?;

    let path = dir.join(format!("logs_{start_ts}.log"));
    if !path.exists() {
        std::fs::write(&path, b"").map_err(|e| format!("failed to create log file: {e}"))?;
    }
    Ok(path)
}

pub fn write_debug_log_to_file(event: &crate::LibObsActionEvent) {
    let path = if let Some(existing) = DEBUG_LOG_FILE_PATH.get() {
        existing.clone()
    } else {
        match init_debug_log_file() {
            Ok(p) => {
                let _ = DEBUG_LOG_FILE_PATH.set(p.clone());
                p
            }
            Err(_) => return,
        }
    };

    let detail = event
        .detail
        .as_ref()
        .map(|v| v.to_string())
        .unwrap_or_else(|| "null".to_string());
    let line = format!("{} | {} | {}\n", event.timestamp_ms, event.action, detail);
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

pub fn push_debug_log_entry(action: String, detail: Option<serde_json::Value>) {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let sanitized_detail = detail.map(sanitize_log_detail);

    let event = crate::LibObsActionEvent {
        timestamp_ms,
        action,
        detail: sanitized_detail,
    };

    write_debug_log_to_file(&event);

    if let Ok(mut entries) = debug_log_entries().lock() {
        entries.push(event.clone());
        if entries.len() > 1000 {
            let keep_from = entries.len().saturating_sub(1000);
            entries.drain(0..keep_from);
        }
    }
}

pub fn debug_console_log(action: String, detail: Option<serde_json::Value>) -> Result<(), String> {
    let action = action.trim().to_string();
    if action.is_empty() {
        return Err("action is required".to_string());
    }
    push_debug_log_entry(action, detail);
    Ok(())
}

pub fn debug_console_history() -> Result<Vec<crate::LibObsActionEvent>, String> {
    let entries = debug_log_entries()
        .lock()
        .map_err(|_| "state poisoned".to_string())?;
    Ok(entries.clone())
}

pub fn debug_console_clear() -> Result<(), String> {
    let mut entries = debug_log_entries()
        .lock()
        .map_err(|_| "state poisoned".to_string())?;
    entries.clear();
    Ok(())
}

/// Snapshot of the retained debug log entries for the native debug-console
/// window: cloned under the registry lock, capped to the last 1000 entries
/// exactly like the Svelte console's `history.slice(-1000)`.
pub fn get_debug_log_entries() -> Vec<crate::LibObsActionEvent> {
    debug_log_entries()
        .lock()
        .map(|entries| {
            let keep_from = entries.len().saturating_sub(1000);
            entries[keep_from..].to_vec()
        })
        .unwrap_or_default()
}

/// Clears the retained debug log entries (the in-memory registry twin of the
/// Svelte console's `debug_console_clear` invoke).
pub fn clear_debug_log_entries() {
    if let Ok(mut entries) = debug_log_entries().lock() {
        entries.clear();
    }
}

/// Serializes tests that clear the process-global registry.
#[cfg(test)]
pub(crate) static REGISTRY_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_clear_registry_snapshot_is_capped_and_clears() {
        // One combined test: the registry is process-global, and other tests
        // (plugin-profile bookkeeping, libobs threads) may push concurrently,
        // so assertions filter to this test's action prefix and tolerate a
        // shaved-off head instead of assuming exclusive access.
        let _registry = REGISTRY_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        clear_debug_log_entries();
        for index in 0..1200u64 {
            push_debug_log_entry(
                format!("registry-cap-test-{index}"),
                Some(serde_json::json!({ "index": index })),
            );
        }
        let indices: Vec<u64> = get_debug_log_entries()
            .into_iter()
            .filter_map(|entry| {
                entry
                    .action
                    .strip_prefix("registry-cap-test-")
                    .and_then(|suffix| suffix.parse::<u64>().ok())
            })
            .collect();
        // The 1000-entry cap keeps the newest entries. Concurrent pushers may
        // shrink our slice inside the window, but our own indices must stay
        // contiguous and end at the newest push.
        assert!(
            indices.len() > 500,
            "cap window lost too many own entries: {}",
            indices.len()
        );
        assert_eq!(indices.last(), Some(&1199));
        for (previous, next) in indices.iter().zip(indices.iter().skip(1)) {
            assert_eq!(next, &(previous + 1), "own indices must stay contiguous");
        }

        clear_debug_log_entries();
        // Foreign pushes may land between the clear and this read; what must
        // hold is that none of OUR entries survived the clear.
        let residue = get_debug_log_entries();
        assert!(residue
            .iter()
            .all(|entry| !entry.action.starts_with("registry-cap-test-")));
    }
}
