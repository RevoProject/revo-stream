//! Persistent headless Chromium session driven over the Chrome DevTools
//! Protocol (CDP). One shared instance powers both the OBS source frames and
//! the interactive window, so interactions made in the Interact window are
//! reflected in the rendered source output — like OBS Studio's Interact.

use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::cdp;

const SESSION_IDLE_SHUTDOWN: Duration = Duration::from_secs(300);

#[derive(Default, serde::Serialize)]
struct InteractStats {
    screencast_frames: u64,
    screencast_bytes_total: u64,
    frame_calls: u64,
    frame_fast_hits: u64,
    frame_forced_captures: u64,
    frame_us_max: u64,
    rpc_calls: u64,
    rpc_us_max: u64,
    rpc_timeouts: u64,
    ensure_calls: u64,
    ensure_us_max: u64,
    ensure_launches: u64,
    reaped_sessions: u64,
    dispatch_mouse_calls: u64,
    dispatch_key_calls: u64,
}

fn interact_stats<T>(f: impl FnOnce(&mut InteractStats) -> T) -> T {
    static STATS: OnceLock<Mutex<InteractStats>> = OnceLock::new();
    let mut guard = STATS
        .get_or_init(|| Mutex::new(InteractStats::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut guard)
}

pub fn debug_stats() -> serde_json::Value {
    let counters = interact_stats(|stats| serde_json::to_value(stats).unwrap_or_default());
    let sessions_json = match sessions().try_lock() {
        Ok(map) => {
            let now = Instant::now();
            serde_json::json!(map
                .iter()
                .map(|(source_id, session)| {
                    let frame_age_ms =
                        session
                            .latest_frame
                            .lock()
                            .ok()
                            .and_then(|slot| {
                                slot.as_ref().map(|(at, png)| serde_json::json!({
						"age_ms": at.elapsed().as_millis() as u64, "bytes": png.len()
					}))
                            })
                            .unwrap_or(serde_json::Value::Null);
                    let idle_ms = session
                        .last_used
                        .lock()
                        .ok()
                        .map(|last| now.duration_since(*last).as_millis() as u64)
                        .unwrap_or(0);
                    serde_json::json!({ "source_id": source_id, "url": session.page_url.lock().map(|url| url.clone()).unwrap_or_default(),
					"viewport": session.viewport, "idle_ms": idle_ms, "latest_frame": frame_age_ms })
                })
                .collect::<Vec<_>>())
        }
        Err(_) => serde_json::json!({ "sessions_lock": "busy" }),
    };
    serde_json::json!({
        "counters": counters,
        "sessions": sessions_json,
        "mutex_probe": crate::logging::mutex_probe::snapshot(),
        "session_idle_shutdown_s": SESSION_IDLE_SHUTDOWN.as_secs(),
    })
}

struct InteractSession {
    _process: cdp::BrowserProcess,
    connection: Mutex<cdp::Connection>,
    next_id: Mutex<u64>,
    latest_frame: Mutex<Option<(Instant, Vec<u8>)>>,
    /// Configured URL the page was last sent to.
    page_url: Mutex<String>,
    user_agent: String,
    css: String,
    js: String,
    viewport: (u32, u32),
    last_used: Mutex<Instant>,
}

impl InteractSession {
    fn rpc(&self, request: &serde_json::Value) -> Result<Value, String> {
        let started = Instant::now();
        let result = self.rpc_inner(request);
        let elapsed_us = started.elapsed().as_micros() as u64;
        let timed_out = matches!(&result, Err(message) if message.contains("timeout"));
        interact_stats(|stats| {
            stats.rpc_calls += 1;
            stats.rpc_us_max = stats.rpc_us_max.max(elapsed_us);
            if timed_out {
                stats.rpc_timeouts += 1;
            }
        });
        result
    }

    fn rpc_inner(&self, request: &serde_json::Value) -> Result<Value, String> {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| "interact socket poisoned".to_string())?;
        connection.send(request)?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let value = connection.receive(deadline)?;
            if value.get("method").and_then(|v| v.as_str()) == Some("Page.screencastFrame") {
                let session_id = value
                    .pointer("/params/sessionId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if let Some(data_b64) = value.pointer("/params/data").and_then(|v| v.as_str()) {
                    if let Ok(png) = base64_decode(data_b64) {
                        interact_stats(|stats| {
                            stats.screencast_frames += 1;
                            stats.screencast_bytes_total += png.len() as u64;
                        });
                        if let Ok(mut slot) = self.latest_frame.lock() {
                            *slot = Some((Instant::now(), png));
                        }
                    }
                }
                let _ = connection.send(&serde_json::json!({
                    "id": self.next_rpc_id(),
                    "method": "Page.screencastFrameAck",
                    "params": { "sessionId": session_id }
                }));
                continue;
            }
            if value.get("id") == request.get("id") {
                if let Some(error) = value.get("error") {
                    return Err(format!("cdp error: {error}"));
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }
            // Events from the page are drained until the matching response arrives.
        }
    }

    fn send_only(&self, request: &serde_json::Value) -> Result<(), String> {
        self.rpc(request).map(|_| ())
    }

    fn inject_code(&self) -> Result<(), String> {
        let mut script = String::from("(function(){function apply(){");
        if !self.css.trim().is_empty() {
            let css = serde_json::to_string(&self.css).map_err(|e| format!("css encode: {e}"))?;
            script.push_str(&format!(
				"var s=document.querySelector('style[data-revo-custom]');if(!s){{s=document.createElement('style');s.setAttribute('data-revo-custom','1');(document.head||document.documentElement).appendChild(s);}}s.textContent={css};"
			));
        }
        if !self.js.trim().is_empty() {
            let js = serde_json::to_string(&self.js).map_err(|e| format!("js encode: {e}"))?;
            script.push_str(&format!(
                "try{{new Function({js})()}}catch(e){{console.error('[RevoStream custom JS]',e)}}"
            ));
        }
        script.push_str(
			"}window.__revoReapply=apply;if(document.readyState==='loading'){document.addEventListener('DOMContentLoaded',apply);window.addEventListener('load',apply);}else{apply();}})();",
		);
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Runtime.evaluate",
            "params": { "expression": script }
        }))?;
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Page.addScriptToEvaluateOnNewDocument",
            "params": { "source": script }
        }))?;
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Page.startScreencast",
            "params": { "format": "png", "everyNthFrame": 1 }
        }))?;
        Ok(())
    }

    fn next_rpc_id(&self) -> u64 {
        let mut guard = self.next_id.lock().unwrap_or_else(|e| e.into_inner());
        *guard += 1;
        *guard
    }

    fn navigate(&self, url: &str) -> Result<(), String> {
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Page.navigate",
            "params": { "url": url }
        }))?;
        std::thread::sleep(Duration::from_millis(900));
        Ok(())
    }

    fn set_viewport(&self, width: u32, height: u32) -> Result<(), String> {
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Emulation.setDeviceMetricsOverride",
            "params": {
                "width": width.clamp(64, 4096),
                "height": height.clamp(64, 4096),
                "deviceScaleFactor": 1,
                "mobile": false
            }
        }))?;
        Ok(())
    }

    fn screenshot_png(&self) -> Result<Vec<u8>, String> {
        // Screencast drives the compositor: frames arrive on content damage.
        // A fresh captured frame (<= 400 ms old) is preferred; otherwise
        // trigger Page.captureScreenshot and wait briefly for the screencast
        // to deliver the updated frame.
        if let Ok(slot) = self.latest_frame.lock() {
            if let Some((captured_at, png)) = slot.as_ref() {
                if captured_at.elapsed() < Duration::from_millis(400) {
                    interact_stats(|stats| stats.frame_fast_hits += 1);
                    return Ok(png.clone());
                }
            }
        }

        interact_stats(|stats| stats.frame_forced_captures += 1);
        let request_time = Instant::now();
        let response = self.rpc(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Page.captureScreenshot",
            "params": { "format": "png", "fromSurface": true }
        }))?;
        let data = response
            .get("data")
            .and_then(|v| v.as_str())
            .ok_or("cdp screenshot missing data")?;
        let immediate = base64_decode(data)?;

        let deadline = request_time + Duration::from_millis(700);
        while Instant::now() < deadline {
            if let Ok(slot) = self.latest_frame.lock() {
                if let Some((captured_at, png)) = slot.as_ref() {
                    if *captured_at > request_time {
                        return Ok(png.clone());
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(immediate)
    }

    fn dispatch_mouse(&self, params: &serde_json::Value) -> Result<(), String> {
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Input.dispatchMouseEvent",
            "params": params
        }))
    }

    fn dispatch_key(&self, params: &serde_json::Value) -> Result<(), String> {
        self.send_only(&serde_json::json!({
            "id": self.next_rpc_id(),
            "method": "Input.dispatchKeyEvent",
            "params": params
        }))
    }
}

fn base64_decode(data: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("cdp screenshot decode: {e}"))
}

fn sessions() -> &'static Mutex<HashMap<String, Arc<InteractSession>>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, Arc<InteractSession>>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn chromium_binary() -> Option<String> {
    super::browser::chromium_binary_pub()
}

pub fn ensure_session(
    source_id: &str,
    url: &str,
    user_agent: &str,
    css: &str,
    js: &str,
    viewport: (u32, u32),
) -> Result<(), String> {
    let started = Instant::now();
    let result = ensure_session_inner(source_id, url, user_agent, css, js, viewport);
    let elapsed_us = started.elapsed().as_micros() as u64;
    interact_stats(|stats| {
        stats.ensure_calls += 1;
        stats.ensure_us_max = stats.ensure_us_max.max(elapsed_us);
    });
    result
}

fn ensure_session_inner(
    source_id: &str,
    url: &str,
    user_agent: &str,
    css: &str,
    js: &str,
    viewport: (u32, u32),
) -> Result<(), String> {
    if !super::browser::is_enabled() {
        return Err("Browser Interaction is disabled in Experimental Future settings".to_string());
    }
    let url = url.trim().to_string();
    let target = super::browser::validate_url(&url)?;
    reap_idle();
    let normalized_user_agent = user_agent.trim();

    {
        let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.ensure_lookup")
            .map_err(|_| "interact sessions poisoned".to_string())?;
        if let Some(existing) = map.get(source_id) {
            if existing
                .page_url
                .lock()
                .map_or(true, |current| *current != url)
                || existing.user_agent != normalized_user_agent
                || existing.css != css
                || existing.js != js
                || existing.viewport != viewport
            {
                drop(map);
                close_session(source_id);
            } else {
                return Ok(());
            }
        }
    }

    let binary =
        chromium_binary().ok_or("No Chromium/Brave/Chrome executable available for interaction")?;
    let profile_hash: u64 = source_id
        .bytes()
        .map(|b| b as u64)
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ byte as u64).wrapping_mul(0x100000001b3)
        });
    let profile_dir = interact_profile_dir(profile_hash)?;

    let mut cmd = Command::new(&binary);
    cmd.env_remove("LD_LIBRARY_PATH")
        .args([
            "--headless",
            "--disable-gpu",
            "--mute-audio",
            "--no-first-run",
            "--no-default-browser-check",
            "--hide-scrollbars",
            "--disable-frame-rate-limit",
            "--disable-gpu-vsync",
            "--window-size=1280,720",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()));
    if !user_agent.trim().is_empty() {
        cmd.arg(format!("--user-agent={}", user_agent.trim()));
    }
    cmd.arg(&target);
    let (process, connection) = cdp::launch(cmd)?;
    interact_stats(|stats| stats.ensure_launches += 1);

    std::thread::sleep(Duration::from_millis(400));

    let session = InteractSession {
        _process: process,
        connection: Mutex::new(connection),
        next_id: Mutex::new(0),
        latest_frame: Mutex::new(None),
        page_url: Mutex::new(url.clone()),
        user_agent: normalized_user_agent.to_string(),
        css: css.to_string(),
        js: js.to_string(),
        viewport: (viewport.0.clamp(64, 4096), viewport.1.clamp(64, 4096)),
        last_used: Mutex::new(Instant::now()),
    };

    session.set_viewport(session.viewport.0, session.viewport.1)?;
    session.inject_code()?;

    crate::logging::mutex_probe::probe_lock(sessions(), "interact.ensure_insert")
        .map_err(|_| "interact sessions poisoned".to_string())?
        .insert(source_id.to_string(), Arc::new(session));

    Ok(())
}

/// Profile of one interactive source: it holds cookies and logins, so it lives
/// in the user's data directory and is readable by its owner only.
fn interact_profile_dir(profile_hash: u64) -> Result<PathBuf, String> {
    let dir = crate::settings::core::runtime_data_dir()?
        .join("browser-profiles")
        .join(format!("{profile_hash:016x}"));
    create_private_dir(&dir).map_err(|e| format!("create interact profile: {e}"))?;
    Ok(dir)
}

pub(super) fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn touch(source_id: &str) {
    if let Ok(map) = crate::logging::mutex_probe::probe_lock(sessions(), "interact.touch") {
        if let Some(session) = map.get(source_id) {
            if let Ok(mut last) = session.last_used.lock() {
                *last = Instant::now();
            }
        }
    }
}

pub fn frame_png(source_id: &str) -> Result<Vec<u8>, String> {
    touch(source_id);
    let started = Instant::now();
    let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.frame_png")
        .map_err(|_| "interact sessions poisoned".to_string())?;
    let session = map
        .get(source_id)
        .ok_or_else(|| "no interact session".to_string())?;
    let result = session.screenshot_png();
    let elapsed_us = started.elapsed().as_micros() as u64;
    interact_stats(|stats| {
        stats.frame_calls += 1;
        stats.frame_us_max = stats.frame_us_max.max(elapsed_us);
    });
    result
}

pub fn has_session(source_id: &str) -> bool {
    crate::logging::mutex_probe::probe_lock(sessions(), "interact.has_session")
        .map(|map| map.contains_key(source_id))
        .unwrap_or(false)
}

pub fn session_url(source_id: &str) -> Option<String> {
    let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.session_url").ok()?;
    let session = map.get(source_id)?;
    session.page_url.lock().ok().map(|url| url.clone())
}

pub fn dispatch_mouse(
    source_id: &str,
    kind: &str,
    x: f64,
    y: f64,
    button: &str,
    buttons: i64,
    click_count: i64,
    delta_x: f64,
    delta_y: f64,
) -> Result<(), String> {
    touch(source_id);
    let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.dispatch_mouse")
        .map_err(|_| "interact sessions poisoned".to_string())?;
    interact_stats(|stats| stats.dispatch_mouse_calls += 1);
    let session = map
        .get(source_id)
        .ok_or_else(|| "no interact session".to_string())?;
    let mut params = serde_json::json!({
        "type": kind,
        "x": x,
        "y": y
    });
    if kind != "mouseWheel" {
        params["button"] = serde_json::Value::String(button.to_string());
        params["buttons"] = serde_json::Value::Number(buttons.into());
        if kind == "mousePressed" || kind == "mouseReleased" {
            params["clickCount"] = serde_json::Value::Number(click_count.into());
        }
    } else {
        params["deltaX"] = serde_json::Value::Number(
            serde_json::Number::from_f64(delta_x).unwrap_or_else(|| 0.into()),
        );
        params["deltaY"] = serde_json::Value::Number(
            serde_json::Number::from_f64(delta_y).unwrap_or_else(|| 0.into()),
        );
    }
    session.dispatch_mouse(&params)
}

pub fn dispatch_key(
    source_id: &str,
    kind: &str,
    key: &str,
    code: &str,
    key_code: i64,
    text: &str,
) -> Result<(), String> {
    touch(source_id);
    let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.dispatch_key")
        .map_err(|_| "interact sessions poisoned".to_string())?;
    interact_stats(|stats| stats.dispatch_key_calls += 1);
    let session = map
        .get(source_id)
        .ok_or_else(|| "no interact session".to_string())?;
    let mut params = serde_json::json!({
        "type": kind,
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": key_code,
        "nativeVirtualKeyCode": key_code
    });
    if !text.is_empty() && (kind == "keyDown" || kind == "char") {
        params["text"] = serde_json::Value::String(text.to_string());
    }
    session.dispatch_key(&params)
}

pub fn reapply_code(source_id: &str) -> Result<(), String> {
    touch(source_id);
    let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.reapply_code")
        .map_err(|_| "interact sessions poisoned".to_string())?;
    let session = map
        .get(source_id)
        .ok_or_else(|| "no interact session".to_string())?;
    session.send_only(&serde_json::json!({
        "id": session.next_rpc_id(),
        "method": "Runtime.evaluate",
        "params": { "expression": "window.__revoReapply && window.__revoReapply()" }
    }))
}

pub fn navigate_session(source_id: &str, url: &str) -> Result<(), String> {
    touch(source_id);
    let map = crate::logging::mutex_probe::probe_lock(sessions(), "interact.navigate_session")
        .map_err(|_| "interact sessions poisoned".to_string())?;
    let session = map
        .get(source_id)
        .ok_or_else(|| "no interact session".to_string())?;
    session.navigate(&super::browser::validate_url(url)?)?;
    // Compared verbatim with the configured URL: without this the caller would
    // reload the page on every frame.
    if let Ok(mut current) = session.page_url.lock() {
        *current = url.to_string();
    }
    Ok(())
}

pub fn close_session(source_id: &str) {
    if let Ok(mut map) =
        crate::logging::mutex_probe::probe_lock(sessions(), "interact.close_session")
    {
        if let Some(session) = map.remove(source_id) {
            drop(map);
            let _ = session
                .rpc(&serde_json::json!({
                    "id": 0,
                    "method": "Browser.close"
                }))
                .is_err();
        }
    }
}

pub fn close_all() {
    if let Ok(mut map) = crate::logging::mutex_probe::probe_lock(sessions(), "interact.close_all") {
        map.clear();
    }
}

/// Ends sessions nobody used for a while. Skipped while a session is busy: the
/// engine loop calls this and must not wait for a browser.
pub fn reap_idle() {
    let Ok(mut map) = sessions().try_lock() else {
        return;
    };
    let now = Instant::now();
    let idle: Vec<String> = map
        .iter()
        .filter(|(_, session)| {
            session.last_used.lock().map_or(true, |last| {
                now.duration_since(*last) >= SESSION_IDLE_SHUTDOWN
            })
        })
        .map(|(id, _)| id.clone())
        .collect();
    let reaped: Vec<_> = idle.iter().filter_map(|id| map.remove(id)).collect();
    drop(map);
    if !reaped.is_empty() {
        interact_stats(|stats| stats.reaped_sessions += reaped.len() as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    #[cfg(unix)]
    fn profiles_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("revo-private-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        create_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[ignore = "requires working Chromium installation; launches a real browser session"]
    fn interact_session_screenshot_reflects_click() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let done = Arc::new(AtomicBool::new(false));
        let server_done = done.clone();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            while !server_done.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                    let mut request = [0; 4096];
                    let _ = stream.read(&mut request);
                    let body = "<!doctype html><html><body style='margin:0'>						<button id='b' onclick=\"document.body.style.background='rgb(200,30,30)'\" 						style='position:absolute;left:80px;top:60px;width:120px;height:40px'>click</button>						</body></html>";
                    let response = format!(
						"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
						body.len(),
						body
					);
                    let _ = stream.write_all(response.as_bytes());
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });

        crate::sources::browser::set_enabled(true);
        ensure_session("test-interact", &url, "", "", "", (640, 360)).unwrap();
        let frame = frame_png("test-interact").unwrap();
        let image = image::load_from_memory(&frame).unwrap().to_rgba8();
        // Sample the page background away from the button.
        assert_ne!(image.get_pixel(300, 200).0, [200, 30, 30, 255]);

        dispatch_mouse(
            "test-interact",
            "mouseMoved",
            90.0,
            65.0,
            "left",
            0,
            0,
            0.0,
            0.0,
        )
        .unwrap();
        dispatch_mouse(
            "test-interact",
            "mousePressed",
            140.0,
            80.0,
            "left",
            1,
            1,
            0.0,
            0.0,
        )
        .unwrap();
        dispatch_mouse(
            "test-interact",
            "mouseReleased",
            140.0,
            80.0,
            "left",
            0,
            1,
            0.0,
            0.0,
        )
        .unwrap();

        let mut changed = false;
        for _ in 0..20 {
            let _ = dispatch_mouse(
                "test-interact",
                "mouseMoved",
                140.0,
                80.0,
                "left",
                0,
                0,
                0.0,
                0.0,
            );
            let after = frame_png("test-interact").unwrap();
            let image = image::load_from_memory(&after).unwrap().to_rgba8();
            if image.get_pixel(300, 200).0 == [200, 30, 30, 255] {
                changed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        assert!(changed, "click did not propagate into rendered page");
        // Navigation must settle: the stored URL has to match the configured one.
        let second = format!("{url}second");
        navigate_session("test-interact", &second).unwrap();
        assert_eq!(
            session_url("test-interact").as_deref(),
            Some(second.as_str())
        );
        assert!(navigate_session("test-interact", "file:///etc/passwd").is_err());
        assert_eq!(
            session_url("test-interact").as_deref(),
            Some(second.as_str())
        );
        done.store(true, Ordering::Release);
        server.join().unwrap();
        close_session("test-interact");
    }
}
