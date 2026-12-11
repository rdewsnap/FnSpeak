// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A dictation streamed to the speech host while it is recorded, so the
//! host has heard most of it by the time the key comes up.
//!
//! The socket goes to `<pass.url>/v1/dictate/stream` with the pass, the
//! same as the upload. Audio goes as binary frames of 16 kHz mono PCM16 as
//! it is recorded; at release one `{"end":true,"context":…}` frame follows,
//! and the host sends one answer frame back (the upload's answer, or its
//! error) and closes. `{"cancel":true}` tells it the dictation was dropped.
//!
//! The first text frame, as soon as the socket is open, is
//! `{"context":…}` (protocol v1.1): the same context as the end frame, so
//! the host has the vocabulary and language for the stretches it
//! transcribes before release. Hosts on v1 pass over it.
//!
//! A thread of its own does the network, so recording never waits on it.
//! Any failure ends the stream, and the caller uploads the recording it
//! kept instead.

use super::{pcm16, HostedAnswer, HostedError, HostedRequest, HostedSpeech, Pass, CONNECT_TIMEOUT, DICTATE_MAX_TIMEOUT};
use crate::stt::SAMPLE_RATE;
use serde_json::Value;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use tungstenite::http::HeaderValue;
use tungstenite::{Message, WebSocket};

/// The longest audio frame sent: 100 ms.
const FRAME_SAMPLES: usize = SAMPLE_RATE as usize / 10;
/// How long the sender waits for audio before it looks at the socket.
const POLL: Duration = Duration::from_millis(20);
/// How often, while audio goes out, the sender looks for an early error
/// from the host, and how long each look may take.
const PEEK_EVERY: Duration = Duration::from_millis(100);
const PEEK_FOR: Duration = Duration::from_millis(2);
/// TLS and the websocket upgrade.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
/// A host that takes no audio for this long is gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Past the answer's deadline, how long release waits for the sender to
/// give up on its own before giving up on it.
const DEADLINE_GRACE: Duration = Duration::from_millis(500);
/// How often release, waiting for the answer, looks whether the network went.
const NETWORK_LOOK: Duration = Duration::from_millis(50);

/// Why a stream didn't bring the answer. For the debug log, which never
/// gets addresses, audio or text.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StreamError {
    #[error("the host doesn't take streams")]
    NotOffered,
    #[error("{0}")]
    Hosted(HostedError),
    #[error("the upgrade was refused with HTTP {0}")]
    Refused(u16),
    #[error("the host answered {0}")]
    Host(String),
    #[error("the connection dropped")]
    Dropped,
    #[error("no answer in time")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
}

enum Cmd {
    Audio(Vec<u8>),
    End { context: String, deadline: Instant },
}

/// One dictation's stream. Feed it with [`push`](Self::push) as audio is
/// recorded; [`HostedSpeech::dictate_streamed`] ends it at release.
/// Dropping it unfinished cancels the dictation on the host.
pub struct HostedStream {
    tx: Option<Sender<Cmd>>,
    answer: Receiver<Result<HostedAnswer, StreamError>>,
    cancelled: Arc<AtomicBool>,
    base_timeout: Duration,
    /// The client's "no network" flag, looked at while waiting.
    network_down: &'static AtomicBool,
}

impl HostedStream {
    /// Queue 16 kHz mono samples to be sent. Never waits on the network.
    pub fn push(&self, audio: &[f32]) {
        let Some(tx) = &self.tx else { return };
        for frame in audio.chunks(FRAME_SAMPLES) {
            if tx.send(Cmd::Audio(pcm16(frame))).is_err() {
                return; // The stream has already failed.
            }
        }
    }

    /// Send the end frame and wait for the host's answer, as long as the
    /// upload would have waited.
    fn finish(mut self, request: &HostedRequest, seconds: f32) -> Result<HostedAnswer, StreamError> {
        let timeout = (self.base_timeout + Duration::from_secs_f32(seconds / 2.0)).min(DICTATE_MAX_TIMEOUT);
        let deadline = Instant::now() + timeout;
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::End { context: request.json(), deadline });
        }
        // In short waits, so a network that goes meanwhile ends it at once.
        let give_up = deadline + DEADLINE_GRACE;
        loop {
            if self.network_down.load(Ordering::SeqCst) {
                return Err(StreamError::Hosted(HostedError::Offline));
            }
            let left = give_up.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(StreamError::Timeout);
            }
            match self.answer.recv_timeout(left.min(NETWORK_LOOK)) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(StreamError::Dropped),
            }
        }
    }
}

impl Drop for HostedStream {
    fn drop(&mut self) {
        if self.tx.is_some() {
            // Never finished: the sender sees the channel close and tells
            // the host, or doesn't connect at all.
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

impl HostedSpeech {
    /// Start streaming a dictation. Returns at once; a thread gets the
    /// pass and, if the host takes streams, connects, sends `request` as
    /// the early context and then the audio as it is pushed.
    pub fn stream(&self, request: &HostedRequest) -> HostedStream {
        let context = request.json();
        let (tx, rx) = mpsc::channel();
        let (answer_tx, answer) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (me, flag) = (self.clone(), cancelled.clone());
        // If no thread can be started the answer channel closes, and the
        // dictation is uploaded.
        let _ = std::thread::Builder::new().name("fnspeak-cloud-stream".into()).spawn(move || {
            let _ = answer_tx.send(me.run_stream(&context, &rx, &flag));
        });
        HostedStream { tx: Some(tx), answer, cancelled, base_timeout: self.inner.base_timeout, network_down: self.inner.network_down }
    }

    /// The host's answer for a dictation streamed with `stream`, or, if the
    /// stream fails for any reason, for `audio` uploaded in one piece.
    pub fn dictate_streamed(&self, stream: HostedStream, audio: &[f32], request: &HostedRequest) -> Result<HostedAnswer, HostedError> {
        let seconds = audio.len() as f32 / SAMPLE_RATE as f32;
        let released = Instant::now();
        // Gone while talking: no waiting for a stream that can't connect.
        if self.network_down() {
            drop(stream);
            return self.dictate(audio, request);
        }
        match stream.finish(request, seconds) {
            Ok(answer) => {
                log::debug!("cloud: streamed {seconds:.1} s, answer {} ms after release", released.elapsed().as_millis());
                self.inner.cache.lock().unwrap_or_else(|e| e.into_inner()).failed = None;
                Ok(answer)
            }
            Err(why) => {
                log::debug!("cloud: stream fell back to the upload after {} ms: {why}", released.elapsed().as_millis());
                self.dictate(audio, request)
            }
        }
    }

    /// The sender: everything on the network for one stream.
    fn run_stream(&self, context: &str, rx: &Receiver<Cmd>, cancelled: &AtomicBool) -> Result<HostedAnswer, StreamError> {
        if self.network_down() {
            return Err(StreamError::Hosted(HostedError::Offline));
        }
        let pass = self.pass().map_err(StreamError::Hosted)?;
        if !pass.stream {
            return Err(StreamError::NotOffered);
        }
        if cancelled.load(Ordering::SeqCst) {
            return Err(StreamError::Cancelled);
        }
        let mut ws = connect(&pass)?;
        self.saw_host();
        // Dropped while connecting: what's queued is never sent.
        let cancel = |ws: &mut WebSocket<Conn>| {
            let _ = send(ws, Message::text(r#"{"cancel":true}"#));
            let _ = ws.close(None);
            Err(StreamError::Cancelled)
        };
        if cancelled.load(Ordering::SeqCst) {
            return cancel(&mut ws);
        }
        send(&mut ws, Message::text(format!(r#"{{"context":{context}}}"#)))?;
        let mut peeked = Instant::now();
        let deadline = loop {
            match rx.recv_timeout(POLL) {
                Ok(Cmd::Audio(_)) if cancelled.load(Ordering::SeqCst) => return cancel(&mut ws),
                Ok(Cmd::Audio(pcm)) => send(&mut ws, Message::Binary(pcm.into()))?,
                Ok(Cmd::End { context, deadline }) => {
                    send(&mut ws, Message::text(format!(r#"{{"end":true,"context":{context}}}"#)))?;
                    break deadline;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return cancel(&mut ws),
            }
            if peeked.elapsed() >= PEEK_EVERY {
                peeked = Instant::now();
                // Only an error belongs here; an answer before the end
                // frame can't be for the whole dictation.
                if read_answer(&mut ws, peeked + PEEK_FOR)?.is_some() {
                    return Err(StreamError::Hosted(HostedError::BadAnswer));
                }
            }
        };
        let answer = read_answer(&mut ws, deadline);
        self.saw_host();
        let _ = ws.close(None);
        answer?.ok_or(StreamError::Timeout)
    }
}

fn send(ws: &mut WebSocket<Conn>, message: Message) -> Result<(), StreamError> {
    ws.send(message).map_err(|_| StreamError::Dropped)
}

/// Frames from the host until `until`: its answer, its error, or `None` if
/// neither came in time. Pings and other frames are passed over.
fn read_answer(ws: &mut WebSocket<Conn>, until: Instant) -> Result<Option<HostedAnswer>, StreamError> {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        ws.get_ref().tcp().set_read_timeout(Some(left.max(Duration::from_millis(1)))).map_err(|_| StreamError::Dropped)?;
        match ws.read() {
            Ok(Message::Text(text)) => {
                if let Some(answer) = answer_in(&text) {
                    return answer.map(Some);
                }
            }
            Ok(Message::Close(_)) => return Err(StreamError::Dropped),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(_) => return Err(StreamError::Dropped),
        }
    }
}

/// The answer or error in a text frame from the host; `None` for any other
/// frame, such as a ping.
fn answer_in(text: &str) -> Option<Result<HostedAnswer, StreamError>> {
    let frame: Value = serde_json::from_str(text).ok()?;
    if let Some(error) = frame.get("error") {
        // Only the code goes on, and only if it looks like one.
        let code = error.get("code").and_then(Value::as_str).unwrap_or("");
        let ok = !code.is_empty() && code.len() <= 40 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        return Some(Err(StreamError::Host(if ok { code.to_string() } else { "an error".into() })));
    }
    frame.get("text")?;
    Some(serde_json::from_value(frame).map_err(|_| StreamError::Hosted(HostedError::BadAnswer)))
}

/// Open the socket to the host, with the pass.
fn connect(pass: &Pass) -> Result<WebSocket<Conn>, StreamError> {
    let bad = || StreamError::Hosted(HostedError::BadAnswer);
    let base = pass.url.trim().trim_end_matches('/');
    let (secure, rest) = match (base.strip_prefix("https://"), base.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err(bad()),
    };
    let url = format!("{}://{rest}/v1/dictate/stream", if secure { "wss" } else { "ws" });
    let mut request = url.as_str().into_client_request().map_err(|_| bad())?;
    let host = request.uri().host().ok_or_else(bad)?.trim_start_matches('[').trim_end_matches(']').to_string();
    let port = request.uri().port_u16().unwrap_or(if secure { 443 } else { 80 });
    let headers = request.headers_mut();
    headers.insert("authorization", HeaderValue::from_str(&format!("Bearer {}", pass.pass)).map_err(|_| bad())?);
    headers.insert("user-agent", HeaderValue::from_static(concat!("FnSpeak/", env!("CARGO_PKG_VERSION"))));

    let tcp = open_tcp(&host, port)?;
    let setup = |tcp: &TcpStream| {
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        tcp.set_write_timeout(Some(WRITE_TIMEOUT))
    };
    setup(&tcp).map_err(|_| StreamError::Hosted(HostedError::Offline))?;
    let conn = if secure {
        let name = rustls::pki_types::ServerName::try_from(host).map_err(|_| bad())?;
        let tls = rustls::ClientConnection::new(tls_config()?, name).map_err(|_| StreamError::Hosted(HostedError::Offline))?;
        Conn::Tls(Box::new(rustls::StreamOwned::new(tls, tcp)))
    } else {
        Conn::Plain(tcp)
    };
    match tungstenite::client(request, conn) {
        Ok((ws, _)) => Ok(ws),
        Err(HandshakeError::Failure(tungstenite::Error::Http(response))) => Err(StreamError::Refused(response.status().as_u16())),
        Err(HandshakeError::Failure(tungstenite::Error::Io(e)))
            if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
        {
            Err(StreamError::Hosted(HostedError::Timeout))
        }
        Err(HandshakeError::Interrupted(_)) => Err(StreamError::Hosted(HostedError::Timeout)),
        Err(HandshakeError::Failure(_)) => Err(StreamError::Hosted(HostedError::Offline)),
    }
}

fn open_tcp(host: &str, port: u16) -> Result<TcpStream, StreamError> {
    let addrs = (host, port).to_socket_addrs().map_err(|_| StreamError::Hosted(HostedError::Offline))?;
    let mut failure = StreamError::Hosted(HostedError::Offline);
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(tcp) => return Ok(tcp),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => failure = StreamError::Hosted(HostedError::Timeout),
            Err(_) => {}
        }
    }
    Err(failure)
}

/// TLS as reqwest sets it up for the upload: the installed crypto provider
/// or aws-lc-rs, the system's certificate checks, and HTTP/1.1 only, which
/// the upgrade needs.
fn tls_config() -> Result<Arc<rustls::ClientConfig>, StreamError> {
    static CONFIG: OnceLock<Option<Arc<rustls::ClientConfig>>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            use rustls_platform_verifier::BuilderVerifierExt;
            let provider = rustls::crypto::CryptoProvider::get_default()
                .cloned()
                .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
            let mut config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .ok()?
                .with_platform_verifier()
                .ok()?
                .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Some(Arc::new(config))
        })
        .clone()
        .ok_or(StreamError::Hosted(HostedError::Offline))
}

/// The socket under the websocket, with or without TLS.
enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Conn {
    fn tcp(&self) -> &TcpStream {
        match self {
            Conn::Plain(tcp) => tcp,
            Conn::Tls(tls) => tls.get_ref(),
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(tcp) => tcp.read(buf),
            Conn::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(tcp) => tcp.write(buf),
            Conn::Tls(tls) => tls.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(tcp) => tcp.flush(),
            Conn::Tls(tls) => tls.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Play, StandIn, STREAM_PATH};
    use super::super::HostedConfig;
    use super::*;
    use serde_json::json;

    const STREAMED: &str = r#"{"text":"From the stream.","raw":"from the stream","cleaned":true}"#;
    const UPLOADED: &str = r#"{"text":"From the upload.","raw":"from the upload","cleaned":true}"#;
    const PING: &str = r#"{"type":"ping"}"#;
    const BUSY: &str = r#"{"error":{"code":"busy","message":"try later"}}"#;

    /// A host that takes streams and answers uploads differently, so a
    /// test can tell which route answered.
    fn host(play: Play) -> StandIn {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.streaming_pass_body("p1"))]);
        host.route("/v1/dictate", &[(200, UPLOADED)]);
        host.stream_route(play);
        host
    }

    fn client(host: &StandIn) -> HostedSpeech {
        HostedSpeech::new(HostedConfig { server_url: host.url.clone(), token: "fst_test".into(), client: "mac".into() })
            .unwrap()
            .with_base_timeout(Duration::from_millis(800))
    }

    fn request() -> HostedRequest {
        HostedRequest {
            text_before: "Dear Sam,".into(),
            app_name: "Mail".into(),
            app_id: "com.apple.mail".into(),
            style: "prose".into(),
            vocabulary: vec!["Corvane".into()],
            ..Default::default()
        }
    }

    fn speech() -> Vec<f32> {
        (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect()
    }

    /// Record `audio` into a new stream as a microphone would, in 20 ms
    /// buffers.
    fn record(c: &HostedSpeech, audio: &[f32]) -> HostedStream {
        let stream = c.stream(&request());
        for buffer in audio.chunks(320) {
            stream.push(buffer);
        }
        stream
    }

    fn text(answer: Result<HostedAnswer, HostedError>) -> String {
        answer.unwrap().text
    }

    #[test]
    fn without_a_network_nothing_is_tried_or_waited_for() {
        static DOWN: AtomicBool = AtomicBool::new(true);
        let host = host(Play::Answer(vec![STREAMED.into()]));
        let c = client(&host).with_network_flag(&DOWN);
        let audio = speech();
        let started = Instant::now();
        let stream = record(&c, &audio);
        assert_eq!(c.dictate_streamed(stream, &audio, &request()), Err(HostedError::Offline));
        assert!(started.elapsed() < Duration::from_millis(200), "took {:?}", started.elapsed());
        assert_eq!(host.hits("/v1/dictate/pass"), 0);
        assert_eq!(host.hits("/v1/dictate"), 0);
        assert!(host.streams().is_empty());
    }

    #[test]
    fn a_network_lost_while_talking_is_not_waited_for() {
        static DOWN: AtomicBool = AtomicBool::new(false);
        // The stream would hang until the deadline.
        let host = host(Play::Hang);
        let c = client(&host).with_network_flag(&DOWN);
        let audio = speech();
        let stream = record(&c, &audio);
        DOWN.store(true, Ordering::SeqCst);
        let released = Instant::now();
        assert_eq!(c.dictate_streamed(stream, &audio, &request()), Err(HostedError::Offline));
        assert!(released.elapsed() < Duration::from_millis(200), "took {:?}", released.elapsed());
        assert_eq!(host.hits("/v1/dictate"), 0, "no upload tried");
    }

    #[test]
    fn a_network_lost_after_release_ends_the_wait() {
        static DOWN: AtomicBool = AtomicBool::new(false);
        let host = host(Play::Hang);
        let c = client(&host).with_network_flag(&DOWN);
        let audio = speech();
        let stream = record(&c, &audio);
        let lose = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            DOWN.store(true, Ordering::SeqCst);
        });
        let released = Instant::now();
        assert_eq!(c.dictate_streamed(stream, &audio, &request()), Err(HostedError::Offline));
        lose.join().unwrap();
        // The test client would otherwise wait 800 ms and more for the hung stream.
        assert!(released.elapsed() < Duration::from_millis(600), "took {:?}", released.elapsed());
        assert_eq!(host.hits("/v1/dictate"), 0, "no upload tried");
    }

    #[test]
    fn a_network_back_is_used_again() {
        static DOWN: AtomicBool = AtomicBool::new(true);
        let host = host(Play::Answer(vec![STREAMED.into()]));
        let c = client(&host).with_network_flag(&DOWN);
        let audio = speech();
        assert_eq!(c.dictate_streamed(record(&c, &audio), &audio, &request()), Err(HostedError::Offline));
        super::super::set_network_flag(&DOWN, false);
        assert_eq!(text(c.dictate_streamed(record(&c, &audio), &audio, &request())), "From the stream.");
        assert_eq!(c.last_failure(), None, "the offline failure is cleared");
    }

    #[test]
    fn a_stream_marked_private_tells_the_host() {
        let host = host(Play::Answer(vec![STREAMED.into()]));
        let c = client(&host);
        let audio = speech();
        let stream = record(&c, &audio);
        let private = HostedRequest { private: true, ..request() };
        assert_eq!(text(c.dictate_streamed(stream, &audio, &private)), "From the stream.");
        let streams = host.streams();
        assert_eq!(streams[0].end.as_ref().unwrap()["private"], true, "in the end frame");
        assert!(streams[0].texts[0]["context"].get("private").is_none(), "not private when it began");
    }

    #[test]
    fn streams_the_audio_and_takes_the_answer() {
        let host = host(Play::Answer(vec![PING.into(), STREAMED.into()]));
        let c = client(&host);
        let audio = speech();
        let stream = record(&c, &audio);
        assert_eq!(text(c.dictate_streamed(stream, &audio, &request())), "From the stream.");

        assert_eq!(host.hits("/v1/dictate"), 0, "nothing uploaded");
        let streams = host.streams();
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].audio, pcm16(&audio), "every sample, in order, as PCM16");
        let sent: Value = serde_json::from_str(&request().json()).unwrap();
        assert_eq!(sent["language"], "en");
        assert_eq!(sent["app_id"], "com.apple.mail");
        assert_eq!(streams[0].texts[0]["context"]["app_id"], "com.apple.mail", "in the early context too");
        assert_eq!(streams[0].end.as_ref(), Some(&sent), "the upload's context");
        assert_eq!(streams[0].texts.first(), Some(&json!({ "context": sent })), "the context comes first");
        assert_eq!(streams[0].audio_before_context, Some(0), "before any audio");
        assert_eq!(streams[0].texts.len(), 2, "the early context and the end, nothing else");
        assert!(!streams[0].cancelled);
        assert!(streams[0].headers.to_ascii_lowercase().contains("authorization: bearer p1"));
        assert_eq!(host.hits("/v1/dictate/pass"), 1);
    }

    #[test]
    fn an_error_frame_falls_back_to_the_upload() {
        let host = host(Play::Answer(vec![BUSY.into()]));
        let c = client(&host);
        let audio = speech();
        assert_eq!(text(c.dictate_streamed(record(&c, &audio), &audio, &request())), "From the upload.");
        let uploads = host.requests("/v1/dictate");
        assert_eq!(uploads.len(), 1);
        let wav = super::super::wav(&audio);
        assert!(uploads[0].body.windows(wav.len()).any(|w| w == wav.as_slice()), "the whole recording was uploaded");
    }

    #[test]
    fn an_error_while_recording_falls_back_to_the_upload() {
        let host = host(Play::Early(BUSY.into()));
        let c = client(&host);
        let audio = speech();
        let stream = record(&c, &audio);
        host.wait_for_streams(|s| !s.is_empty());
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        assert_eq!(text(c.dictate_streamed(stream, &audio, &request())), "From the upload.");
        assert!(started.elapsed() < Duration::from_millis(500), "known before release, so no wait");
    }

    #[test]
    fn a_dropped_connection_falls_back_to_the_upload() {
        let host = host(Play::DropAfter(3_200));
        let c = client(&host);
        let audio = speech();
        let stream = record(&c, &audio);
        let streams = host.wait_for_streams(|s| s.first().is_some_and(|s| s.audio.len() >= 3_200));
        assert!(streams[0].audio.len() < pcm16(&audio).len(), "dropped part way");
        assert_eq!(text(c.dictate_streamed(stream, &audio, &request())), "From the upload.");
        assert_eq!(host.hits("/v1/dictate"), 1);
    }

    #[test]
    fn a_pass_without_streaming_uploads() {
        let host = host(Play::Answer(vec![STREAMED.into()]));
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p1"))]);
        let c = client(&host);
        let audio = speech();
        assert_eq!(text(c.dictate_streamed(record(&c, &audio), &audio, &request())), "From the upload.");
        assert_eq!(host.hits(STREAM_PATH), 0, "never tried");
        assert_eq!(host.hits("/v1/dictate"), 1);
    }

    #[test]
    fn a_refused_upgrade_uploads() {
        let host = host(Play::Refuse(402));
        let c = client(&host);
        let audio = speech();
        assert_eq!(text(c.dictate_streamed(record(&c, &audio), &audio, &request())), "From the upload.");
        assert_eq!(host.hits(STREAM_PATH), 1);
        assert_eq!(host.hits("/v1/dictate"), 1);
    }

    #[test]
    fn dropping_the_stream_cancels_on_the_host() {
        let host = host(Play::Answer(vec![STREAMED.into()]));
        let c = client(&host);
        let stream = record(&c, &speech());
        host.wait_for_streams(|s| s.first().is_some_and(|s| !s.audio.is_empty()));
        drop(stream);
        let streams = host.wait_for_streams(|s| s[0].cancelled);
        assert!(streams[0].cancelled);
        assert_eq!(streams[0].end, None);
        assert_eq!(host.hits("/v1/dictate"), 0);
    }

    #[test]
    fn a_stream_dropped_while_connecting_sends_no_audio() {
        let host = host(Play::SlowUpgrade(300));
        let c = client(&host);
        let stream = record(&c, &speech());
        // Dropped once the upgrade is asked for, before it's answered.
        let asked = Instant::now();
        while host.hits(STREAM_PATH) == 0 && asked.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(stream);
        let streams = host.wait_for_streams(|s| s.first().is_some_and(|s| s.cancelled));
        assert!(streams[0].cancelled);
        assert!(streams[0].audio.is_empty(), "{} bytes sent after the drop", streams[0].audio.len());
        assert!(streams[0].texts.iter().all(|t| t["cancel"] == true));
    }

    #[test]
    fn no_answer_in_time_falls_back_to_the_upload() {
        let host = host(Play::Hang);
        let c = client(&host);
        let audio = speech();
        let stream = record(&c, &audio);
        let started = Instant::now();
        assert_eq!(text(c.dictate_streamed(stream, &audio, &request())), "From the upload.");
        // 800 ms plus half the second of audio, then the upload.
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(1_300) && waited < Duration::from_secs(3), "waited {waited:?}");
        assert!(host.streams()[0].end.is_some());
        assert_eq!(host.hits("/v1/dictate"), 1);
    }

    #[test]
    fn frames_without_text_or_error_are_passed_over() {
        assert_eq!(answer_in(PING), None);
        assert_eq!(answer_in("not json"), None);
        assert_eq!(answer_in(BUSY), Some(Err(StreamError::Host("busy".into()))));
        assert_eq!(
            answer_in(r#"{"error":{"code":"has spaces and /paths"}}"#),
            Some(Err(StreamError::Host("an error".into()))),
            "nothing odd reaches the log"
        );
        assert_eq!(answer_in(r#"{"text":5}"#), Some(Err(StreamError::Hosted(HostedError::BadAnswer))));
        assert_eq!(answer_in(STREAMED).unwrap().unwrap().text, "From the stream.");
    }
}
