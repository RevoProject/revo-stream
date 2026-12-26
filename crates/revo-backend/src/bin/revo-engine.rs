//! Native RevoStream engine process.
//!
//! Owns the real libobs runtime (through `revo_backend::obs_service`) in a
//! dedicated OS process and serves exactly one UI client. Keeping libobs
//! OpenGL out of the UI process is what lets the GPUI Vulkan renderer present
//! without the driver-level conflict observed on legacy NVIDIA stacks.
//!
//! Usage:
//!   revo-engine --inherited
//!       Unix, used by the UI: the connected socket is stdin. Nothing is
//!       published, so no other process can reach the engine.
//!   revo-engine --spawned
//!       Windows, used by the UI: reads a one-line token from stdin and prints
//!       the bound loopback endpoint as the first line of stdout.
//!   REVO_ENGINE_TOKEN=<token> revo-engine [--socket <endpoint>] [--endpoint-file <path>]
//!       Started by hand or by a smoke test; clients must present the token.
//!
//! Lifecycle: the process exits when the connected client disconnects or
//! sends `UiToEngine::Shutdown`.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use revo_core::transport::{write_endpoint_file, EngineEndpoint, EngineListener, EngineStream};
use revo_core::wire::server_handshake;

/// A spawned engine whose UI never connects must not linger.
const SPAWNED_ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_TOKEN_LENGTH: usize = 32;

#[derive(Default)]
struct Arguments {
    inherited: bool,
    spawned: bool,
    socket: Option<String>,
    endpoint_file: Option<PathBuf>,
}

type Client = Box<dyn EngineStream + Send>;

fn parse_arguments(mut arguments: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut parsed = Arguments::default();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--inherited" => parsed.inherited = true,
            "--spawned" => parsed.spawned = true,
            "--socket" => parsed.socket = Some(arguments.next().ok_or("--socket needs a value")?),
            "--endpoint-file" => {
                let path = arguments.next().ok_or("--endpoint-file needs a value")?;
                parsed.endpoint_file = Some(PathBuf::from(path));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let external = parsed.socket.is_some() || parsed.endpoint_file.is_some();
    if (parsed.inherited as u8) + (parsed.spawned as u8) + (external as u8) > 1 {
        return Err("--inherited, --spawned, and --socket/--endpoint-file are exclusive".into());
    }
    Ok(parsed)
}

fn check_token(token: String) -> Result<String, String> {
    let token = token.trim().to_owned();
    if token.len() < MIN_TOKEN_LENGTH {
        return Err(format!(
            "the engine token must have at least {MIN_TOKEN_LENGTH} characters"
        ));
    }
    Ok(token)
}

/// Takes the connected socket the parent installed as stdin.
#[cfg(unix)]
fn inherited_client() -> Result<Client, String> {
    use std::os::fd::AsFd;
    let socket = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|error| format!("inherited socket unavailable: {error}"))?;
    // The duplicate is close-on-exec. Replace fd 0 as well, or helper processes
    // (obs-ffmpeg-mux, browsers) would keep the connection open after we exit.
    let null = std::fs::File::open("/dev/null").map_err(|error| error.to_string())?;
    // SAFETY: both descriptors are open; dup2 atomically replaces stdin.
    if unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&null), 0) } == -1 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut stream: Client = Box::new(std::os::unix::net::UnixStream::from(socket));
    server_handshake(&mut stream, None).map_err(|error| format!("handshake failed: {error}"))?;
    Ok(stream)
}

#[cfg(not(unix))]
fn inherited_client() -> Result<Client, String> {
    Err("--inherited is only available on Unix".into())
}

fn listening_client(arguments: &Arguments) -> Result<Client, String> {
    let token = if arguments.spawned {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|error| format!("token unavailable: {error}"))?;
        check_token(line)?
    } else {
        let token = std::env::var("REVO_ENGINE_TOKEN")
            .map_err(|_| "REVO_ENGINE_TOKEN is required for an externally started engine")?;
        // Helper processes have no business knowing it.
        std::env::remove_var("REVO_ENGINE_TOKEN");
        check_token(token)?
    };
    let endpoint = match &arguments.socket {
        Some(value) => EngineEndpoint::parse(value)
            .map_err(|error| format!("invalid --socket value {value:?}: {error}"))?,
        None if arguments.spawned => {
            EngineEndpoint::Socket(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        }
        None => EngineEndpoint::auto(),
    };
    let listener = EngineListener::bind(&endpoint)
        .map_err(|error| format!("failed to bind {}: {error}", endpoint.to_string()))?;
    let bound = listener.endpoint();
    eprintln!("[engine] listening on {}", bound.to_string());
    if arguments.spawned {
        let mut stdout = std::io::stdout();
        writeln!(stdout, "{}", bound.to_string())
            .and_then(|()| stdout.flush())
            .map_err(|error| format!("failed to report the endpoint: {error}"))?;
    }
    if let Some(file) = &arguments.endpoint_file {
        write_endpoint_file(file, &bound)
            .map_err(|error| format!("failed to publish {file:?}: {error}"))?;
    }
    let deadline = arguments
        .spawned
        .then(|| Instant::now() + SPAWNED_ACCEPT_TIMEOUT);
    let client = loop {
        match listener.accept(deadline) {
            // A stranger must not be able to use up the single client slot.
            Ok(mut stream) => match server_handshake(&mut stream, Some(&token)) {
                Ok(()) => break Ok(stream),
                Err(error) => eprintln!("[engine] client refused: {error}"),
            },
            Err(error) => break Err(format!("accept failed: {error}")),
        }
    };
    listener.release_endpoint_file(); // one client per engine lifetime
    if let Some(file) = &arguments.endpoint_file {
        let _ = std::fs::remove_file(file);
    }
    client
}

fn main() {
    let arguments = parse_arguments(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!(
            "usage: revo-engine --inherited | --spawned | [--socket <endpoint>] \
             [--endpoint-file <path>] ({error})"
        );
        std::process::exit(2);
    });
    let client = if arguments.inherited {
        inherited_client()
    } else {
        listening_client(&arguments)
    };
    let stream = client.unwrap_or_else(|error| {
        eprintln!("[engine] {error}");
        std::process::exit(1);
    });
    eprintln!("[engine] client connected");
    // Only now: while waiting for a client the default action must still kill us.
    revo_backend::engine::install_stop_signals();

    // A packaged release build refuses to write settings or logs until the
    // GUI adapter has supplied paths; the engine has no adapter, so it derives
    // them from the platform standards (REVO_DATA_DIR overrides).
    if let Err(error) = revo_backend::utils::fs::init_standalone_app_paths() {
        eprintln!("[engine] app paths unavailable: {error}");
    }

    revo_backend::logging::crash::install();
    revo_backend::settings::migration::run_planned();

    let mut backend = revo_backend::obs_service::ObsBackendRuntime::new(
        None,
        Box::new(revo_backend::obs_service::NativeObsPlatform),
    );
    revo_backend::engine::serve_connection(stream, &mut backend);
    revo_backend::logging::debug::flush();
    eprintln!("[engine] client disconnected; exiting");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Arguments, String> {
        parse_arguments(arguments.iter().map(|argument| argument.to_string()))
    }

    #[test]
    fn connection_modes_are_exclusive() {
        assert!(parse(&["--inherited"]).unwrap().inherited);
        assert!(parse(&["--socket", "a", "--endpoint-file", "b"]).is_ok());
        assert!(parse(&["--inherited", "--spawned"]).is_err());
        assert!(parse(&["--spawned", "--socket", "a"]).is_err());
        assert!(parse(&["--socket"]).is_err());
    }

    #[test]
    fn short_tokens_are_refused() {
        assert!(check_token("short\n".into()).is_err());
        assert_eq!(
            check_token(format!("{}\n", "a".repeat(64))).unwrap().len(),
            64
        );
    }
}
