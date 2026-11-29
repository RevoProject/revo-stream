//! Files opened from outside: handed to the RevoStream that is running already,
//! or kept until this one is ready.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

/// What a request may hold.
const MAX_REQUEST_BYTES: u64 = 64 * 1024;

/// Files named on the command line.
pub fn files(arguments: impl Iterator<Item = std::ffi::OsString>) -> Vec<PathBuf> {
    arguments
        .map(PathBuf::from)
        .filter(|path| is_ours(path))
        .map(|path| std::path::absolute(&path).unwrap_or(path))
        .collect()
}

/// Whether RevoStream opens files like this.
pub fn is_ours(path: &std::path::Path) -> bool {
    let extension = path
        .extension()
        .map(|extension| extension.to_ascii_lowercase());
    extension.is_some_and(|extension| extension == "revotemplate" || extension == "revotheme")
}

/// Path of a `file:` address or a plain path.
pub fn from_url(url: &str) -> PathBuf {
    let Some(path) = url.strip_prefix("file://") else {
        return url.into();
    };
    let mut bytes = Vec::new();
    let mut rest = path.as_bytes();
    while let Some((first, tail)) = rest.split_first() {
        let hex = (*first == b'%')
            .then(|| tail.get(..2).and_then(|hex| std::str::from_utf8(hex).ok()))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex {
            Some(byte) => {
                bytes.push(byte);
                rest = &tail[2..];
            }
            None => {
                bytes.push(*first);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned().into()
}

/// Where requests to open files arrive.
pub struct Inbox {
    pub sender: Sender<Vec<PathBuf>>,
    receiver: Receiver<Vec<PathBuf>>,
    #[cfg(unix)]
    socket: Option<PathBuf>,
}

impl Inbox {
    /// Listens for other instances where that is possible.
    pub fn listen() -> Self {
        let (sender, receiver) = channel();
        Self {
            #[cfg(unix)]
            socket: unix::listen(sender.clone()),
            sender,
            receiver,
        }
    }

    pub fn requests(&self) -> Vec<Vec<PathBuf>> {
        self.receiver.try_iter().collect()
    }
}

#[cfg(unix)]
impl Drop for Inbox {
    fn drop(&mut self) {
        if let Some(socket) = &self.socket {
            let _ = std::fs::remove_file(socket);
        }
    }
}

/// Hands the files to a running instance. `false` when there is none.
pub fn hand_over(files: &[PathBuf]) -> bool {
    #[cfg(unix)]
    if let Some(socket) = unix::socket() {
        return unix::send(&socket, files).is_some();
    }
    let _ = files;
    false
}

#[cfg(unix)]
mod unix {
    use super::MAX_REQUEST_BYTES;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::Sender;
    use std::time::Duration;

    /// Only the user can reach the runtime directory.
    pub fn socket() -> Option<PathBuf> {
        let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        dir.is_dir().then(|| dir.join("revostream-open.sock"))
    }

    pub fn send(socket: &Path, files: &[PathBuf]) -> Option<()> {
        let mut stream = UnixStream::connect(socket).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        let files: Vec<_> = files.iter().map(|path| path.to_string_lossy()).collect();
        stream
            .write_all(serde_json::to_string(&files).ok()?.as_bytes())
            .ok()?;
        stream.shutdown(std::net::Shutdown::Write).ok()?;
        let mut answer = [0; 2];
        stream.read_exact(&mut answer).ok()?;
        (&answer == b"ok").then_some(())
    }

    pub fn listen(sender: Sender<Vec<PathBuf>>) -> Option<PathBuf> {
        let socket = socket()?;
        serve(&socket, sender).then_some(socket)
    }

    pub fn serve(socket: &Path, sender: Sender<Vec<PathBuf>>) -> bool {
        // Left behind by one that did not end properly.
        if UnixStream::connect(socket).is_ok() {
            return false;
        }
        let _ = std::fs::remove_file(socket);
        let Ok(listener) = UnixListener::bind(socket) else {
            return false;
        };
        let spawned = std::thread::Builder::new()
            .name("open-files".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if receive(stream, &sender).is_err() {
                        return;
                    }
                }
            });
        spawned.is_ok()
    }

    /// An error means that nobody is interested any more.
    fn receive(mut stream: UnixStream, sender: &Sender<Vec<PathBuf>>) -> Result<(), ()> {
        let mut request = String::new();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let read = (&stream)
            .take(MAX_REQUEST_BYTES)
            .read_to_string(&mut request);
        let files = serde_json::from_str::<Vec<PathBuf>>(&request);
        if let (Ok(1..), Ok(files)) = (read, files) {
            sender.send(files).map_err(|_| ())?;
            let _ = stream.write_all(b"ok");
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn files_reach_the_instance_that_runs() {
            let name = format!("revo-open-{}.sock", std::process::id());
            let socket = std::env::temp_dir().join(name);
            let (sender, receiver) = std::sync::mpsc::channel();
            let files = vec![PathBuf::from("/a ż.revotheme")];
            assert!(send(&socket, &files).is_none());
            assert!(serve(&socket, sender.clone()));
            assert!(!serve(&socket, sender), "there is one already");
            assert!(send(&socket, &files).is_some());
            assert_eq!(receiver.recv().unwrap(), files);
            let mut junk = UnixStream::connect(&socket).unwrap();
            junk.write_all(b"junk").unwrap();
            drop(junk);
            assert!(send(&socket, &[]).is_some(), "still answers");
            std::fs::remove_file(socket).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_own_files_are_opened() {
        let arguments = ["--obs", "/a/b.REVOTHEME", "x.txt", "c.revotemplate"];
        let files = files(arguments.iter().map(Into::into));
        assert_eq!(files.len(), 2);
        assert!(files[1].is_absolute());
    }

    #[test]
    fn addresses_become_paths() {
        let path = |url| from_url(url).to_string_lossy().into_owned();
        assert_eq!(path("file:///a%20b/%C5%BC.revotheme"), "/a b/ż.revotheme");
        assert_eq!(path("/a%20b"), "/a%20b");
        assert_eq!(path("file:///100%"), "/100%");
    }
}
