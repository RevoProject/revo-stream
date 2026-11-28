use super::*;
use crate::ipc::{encode_preview_frame, UiToEngine};
use crate::transport::test_pair;

struct Solid(u32, u32, Vec<u8>);
impl PreviewPixels for Solid {
    fn dimensions(&self) -> (u32, u32) {
        (self.0, self.1)
    }
    fn pixels(&self) -> &[u8] {
        &self.2
    }
}

#[test]
fn frames_survive_arbitrary_fragmentation_and_read_timeouts() {
    let (mut client, mut server) = test_pair().unwrap();
    let mut bytes = encode_frame(&UiToEngine::RequestSnapshot { request_id: 3 }).unwrap();
    bytes.extend(encode_preview_frame(&PreviewFrame::new(1, 2, vec![7; 8])).unwrap());
    let sender = std::thread::spawn(move || {
        for byte in bytes {
            client.write_all(&[byte]).unwrap();
            std::thread::sleep(Duration::from_millis(4));
        }
    });
    server
        .set_read_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    let mut reader = FrameReader::for_client();
    let mut timeouts = 0;
    let mut next = || loop {
        match reader.read(&mut server) {
            Ok(frame) => return frame,
            Err(error) if is_timeout(&error) => timeouts += 1,
            Err(error) => panic!("{error}"),
        }
    };
    let request: UiToEngine = next().unwrap().decode().unwrap();
    assert_eq!(request, UiToEngine::RequestSnapshot { request_id: 3 });
    assert!(matches!(next(), Some(WireFrame::Preview(frame)) if frame.pixels == vec![7; 8]));
    assert!(next().is_none());
    assert!(timeouts > 0, "the test must exercise timeouts");
    sender.join().unwrap();
}

#[test]
fn oversized_and_unexpected_frames_are_rejected_before_buffering() {
    let mut reader = FrameReader::for_engine();
    let error = reader.read(&mut &u32::MAX.to_le_bytes()[..]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(reader.buffer.capacity() < 1024);
    let preview = encode_preview_frame(&PreviewFrame::new(1, 1, vec![0; 4])).unwrap();
    assert!(FrameReader::for_engine().read(&mut &preview[..]).is_err());
}

#[test]
fn truncated_frames_are_errors_not_orderly_eof() {
    let frame = encode_frame(&UiToEngine::RequestSnapshot { request_id: 1 }).unwrap();
    for cut in 1..frame.len() {
        let error = FrameReader::for_engine()
            .read(&mut &frame[..cut])
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    }
}

fn handshake(client: Option<&'static str>, server: Option<&str>) -> (bool, bool) {
    let (mut near, mut far) = test_pair().unwrap();
    let opener = std::thread::spawn(move || client_handshake(&mut near, client).is_ok());
    let accepted = server_handshake(&mut far, server).is_ok();
    (opener.join().unwrap(), accepted)
}

#[test]
fn handshake_requires_the_expected_token() {
    assert_eq!(handshake(Some("secret"), Some("secret")), (true, true));
    assert_eq!(handshake(Some("secreT"), Some("secret")), (false, false));
    assert_eq!(handshake(None, Some("secret")), (false, false));
    assert_eq!(handshake(None, None), (true, true));
}

#[test]
fn handshake_rejects_other_protocol_versions_and_old_clients() {
    let (mut near, mut far) = test_pair().unwrap();
    send_now(
        &mut near,
        &Hello {
            version: PROTOCOL_VERSION - 1,
            token: None,
        },
    )
    .unwrap();
    assert!(server_handshake(&mut far, None).is_err());
    let (mut near, mut far) = test_pair().unwrap();
    send_now(&mut near, &"RequestSnapshot").unwrap();
    assert!(server_handshake(&mut far, None).is_err());
}

#[test]
fn a_stalled_peer_never_blocks_the_sender_and_only_gets_the_newest_push() {
    let (near, mut far) = test_pair().unwrap();
    let writer = FrameWriter::spawn(near).unwrap();
    let started = Instant::now();
    for value in 0..50u8 {
        let frame = Arc::new(Solid(512, 512, vec![value; 512 * 512 * 4]));
        writer.push_preview(frame).unwrap();
    }
    writer.send(&"reply").unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    let closer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(writer);
    });
    let mut reader = FrameReader::for_client();
    let (mut frames, mut last, mut replied) = (0, 0, false);
    while let Some(frame) = reader.read(&mut far).unwrap() {
        match frame {
            WireFrame::Preview(frame) => {
                frames += 1;
                last = frame.pixels[0];
            }
            WireFrame::Control(_) => replied = true,
        }
    }
    closer.join().unwrap();
    assert!(replied && last == 49 && frames < 50, "{frames} {last}");
}

#[test]
fn frames_too_large_for_the_protocol_are_refused_locally() {
    let (near, _far) = test_pair().unwrap();
    let writer = FrameWriter::spawn(near).unwrap();
    let huge = Arc::new(Solid(7680, 4320, vec![0; 7680 * 4320 * 4]));
    assert!(writer.push_preview(huge).is_err());
    assert!(writer.send(&"still usable").is_ok());
}

/// Small deterministic generator, so a failure can be repeated.
struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

/// Delivers bytes in random pieces with timeouts and interruptions between.
struct Choppy<'a>(&'a [u8], Random);
impl Read for Choppy<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.1.below(4) {
            0 => return Err(ErrorKind::WouldBlock.into()),
            1 => return Err(ErrorKind::Interrupted.into()),
            _ => {}
        }
        let count = (1 + self.1.below(40)).min(out.len()).min(self.0.len());
        out[..count].copy_from_slice(&self.0[..count]);
        self.0 = &self.0[count..];
        Ok(count)
    }
}

fn sample_stream() -> Vec<u8> {
    let message = serde_json::to_vec(&UiToEngine::Shutdown { request_id: 7 }).unwrap();
    let mut bytes = (message.len() as u32).to_le_bytes().to_vec();
    bytes.extend(&message);
    let mut frame = PreviewFrame::new(8, 4, (0..128).collect());
    frame.request_id = 9;
    bytes.extend(encode_preview_frame(&frame).unwrap());
    bytes.extend((message.len() as u32).to_le_bytes());
    bytes.extend(&message);
    bytes
}

/// Reads to the end or the first error, retrying timeouts.
fn drain(reader: &mut FrameReader, stream: &mut Choppy<'_>) -> (usize, bool) {
    let mut frames = 0;
    loop {
        match reader.read(stream) {
            Ok(Some(_)) => frames += 1,
            Ok(None) => return (frames, true),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(_) => return (frames, false),
        }
    }
}

#[test]
fn mixed_frames_survive_random_fragmentation() {
    let bytes = sample_stream();
    for seed in 1..=500 {
        let mut stream = Choppy(&bytes, Random(seed));
        let mut reader = FrameReader::for_client();
        assert_eq!(drain(&mut reader, &mut stream), (3, true), "seed {seed}");
    }
}

#[test]
fn a_stream_cut_anywhere_is_an_error_except_between_frames() {
    let bytes = sample_stream();
    let control = (bytes.len() - 24 - 128) / 2;
    let boundaries = [0, control, control + 24 + 128, bytes.len()];
    for cut in 0..=bytes.len() {
        let mut stream = Choppy(&bytes[..cut], Random(cut as u64 + 1));
        let (_, clean) = drain(&mut FrameReader::for_client(), &mut stream);
        assert_eq!(clean, boundaries.contains(&cut), "cut at {cut}");
    }
}

#[test]
fn corrupted_streams_never_panic_or_buffer_more_than_they_carry() {
    let original = sample_stream();
    for seed in 1..=5_000 {
        let mut random = Random(seed);
        let mut bytes = original.clone();
        for _ in 0..=random.below(6) {
            let at = random.below(bytes.len());
            bytes[at] = random.next() as u8;
        }
        for mut reader in [FrameReader::for_client(), FrameReader::for_engine()] {
            let mut stream = Choppy(&bytes, Random(seed));
            loop {
                match reader.read(&mut stream) {
                    Ok(Some(frame @ WireFrame::Control(_))) => {
                        let _ = frame.decode::<UiToEngine>();
                    }
                    Ok(Some(WireFrame::Preview(_))) => {}
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    Ok(None) | Err(_) => break,
                }
            }
            assert!(reader.buffer.len() <= bytes.len());
        }
    }
}

#[test]
fn concurrent_large_replies_arrive_whole_and_in_order_per_sender() {
    let (near, mut far) = test_pair().unwrap();
    let writer = Arc::new(FrameWriter::spawn(near).unwrap());
    let senders: Vec<_> = (0..4u64)
        .map(|sender| {
            let writer = Arc::clone(&writer);
            std::thread::spawn(move || {
                for number in 0..25u64 {
                    let payload = vec![sender; 20_000];
                    writer.send(&(sender, number, payload)).unwrap();
                }
            })
        })
        .collect();
    let mut next = [0u64; 4];
    let mut reader = FrameReader::for_client();
    for _ in 0..100 {
        // Slow on purpose: the senders get ahead of the reader.
        std::thread::sleep(std::time::Duration::from_millis(1));
        let frame = reader.read(&mut far).unwrap().unwrap();
        let (sender, number, payload): (u64, u64, Vec<u64>) = frame.decode().unwrap();
        assert_eq!(number, next[sender as usize]);
        next[sender as usize] += 1;
        assert!(payload.len() == 20_000 && payload.iter().all(|value| *value == sender));
    }
    assert_eq!(next, [25; 4]);
    senders
        .into_iter()
        .for_each(|sender| sender.join().unwrap());
}
