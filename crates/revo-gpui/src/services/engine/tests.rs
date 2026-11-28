use super::*;
use revo_core::wire::server_handshake;

/// Minimal in-test engine speaking the real wire protocol.
struct StubEngine {
    stream: Box<dyn EngineStream + Send>,
    reader: FrameReader,
}

impl StubEngine {
    fn request(&mut self) -> UiToEngine {
        self.reader
            .read(&mut self.stream)
            .expect("request frame")
            .expect("request before EOF")
            .decode()
            .expect("request decodes")
    }

    fn send(&mut self, message: &EngineToUi) {
        let frame = encode_frame(message).expect("stub frame");
        self.stream.write_all(&frame).expect("stub send");
    }

    fn preview(&mut self, frame: &PreviewFrame) {
        let encoded = revo_core::ipc::encode_preview_frame(frame).expect("stub preview");
        self.stream.write_all(&encoded).expect("stub preview send");
    }

    fn snapshot(&mut self, request_id: u64, running: bool) {
        self.send(&EngineToUi::SnapshotData {
            request_id,
            snapshot: BackendSnapshot {
                obs_running: running,
                ..BackendSnapshot::default()
            },
        });
    }
}

fn client_and_stub() -> (EngineClient, StubEngine) {
    let (near, mut far) = revo_core::transport::test_pair().expect("transport pair");
    let server = std::thread::spawn(move || {
        server_handshake(&mut far, None).expect("handshake");
        far
    });
    let connection = Connection::open(near, None, None).expect("client connects");
    let client = EngineClient::with_connector(true, || unreachable!("already connected"));
    lock(&client.supervisor).link = Link::Up(Arc::new(connection));
    let stub = StubEngine {
        stream: server.join().unwrap(),
        reader: FrameReader::for_engine(),
    };
    (client, stub)
}

fn wait_for_push(client: &EngineClient) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while lock(&client.connection().unwrap().inbound.preview_frame).is_none() {
        assert!(Instant::now() < deadline, "pushed frame never arrived");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn execute_reports_the_result_of_its_own_command() {
    let (mut client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        for result in [Ok(()), Err("obs_startup failed".to_string())] {
            match stub.request() {
                UiToEngine::Command { request_id, .. } => {
                    stub.send(&EngineToUi::CommandResult { request_id, result })
                }
                other => panic!("expected a command, got {other:?}"),
            }
        }
    });
    client.execute(BackendCommand::StartObs).expect("success");
    let error = client
        .execute(BackendCommand::StartObs)
        .expect_err("engine error propagates");
    assert!(error.to_string().contains("obs_startup failed"));
    engine.join().unwrap();
}

#[test]
fn a_late_reply_never_answers_the_next_request() {
    let (client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        let first = stub.request();
        let second = stub.request();
        let (
            UiToEngine::RequestSnapshot { request_id: late },
            UiToEngine::RequestSnapshot {
                request_id: current,
            },
        ) = (first, second)
        else {
            panic!("expected snapshot requests");
        };
        stub.snapshot(late, true);
        stub.snapshot(current, false);
    });
    let timed_out = client
        .connection()
        .unwrap()
        .request(Duration::from_millis(20), |request_id| {
            UiToEngine::RequestSnapshot { request_id }
        });
    assert!(matches!(timed_out, Err(BackendError::Timeout)));
    assert!(!client.snapshot().expect("second reply").obs_running);
    engine.join().unwrap();
}

#[test]
fn replies_return_without_a_settle_delay() {
    let (client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        for _ in 0..100 {
            let UiToEngine::RequestSnapshot { request_id } = stub.request() else {
                panic!("expected a snapshot request");
            };
            stub.snapshot(request_id, true);
        }
    });
    let started = Instant::now();
    for _ in 0..100 {
        client.snapshot().unwrap();
    }
    // The previous protocol spent at least 30 ms on each of them.
    assert!(started.elapsed() < Duration::from_millis(1500));
    engine.join().unwrap();
}

#[test]
fn scene_frames_come_from_the_push_slot_and_sizes_are_announced_once() {
    let (mut client, mut stub) = client_and_stub();
    for size in [(640, 368), (640, 368), (800, 464)] {
        stub.preview(&PreviewFrame::new(2, 2, vec![9; 16]));
        wait_for_push(&client);
        let frame = client.capture_scene_frame(size, 66).expect("pushed frame");
        assert_eq!((frame.width, frame.height), (2, 2));
    }
    assert_eq!(
        client
            .connection()
            .unwrap()
            .next_request_id
            .load(Ordering::Relaxed),
        1
    );
    let announced = |width, height| UiToEngine::SetPreviewSize {
        width,
        height,
        interval_ms: 66,
    };
    assert_eq!(stub.request(), announced(640, 368));
    assert_eq!(stub.request(), announced(800, 464));
}

#[test]
fn preview_capture_correlates_the_request_id() {
    let (mut client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        let UiToEngine::PreviewFrameOnce { request_id, .. } = stub.request() else {
            panic!("expected PreviewFrameOnce");
        };
        let stale = PreviewFrame::new(1, 1, vec![1; 4]);
        stub.preview(&stale.clone());
        stub.preview(&stale.with_request_id(request_id + 100));
        stub.preview(&PreviewFrame::new(2, 2, vec![5; 16]).with_request_id(request_id));
    });
    let frame = client
        .capture_preview_frame(Some("camera"), (640, 360))
        .expect("correlated frame");
    assert_eq!((frame.width, frame.height), (2, 2));
    engine.join().unwrap();
}

#[test]
fn preview_capture_reports_unavailable_replies() {
    let (mut client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        let UiToEngine::PreviewFrameOnce { request_id, .. } = stub.request() else {
            panic!("expected PreviewFrameOnce");
        };
        stub.send(&EngineToUi::PreviewUnavailable { request_id });
    });
    let error = client
        .capture_preview_frame(Some("camera"), (640, 360))
        .expect_err("missing frame errors");
    assert!(error.to_string().contains("no frame captured"));
    engine.join().unwrap();
}

#[test]
fn eof_fails_waiting_and_later_requests() {
    let (mut client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        let _ = stub.request();
    });
    let error = client.snapshot().expect_err("eof disconnects");
    assert_eq!(error, BackendError::Disconnected);
    let error = client
        .execute(BackendCommand::StopRecording)
        .expect_err("still disconnected");
    assert_eq!(error, BackendError::Disconnected);
    engine.join().unwrap();
}

#[test]
fn oversized_requests_fail_alone() {
    let (mut client, mut stub) = client_and_stub();
    let huge = "x".repeat(MAX_REQUEST_BYTES as usize + 1);
    assert!(matches!(
        client.execute(BackendCommand::AddScene(huge)),
        Err(BackendError::Runtime(_))
    ));
    let engine = std::thread::spawn(move || {
        let UiToEngine::RequestSnapshot { request_id } = stub.request() else {
            panic!("expected a snapshot request");
        };
        stub.snapshot(request_id, true);
    });
    assert!(client.snapshot().is_ok());
    engine.join().unwrap();
}

#[test]
fn large_transfers_in_both_directions_do_not_deadlock() {
    let (mut client, mut stub) = client_and_stub();
    let engine = std::thread::spawn(move || {
        // Far more than the socket buffers hold, before reading anything.
        for _ in 0..8 {
            stub.preview(&PreviewFrame::new(1024, 1024, vec![1; 1024 * 1024 * 4]));
        }
        let UiToEngine::Command { request_id, .. } = stub.request() else {
            panic!("expected a command");
        };
        stub.send(&EngineToUi::CommandResult {
            request_id,
            result: Ok(()),
        });
    });
    let name = "x".repeat(4 * 1024 * 1024);
    client
        .execute(BackendCommand::AddScene(name))
        .expect("no deadlock");
    engine.join().unwrap();
}

/// A client whose engines are stubs: each connection serves requests until
/// `crash` is signalled, and every `StartObs` is counted.
struct Fleet {
    client: EngineClient,
    crash: std::sync::mpsc::Sender<()>,
    starts: Arc<AtomicU64>,
    engines: Arc<AtomicU64>,
    commands: Arc<Mutex<Vec<BackendCommand>>>,
}

fn fleet(restartable: bool) -> Fleet {
    let (crash, crashed) = std::sync::mpsc::channel::<()>();
    let crashed = Arc::new(Mutex::new(crashed));
    let starts = Arc::new(AtomicU64::new(0));
    let engines = Arc::new(AtomicU64::new(0));
    let commands = Arc::new(Mutex::new(Vec::new()));
    let (seen, count, log) = (starts.clone(), engines.clone(), commands.clone());
    let client = EngineClient::with_connector(restartable, move || {
        let (near, mut far) = revo_core::transport::test_pair().unwrap();
        let killer = far.try_clone_stream().unwrap();
        let crashed = Arc::clone(&crashed);
        std::thread::spawn(move || {
            let _ = lock(&crashed).recv();
            let _ = killer.shutdown();
        });
        let (seen, log) = (Arc::clone(&seen), Arc::clone(&log));
        count.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            if server_handshake(&mut far, None).is_err() {
                return;
            }
            let mut reader = FrameReader::for_engine();
            while let Ok(Some(frame)) = reader.read(&mut far) {
                let reply = match frame.decode().unwrap() {
                    UiToEngine::Command {
                        request_id,
                        command,
                    } => {
                        if command == BackendCommand::StartObs {
                            seen.fetch_add(1, Ordering::SeqCst);
                        }
                        lock(&log).push(command);
                        EngineToUi::CommandResult {
                            request_id,
                            result: Ok(()),
                        }
                    }
                    UiToEngine::RequestSnapshot { request_id } => EngineToUi::SnapshotData {
                        request_id,
                        snapshot: BackendSnapshot::default(),
                    },
                    _ => continue,
                };
                if far.write_all(&encode_frame(&reply).unwrap()).is_err() {
                    return;
                }
            }
        });
        Connection::open(near, None, None)
    });
    Fleet {
        client,
        crash,
        starts,
        engines,
        commands,
    }
}

impl Fleet {
    fn crash_and_notice(&mut self) {
        self.crash.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.client.poll().is_ok() {
            assert!(Instant::now() < deadline, "crash never noticed");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn skip_delay(&self) {
        let mut supervisor = lock(&self.client.supervisor);
        assert!(matches!(supervisor.link, Link::Down { .. }));
        supervisor.link = Link::Down {
            retry_at: Instant::now(),
        };
    }
}

#[test]
fn a_crashed_engine_is_restarted_with_obs_but_never_goes_live_again() {
    let mut fleet = fleet(true);
    fleet.client.execute(BackendCommand::StartObs).unwrap();
    fleet
        .client
        .execute(BackendCommand::StartStreaming)
        .unwrap();
    fleet
        .client
        .execute(BackendCommand::StartRecording)
        .unwrap();
    fleet.crash_and_notice();
    // Commands queued before the restart must not reach the new engine.
    assert_eq!(
        fleet.client.execute(BackendCommand::StartStreaming),
        Err(BackendError::Disconnected)
    );
    assert!(fleet.client.poll().is_err(), "the delay must pass first");
    fleet.skip_delay();
    let events = fleet.client.poll().expect("restarted");
    assert!(events.snapshot.is_some());
    assert!(events.notice.unwrap().contains("not resumed"));
    let commands = lock(&fleet.commands).clone();
    let live = |wanted: &BackendCommand| commands.iter().filter(|c| *c == wanted).count();
    assert_eq!(live(&BackendCommand::StartObs), 2);
    assert_eq!(live(&BackendCommand::StartStreaming), 1);
    assert_eq!(live(&BackendCommand::StartRecording), 1);
    assert!(fleet.client.poll().unwrap().notice.is_none());
}

#[test]
fn a_stopped_obs_stays_stopped_after_a_restart() {
    let mut fleet = fleet(true);
    fleet.client.execute(BackendCommand::StartObs).unwrap();
    fleet.client.execute(BackendCommand::StopObs).unwrap();
    fleet.crash_and_notice();
    fleet.skip_delay();
    fleet.client.poll().unwrap();
    assert_eq!(fleet.starts.load(Ordering::SeqCst), 1);
}

#[test]
fn a_crash_loop_is_given_up_until_the_user_starts_again() {
    let mut fleet = fleet(true);
    fleet.client.execute(BackendCommand::StartObs).unwrap();
    for _ in 0..MAX_RESTARTS {
        fleet.crash_and_notice();
        fleet.skip_delay();
        fleet.client.poll().expect("restart");
    }
    fleet.crash_and_notice();
    let error = fleet.client.poll().map(|_| ()).unwrap_err();
    assert!(error.to_string().contains("keeps stopping"), "{error}");
    assert_eq!(
        fleet.engines.load(Ordering::SeqCst),
        1 + MAX_RESTARTS as u64
    );
    fleet.client.execute(BackendCommand::StartObs).unwrap();
    assert!(fleet.client.poll().is_ok());
}

#[test]
fn neither_an_external_engine_nor_a_shut_down_one_is_replaced() {
    let mut external = fleet(false);
    external.client.execute(BackendCommand::StartObs).unwrap();
    external.crash_and_notice();
    assert!(external.client.poll().is_err());
    assert_eq!(external.engines.load(Ordering::SeqCst), 1);

    let mut closed = fleet(true);
    closed.client.snapshot().unwrap();
    let _ = std::mem::replace(&mut lock(&closed.client.supervisor).link, Link::Closed);
    assert!(closed.client.poll().is_err());
    assert_eq!(closed.engines.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_first_start_is_an_error_not_a_panic() {
    let mut client =
        EngineClient::with_connector(true, || Err(BackendError::Runtime("no binary".into())));
    for _ in 0..2 {
        assert!(client
            .snapshot()
            .unwrap_err()
            .to_string()
            .contains("no binary"));
    }
    assert!(client.poll().is_err());
}

#[test]
fn state_pushed_by_the_engine_is_delivered_once() {
    let (mut client, mut stub) = client_and_stub();
    stub.send(&EngineToUi::StateChanged(BackendSnapshot {
        streaming: true,
        ..BackendSnapshot::default()
    }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let snapshot = loop {
        if let Some(snapshot) = client.poll().unwrap().snapshot {
            break snapshot;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    };
    assert!(snapshot.streaming);
    assert!(client.poll().unwrap().snapshot.is_none());
}

/// Drives the real binary over both transports:
/// `REVO_ENGINE_BIN=... cargo test --features obs-backend -- --ignored real_engine`
#[test]
#[ignore = "requires a built revo-engine and its libraries"]
fn real_engine_serves_both_transports_and_exits() {
    let binary = PathBuf::from(std::env::var("REVO_ENGINE_BIN").expect("REVO_ENGINE_BIN"));
    let spawners: Vec<fn(&std::path::Path) -> Result<Connection, BackendError>> = vec![
        #[cfg(unix)]
        spawn_inherited,
        spawn_loopback,
    ];
    for spawn in spawners {
        let path = binary.clone();
        let client = EngineClient::with_connector(true, move || spawn(&path));
        assert!(!client.snapshot().expect("snapshot").obs_running);
        let started = Instant::now();
        drop(client);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}

/// Needs a complete OBS root, see `REVO_ROOT`.
#[test]
#[ignore = "requires a built revo-engine, its libraries, and an OBS root"]
fn real_engine_starts_obs_again_after_a_stop() {
    let binary = PathBuf::from(std::env::var("REVO_ENGINE_BIN").expect("REVO_ENGINE_BIN"));
    let mut client = EngineClient::with_connector(true, move || spawn_engine(&binary));
    let mut sources = None;
    for _ in 0..4 {
        client.execute(BackendCommand::StartObs).expect("start");
        std::thread::sleep(Duration::from_millis(700));
        let snapshot = client.snapshot().expect("alive");
        assert!(snapshot.obs_running && !snapshot.sources.is_empty());
        // Names must not drift from one start to the next.
        let first = sources.get_or_insert(snapshot.sources.clone());
        assert_eq!(*first, snapshot.sources);
        client.execute(BackendCommand::StopObs).expect("stop");
    }
    assert!(client.poll().unwrap().notice.is_none());
}

/// Kills the real engine over and over, waiting out the real delays.
#[test]
#[ignore = "requires a built revo-engine and its libraries; takes about 20 s"]
fn real_engine_is_replaced_until_the_restart_limit() {
    let binary = PathBuf::from(std::env::var("REVO_ENGINE_BIN").expect("REVO_ENGINE_BIN"));
    let mut client = EngineClient::with_connector(true, move || spawn_engine(&binary));
    client.snapshot().expect("engine starts");
    for restarts in 0..=MAX_RESTARTS {
        let connection = client.connection().expect("running engine");
        lock(&connection.child).as_mut().unwrap().kill().unwrap();
        drop(connection);
        // Longer than any delay, so giving up is told from being slow.
        let killed = Instant::now();
        let mut replaced = None;
        while killed.elapsed() < RESTART_DELAY * 12 {
            match client.poll() {
                Ok(events) if events.notice.is_some() => {
                    #[cfg(unix)]
                    assert!(events.notice.unwrap().contains("signal 9"));
                    replaced = Some(killed.elapsed());
                    break;
                }
                Err(BackendError::Runtime(_)) => break,
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        eprintln!("restart {}: {replaced:?}", restarts + 1);
        assert_eq!(replaced.is_some(), restarts < MAX_RESTARTS);
    }
    let error = client.poll().map(|_| ()).unwrap_err();
    assert!(error.to_string().contains("keeps stopping"), "{error}");
}

#[test]
fn tokens_are_long_and_unique() {
    let (first, second) = (random_token().unwrap(), random_token().unwrap());
    assert_eq!(first.len(), 64);
    assert_ne!(first, second);
}
