//! Transport for the Chrome DevTools Protocol of one headless browser.
//!
//! Unix uses `--remote-debugging-pipe`: the protocol runs over an inherited
//! socket, so no other process can reach it, and the browser exits with us.
//! Elsewhere it falls back to a loopback WebSocket. Neither opens the endpoint
//! to web pages (`--remote-allow-origins`).

use serde_json::Value;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Far above a 4096x4096 PNG screenshot; anything larger is a broken stream.
const MAX_MESSAGE_BYTES: usize = 128 * 1024 * 1024;

/// A browser and its helper processes; dropping it ends all of them.
pub struct BrowserProcess(Mutex<Child>);

impl BrowserProcess {
    fn new(child: Child) -> Self {
        Self(Mutex::new(child))
    }

    /// Kills the browser without waiting for it. Calls in progress fail at once
    /// because their connection closes.
    pub fn kill(&self) {
        let mut child = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // Still ours until it has been waited for, so the group id is not reused.
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        // SAFETY: the child leads its own process group (see `isolate`).
        #[cfg(unix)]
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        let child = self.0.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: as above; helpers may outlive a browser that exited by itself,
        // and the group cannot be reused before the wait below.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Puts the browser in its own process group so its helpers can be killed too.
fn isolate(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(not(unix))]
    let _ = command;
}

fn remaining(deadline: Instant) -> Result<Duration, String> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| "cdp response timeout".to_string())
}

#[cfg(unix)]
pub use pipe::{launch, Connection};
#[cfg(not(unix))]
pub use websocket::{launch, Connection};

#[cfg(unix)]
mod pipe {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    /// Null-terminated JSON messages over one socket.
    pub struct Connection {
        stream: UnixStream,
        buffer: Vec<u8>,
        /// Bytes of `buffer` already known to hold no terminator.
        scanned: usize,
        page_session: Option<String>,
    }

    pub fn launch(mut command: Command) -> Result<(BrowserProcess, Connection), String> {
        let (ours, theirs) =
            UnixStream::pair().map_err(|e| format!("create interact pipe: {e}"))?;
        ours.set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|e| format!("configure interact pipe: {e}"))?;
        let theirs = OwnedFd::from(theirs);
        let fd = theirs.as_raw_fd();
        command
            .arg("--remote-debugging-pipe")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        isolate(&mut command);
        // SAFETY: only async-signal-safe calls between fork and exec. The
        // socket is first moved out of the way so that duplicating it onto 3
        // and 4, where Chromium expects its pipes, cannot clobber it and always
        // clears close-on-exec.
        unsafe {
            command.pre_exec(move || {
                let moved = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10);
                if moved == -1 || libc::dup2(moved, 3) == -1 || libc::dup2(moved, 4) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let process = BrowserProcess::new(
            command
                .spawn()
                .map_err(|e| format!("launch interact browser: {e}"))?,
        );
        drop(theirs);
        let mut connection = Connection {
            stream: ours,
            buffer: Vec::new(),
            scanned: 0,
            page_session: None,
        };
        connection.attach()?;
        Ok((process, connection))
    }

    impl Connection {
        /// Waits for the page to exist and binds later messages to it.
        fn attach(&mut self) -> Result<(), String> {
            let deadline = Instant::now() + START_TIMEOUT;
            let target = loop {
                let targets = self.call("Target.getTargets", serde_json::json!({}), deadline)?;
                let page = targets["targetInfos"].as_array().and_then(|targets| {
                    targets
                        .iter()
                        .find(|target| target["type"] == "page")
                        .and_then(|target| target["targetId"].as_str())
                });
                if let Some(id) = page {
                    break id.to_owned();
                }
                remaining(deadline)?;
                std::thread::sleep(Duration::from_millis(50));
            };
            let attached = self.call(
                "Target.attachToTarget",
                serde_json::json!({ "targetId": target, "flatten": true }),
                deadline,
            )?;
            let session = attached["sessionId"]
                .as_str()
                .ok_or("interact page refused the session")?;
            self.page_session = Some(session.to_owned());
            Ok(())
        }

        fn call(
            &mut self,
            method: &str,
            params: Value,
            deadline: Instant,
        ) -> Result<Value, String> {
            // Id 0 is never used by session requests, which start at 1.
            self.send(&serde_json::json!({ "id": 0, "method": method, "params": params }))?;
            loop {
                let message = self.receive(deadline)?;
                if message["id"] == 0 {
                    return match message.get("error") {
                        Some(error) => Err(format!("cdp error: {error}")),
                        None => Ok(message["result"].clone()),
                    };
                }
            }
        }

        pub fn send(&mut self, message: &Value) -> Result<(), String> {
            let mut message = message.clone();
            let browser_level = message["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("Browser.") || m.starts_with("Target."));
            if let (false, Some(session)) = (browser_level, &self.page_session) {
                message["sessionId"] = Value::String(session.clone());
            }
            let mut bytes = serde_json::to_vec(&message).map_err(|e| format!("cdp encode: {e}"))?;
            bytes.push(0);
            self.stream
                .write_all(&bytes)
                .map_err(|e| format!("cdp send: {e}"))
        }

        pub fn receive(&mut self, deadline: Instant) -> Result<Value, String> {
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                if let Some(end) = self.buffer[self.scanned..].iter().position(|b| *b == 0) {
                    let end = self.scanned + end;
                    let message = serde_json::from_slice(&self.buffer[..end])
                        .map_err(|e| format!("cdp decode: {e}"));
                    self.buffer.drain(..=end);
                    self.scanned = 0;
                    return message;
                }
                self.scanned = self.buffer.len();
                if self.scanned > MAX_MESSAGE_BYTES {
                    return Err("cdp message too large".to_string());
                }
                self.stream
                    .set_read_timeout(Some(remaining(deadline)?))
                    .map_err(|e| format!("cdp timeout: {e}"))?;
                match self.stream.read(&mut chunk) {
                    Ok(0) => return Err("interact browser exited".to_string()),
                    Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) if revo_core::wire::is_timeout(&e) => {
                        return Err("cdp response timeout".to_string())
                    }
                    Err(e) => return Err(format!("cdp read: {e}")),
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn pair() -> (Connection, UnixStream) {
            let (stream, peer) = UnixStream::pair().unwrap();
            let connection = Connection {
                stream,
                buffer: Vec::new(),
                scanned: 0,
                page_session: Some("page".into()),
            };
            (connection, peer)
        }

        #[test]
        fn messages_survive_fragmentation_timeouts_and_multibyte_text() {
            let (mut connection, mut peer) = pair();
            let soon = || Instant::now() + Duration::from_millis(20);
            peer.write_all("{\"a\":\"zażółć".as_bytes()).unwrap();
            assert!(connection.receive(soon()).unwrap_err().contains("timeout"));
            peer.write_all(b"\"}\0{\"b\":1}\0{").unwrap();
            assert_eq!(connection.receive(soon()).unwrap()["a"], "zażółć");
            assert_eq!(connection.receive(soon()).unwrap()["b"], 1);
            drop(peer);
            assert!(connection.receive(soon()).unwrap_err().contains("exited"));
        }

        #[test]
        fn only_page_messages_carry_the_page_session() {
            let (mut connection, mut peer) = pair();
            for (method, expected) in [("Page.navigate", true), ("Browser.close", false)] {
                connection
                    .send(&serde_json::json!({ "id": 1, "method": method }))
                    .unwrap();
                let mut bytes = [0u8; 256];
                let read = peer.read(&mut bytes).unwrap();
                let sent: Value = serde_json::from_slice(&bytes[..read - 1]).unwrap();
                assert_eq!(sent.get("sessionId").is_some(), expected);
            }
        }

        #[test]
        fn a_browser_that_never_answers_is_not_left_behind() {
            let marker = format!("revo-cdp-{}", uuid::Uuid::new_v4());
            let mut command = Command::new("sh");
            // Exits at once, as a browser failing to start would.
            command.args(["-c", "exit 1", &marker]);
            assert!(launch(command).is_err());
        }
    }
}

/// Compiled for tests too, so changes are checked on every platform.
#[cfg(any(not(unix), test))]
#[cfg_attr(unix, allow(dead_code))]
mod websocket {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::process::Stdio;
    use tungstenite::stream::MaybeTlsStream;
    use tungstenite::Message;

    pub struct Connection(tungstenite::WebSocket<MaybeTlsStream<TcpStream>>);

    pub fn launch(mut command: Command) -> Result<(BrowserProcess, Connection), String> {
        command
            .arg("--remote-debugging-port=0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        isolate(&mut command);
        let mut process = BrowserProcess::new(
            command
                .spawn()
                .map_err(|e| format!("launch interact browser: {e}"))?,
        );
        let stderr = process
            .0
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .stderr
            .take()
            .ok_or("interact browser stderr")?;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Keeps draining after the port is known: the browser must not
            // block on a full pipe.
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if let Some(port) = parse_devtools_port(&line) {
                    let _ = sender.send(port);
                }
            }
        });
        let port = receiver
            .recv_timeout(START_TIMEOUT)
            .map_err(|_| "interact browser did not expose a DevTools port".to_string())?;
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if let Some(connection) = connect_page(port) {
                return Ok((process, connection));
            }
            remaining(deadline)?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    impl Connection {
        fn tcp(&self) -> Result<&TcpStream, String> {
            match self.0.get_ref() {
                MaybeTlsStream::Plain(tcp) => Ok(tcp),
                _ => Err("interact socket unsupported".to_string()),
            }
        }

        pub fn send(&mut self, message: &Value) -> Result<(), String> {
            self.0
                .send(Message::Text(message.to_string().into()))
                .map_err(|e| format!("cdp send: {e}"))
        }

        pub fn receive(&mut self, deadline: Instant) -> Result<Value, String> {
            loop {
                self.tcp()?
                    .set_read_timeout(Some(remaining(deadline)?))
                    .map_err(|e| format!("cdp timeout: {e}"))?;
                match self.0.read() {
                    Ok(Message::Text(text)) => {
                        return serde_json::from_str(&text).map_err(|e| format!("cdp decode: {e}"))
                    }
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if revo_core::wire::is_timeout(&e) => {
                        return Err("cdp response timeout".to_string())
                    }
                    Err(e) => return Err(format!("cdp read: {e}")),
                }
            }
        }
    }

    fn parse_devtools_port(line: &str) -> Option<u16> {
        let (_, rest) = line.split_once("DevTools listening on ws://127.0.0.1:")?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }

    fn connect_page(port: u16) -> Option<Connection> {
        let list = http_get_json(port, "/json/list")?;
        let page = list
            .as_array()?
            .iter()
            .rev()
            .find(|target| target["type"] == "page")?;
        let (socket, _) = tungstenite::connect(page["webSocketDebuggerUrl"].as_str()?).ok()?;
        let connection = Connection(socket);
        connection
            .tcp()
            .ok()?
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .ok()?;
        Some(connection)
    }

    fn http_get_json(port: u16, path: &str) -> Option<Value> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
        stream.set_read_timeout(Some(WRITE_TIMEOUT)).ok()?;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .ok()?;
        let mut raw = Vec::new();
        stream.take(4 * 1024 * 1024).read_to_end(&mut raw).ok()?;
        http_body_json(&raw)
    }

    /// Works on bytes: chunk sizes count bytes and may split characters.
    fn http_body_json(raw: &[u8]) -> Option<Value> {
        let split = raw.windows(4).position(|window| window == b"\r\n\r\n")?;
        let (head, mut body) = (&raw[..split], &raw[split + 4..]);
        let head = String::from_utf8_lossy(head).to_ascii_lowercase();
        if !head.contains("transfer-encoding: chunked") {
            return serde_json::from_slice(body).ok();
        }
        let mut decoded = Vec::new();
        loop {
            let line = body.windows(2).position(|window| window == b"\r\n")?;
            let size = std::str::from_utf8(&body[..line]).ok()?;
            let size = usize::from_str_radix(size.trim(), 16).ok()?;
            if size == 0 {
                return serde_json::from_slice(&decoded).ok();
            }
            let start = line + 2;
            decoded.extend_from_slice(body.get(start..start.checked_add(size)?)?);
            body = body.get(start + size + 2..)?;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn devtools_ports_are_parsed() {
            let line = "DevTools listening on ws://127.0.0.1:41234/devtools/browser/x";
            assert_eq!(parse_devtools_port(line), Some(41234));
            assert_eq!(parse_devtools_port("something else"), None);
        }

        #[test]
        fn chunked_bodies_may_split_characters_and_never_panic() {
            let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
            let body = "[\"ż\"]".as_bytes();
            let mut raw = head.to_vec();
            for part in [&body[..3], &body[3..]] {
                raw.extend(format!("{:x}\r\n", part.len()).as_bytes());
                raw.extend(part);
                raw.extend(b"\r\n");
            }
            raw.extend(b"0\r\n\r\n");
            assert_eq!(http_body_json(&raw).unwrap()[0], "ż");
            for cut in 0..raw.len() {
                let _ = http_body_json(&raw[..cut]);
            }
            let mut huge = head.to_vec();
            huge.extend(b"ffffffffffffffff\r\nx");
            assert!(http_body_json(&huge).is_none());
        }
    }
}
