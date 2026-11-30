//! Stateful framing, the opening handshake, and the non-blocking writer shared
//! by both ends of the engine connection.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::ipc::{
    decode_preview_header, encode_frame, encode_preview_header, is_preview_frame, PreviewFrame,
    MAX_FRAME_BYTES, PREVIEW_FRAME_HEADER_BYTES,
};
use crate::transport::EngineStream;

/// Bumped on every incompatible protocol change. The two binaries ship
/// together, so a mismatch means a broken installation.
pub const PROTOCOL_VERSION: u32 = 10;
/// Largest request the engine accepts from a client.
pub const MAX_REQUEST_BYTES: u32 = 8 * 1024 * 1024;
/// Largest frame accepted before the peer has authenticated.
const MAX_HANDSHAKE_BYTES: u32 = 4096;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// A peer that accepts no bytes for this long is considered gone.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Buffers grow with the received data, not with the announced length.
const READ_CHUNK: usize = 256 * 1024;

#[derive(Debug)]
pub enum WireFrame {
    Control(Vec<u8>),
    Preview(PreviewFrame),
}

impl WireFrame {
    pub fn decode<T: DeserializeOwned>(&self) -> io::Result<T> {
        match self {
            Self::Control(payload) => {
                serde_json::from_slice(payload).map_err(|error| invalid(error.to_string()))
            }
            Self::Preview(_) => Err(invalid("unexpected preview frame")),
        }
    }
}

pub fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}

/// Incremental frame parser. A read timeout only means "no complete frame
/// yet": everything received so far is kept for the next call.
pub struct FrameReader {
    max_control: u32,
    accept_preview: bool,
    buffer: Vec<u8>,
    /// Pixels of the preview frame being received.
    pixels: Vec<u8>,
}

impl FrameReader {
    /// Client side: control frames and preview frames.
    pub fn for_client() -> Self {
        Self::new(MAX_FRAME_BYTES, true)
    }

    /// Engine side: bounded requests only.
    pub fn for_engine() -> Self {
        Self::new(MAX_REQUEST_BYTES, false)
    }

    fn new(max_control: u32, accept_preview: bool) -> Self {
        Self {
            max_control,
            accept_preview,
            buffer: Vec::new(),
            pixels: Vec::new(),
        }
    }

    /// Reads until `total` bytes are buffered; `false` on EOF.
    fn fill<S: Read + ?Sized>(&mut self, stream: &mut S, total: usize) -> io::Result<bool> {
        while self.buffer.len() < total {
            let start = self.buffer.len();
            let end = total.min(start + READ_CHUNK);
            self.buffer.resize(end, 0);
            let read = stream.read(&mut self.buffer[start..end]);
            self.buffer
                .truncate(start + read.as_ref().copied().unwrap_or(0));
            match read {
                Ok(0) => return Ok(false),
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }

    /// Next complete frame; `Ok(None)` on EOF between frames. Lengths are
    /// checked before any payload is buffered.
    pub fn read<S: Read + ?Sized>(&mut self, stream: &mut S) -> io::Result<Option<WireFrame>> {
        let truncated = || io::Error::new(ErrorKind::UnexpectedEof, "truncated frame");
        if !self.fill(stream, 4)? {
            return if self.buffer.is_empty() {
                Ok(None)
            } else {
                Err(truncated())
            };
        }
        if is_preview_frame(&self.buffer) {
            if !self.accept_preview {
                return Err(invalid("preview frames are not accepted here"));
            }
            if !self.fill(stream, PREVIEW_FRAME_HEADER_BYTES)? {
                return Err(truncated());
            }
            let header = decode_preview_header(&self.buffer)?;
            // The pixels get their own buffer, read in place: no zeroing, no
            // moving megabytes to strip the header.
            let mut pixels = std::mem::take(&mut self.pixels);
            if pixels.capacity() < header.pixel_len {
                pixels.reserve_exact(header.pixel_len - pixels.len());
            }
            let missing = (header.pixel_len - pixels.len()) as u64;
            let read = Read::take(&mut *stream, missing).read_to_end(&mut pixels);
            if pixels.len() < header.pixel_len {
                self.pixels = pixels;
                read?;
                return Err(truncated());
            }
            self.buffer.clear();
            return Ok(Some(WireFrame::Preview(PreviewFrame {
                request_id: header.request_id,
                width: header.width,
                height: header.height,
                pixels,
            })));
        }
        let length = u32::from_le_bytes([
            self.buffer[0],
            self.buffer[1],
            self.buffer[2],
            self.buffer[3],
        ]);
        if length > self.max_control {
            return Err(invalid(format!(
                "control frame of {length} bytes exceeds {}",
                self.max_control
            )));
        }
        if !self.fill(stream, 4 + length as usize)? {
            return Err(truncated());
        }
        let mut payload = std::mem::take(&mut self.buffer);
        payload.drain(..4);
        Ok(Some(WireFrame::Control(payload)))
    }
}

#[derive(Serialize, Deserialize)]
struct Hello {
    version: u32,
    token: Option<String>,
}

#[derive(Serialize, Deserialize)]
enum Welcome {
    Accepted { version: u32 },
    Rejected { reason: String },
}

/// Reads one small frame within an overall deadline, so a trickling peer
/// cannot hold the connection open.
fn read_handshake<T: DeserializeOwned, S: EngineStream + ?Sized>(stream: &mut S) -> io::Result<T> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut reader = FrameReader::new(MAX_HANDSHAKE_BYTES, false);
    // Reads are chunked by the reader; only the deadline below is load-bearing.
    let result = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break Err(io::Error::new(ErrorKind::TimedOut, "handshake timed out"));
        }
        stream.set_read_timeout(Some(left))?;
        let mut limited = Deadline { stream, deadline };
        match reader.read(&mut limited) {
            Ok(Some(frame)) => break frame.decode(),
            Ok(None) => break Err(io::Error::new(ErrorKind::UnexpectedEof, "peer closed")),
            Err(error) if is_timeout(&error) => continue,
            Err(error) => break Err(error),
        }
    };
    stream.set_read_timeout(None)?;
    result
}

struct Deadline<'a, S: ?Sized> {
    stream: &'a mut S,
    deadline: Instant,
}

impl<S: Read + ?Sized> Read for Deadline<'_, S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream.read(buffer)
    }
}

fn send_now<T: Serialize, S: EngineStream + ?Sized>(stream: &mut S, message: &T) -> io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    stream.write_all(&encode_frame(message)?)?;
    stream.flush()
}

/// Opens the connection from the UI side.
pub fn client_handshake<S: EngineStream + ?Sized>(
    stream: &mut S,
    token: Option<&str>,
) -> io::Result<()> {
    send_now(
        stream,
        &Hello {
            version: PROTOCOL_VERSION,
            token: token.map(str::to_owned),
        },
    )?;
    match read_handshake::<Welcome, _>(stream)? {
        Welcome::Accepted {
            version: PROTOCOL_VERSION,
        } => Ok(()),
        Welcome::Accepted { version } => Err(invalid(format!(
            "engine speaks protocol {version}, expected {PROTOCOL_VERSION}"
        ))),
        Welcome::Rejected { reason } => Err(io::Error::new(ErrorKind::PermissionDenied, reason)),
    }
}

/// Authenticates a client before anything else is sent to it. `expected` is
/// `None` only for a socket inherited from the parent, which nobody else can
/// reach.
pub fn server_handshake<S: EngineStream + ?Sized>(
    stream: &mut S,
    expected: Option<&str>,
) -> io::Result<()> {
    let hello: Hello = read_handshake(stream)?;
    let authorized = expected.map_or(true, |expected| {
        hello
            .token
            .as_deref()
            .is_some_and(|token| same_secret(token, expected))
    });
    // The version is only discussed with peers that proved who they are.
    let reason = if !authorized {
        Some("invalid engine token".to_string())
    } else if hello.version != PROTOCOL_VERSION {
        Some(format!(
            "client speaks protocol {}, expected {PROTOCOL_VERSION}",
            hello.version
        ))
    } else {
        None
    };
    match reason {
        Some(reason) => {
            let _ = send_now(
                stream,
                &Welcome::Rejected {
                    reason: reason.clone(),
                },
            );
            Err(io::Error::new(ErrorKind::PermissionDenied, reason))
        }
        None => send_now(
            stream,
            &Welcome::Accepted {
                version: PROTOCOL_VERSION,
            },
        ),
    }
}

/// Comparison whose duration does not depend on where the inputs differ.
fn same_secret(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |difference, (a, b)| {
                std::hint::black_box(difference | (a ^ b))
            })
            == 0
}

/// Pixels queued for sending without copying them.
pub trait PreviewPixels: Send + Sync {
    fn dimensions(&self) -> (u32, u32);
    fn pixels(&self) -> &[u8];
}

enum Outgoing {
    Control(Vec<u8>),
    Preview(u64, Arc<dyn PreviewPixels>),
}

#[derive(Default)]
struct WriterState {
    replies: VecDeque<Outgoing>,
    /// Newest pushed frame; replaced, never queued.
    pushed: Option<Arc<dyn PreviewPixels>>,
    closing: bool,
    failed: bool,
}

struct WriterShared {
    state: Mutex<WriterState>,
    wake: Condvar,
}

impl WriterShared {
    fn lock(&self) -> MutexGuard<'_, WriterState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Owns the sending half on its own thread, so a slow peer never blocks the
/// thread producing messages. Replies are ordered and always precede pushed
/// preview frames.
pub struct FrameWriter {
    shared: Arc<WriterShared>,
    thread: Option<JoinHandle<()>>,
}

impl FrameWriter {
    pub fn spawn(mut stream: Box<dyn EngineStream + Send>) -> io::Result<Self> {
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let shared = Arc::new(WriterShared {
            state: Mutex::new(WriterState::default()),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("revo-ipc-writer".into())
            .spawn(move || {
                if write_loop(&mut stream, &worker).is_err() {
                    let mut state = worker.lock();
                    state.failed = true;
                    state.replies.clear();
                    state.pushed = None;
                    drop(state);
                    // Wakes the reader too: a half-written frame is fatal.
                    let _ = stream.shutdown();
                }
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn queue(&self, item: Outgoing) -> io::Result<()> {
        let mut state = self.shared.lock();
        if state.failed || state.closing {
            return Err(ErrorKind::BrokenPipe.into());
        }
        state.replies.push_back(item);
        drop(state);
        self.shared.wake.notify_one();
        Ok(())
    }

    pub fn send<T: Serialize>(&self, message: &T) -> io::Result<()> {
        self.queue(Outgoing::Control(encode_frame(message)?))
    }

    pub fn reply_preview(&self, request_id: u64, frame: Arc<dyn PreviewPixels>) -> io::Result<()> {
        encode_preview_header(request_id, frame.dimensions(), frame.pixels().len())?;
        self.queue(Outgoing::Preview(request_id, frame))
    }

    /// Replaces the pending pushed frame.
    pub fn push_preview(&self, frame: Arc<dyn PreviewPixels>) -> io::Result<()> {
        encode_preview_header(0, frame.dimensions(), frame.pixels().len())?;
        let mut state = self.shared.lock();
        if state.failed || state.closing {
            return Err(ErrorKind::BrokenPipe.into());
        }
        state.pushed = Some(frame);
        drop(state);
        self.shared.wake.notify_one();
        Ok(())
    }

    /// Whether replies are piling up; optional messages should wait.
    pub fn congested(&self) -> bool {
        self.shared.lock().replies.len() > 8
    }

    /// Whether the peer has not taken the last pushed frame yet; capturing
    /// another one would be wasted GPU work.
    pub fn preview_pending(&self) -> bool {
        self.shared.lock().pushed.is_some()
    }
}

impl Drop for FrameWriter {
    /// Flushes queued replies; bounded by the write timeout.
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.closing = true;
            state.pushed = None;
        }
        self.shared.wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn write_loop(stream: &mut Box<dyn EngineStream + Send>, shared: &WriterShared) -> io::Result<()> {
    loop {
        let next = {
            let mut state = shared.lock();
            loop {
                if let Some(item) = state.replies.pop_front() {
                    break item;
                }
                if let Some(frame) = state.pushed.take() {
                    break Outgoing::Preview(0, frame);
                }
                if state.closing {
                    return Ok(());
                }
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        match next {
            Outgoing::Control(bytes) => stream.write_all(&bytes)?,
            Outgoing::Preview(request_id, frame) => {
                let header =
                    encode_preview_header(request_id, frame.dimensions(), frame.pixels().len())?;
                stream.write_all(&header)?;
                stream.write_all(frame.pixels())?;
            }
        }
        stream.flush()?;
    }
}

#[cfg(test)]
mod tests;
