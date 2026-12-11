// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! FnSpeak Cloud dictation: speech-to-text and cleanup both on the speech
//! host, the same route the iPhone app takes.
//!
//! The account's FnSpeak server hands out a short-lived pass (and the
//! host's address) at `POST /v1/dictate/pass`. The audio then goes straight
//! to the host with that pass, never through the server. Passes are cached
//! until shortly before they expire; a pass the host turns away is dropped
//! and one fresh pass is tried. Recording start calls [`HostedSpeech::wake`]
//! so the host's GPU is up by the time the audio arrives, and so a
//! connection to it is already open when the audio is sent at release.
//!
//! When the pass says the host takes a stream, a dictation is also sent
//! while it is recorded (see [`HostedStream`]), so the answer comes back
//! soon after release however long the dictation was. The whole recording
//! is still kept, and goes up in one piece if the stream fails.
//!
//! Nothing here logs or keeps audio or text. Callers fall back to the local
//! pipeline on any error, so a dictation is never lost to the network.

use crate::context::DictationContext;
use crate::stt::SAMPLE_RATE;
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod stream;
pub use stream::HostedStream;

/// A pass with less than this left is treated as expired: a dictation can
/// take a while to upload and run.
const PASS_MARGIN_MS: i64 = 30_000;
/// How long a server's "no" (no plan, no host, signed out) is believed
/// before asking again, so a dictation doesn't wait on the same answer.
const REFUSAL_TTL: Duration = Duration::from_secs(10 * 60);
/// The host stays up for a minute or so after a wake.
const WAKE_EVERY: Duration = Duration::from_secs(60);
/// How long after the host last answered its connection is taken to still
/// be open. The host's side decides when an idle one is closed, and the
/// pool can't be asked, so recording start opens one again after this.
const CONNECTION_WARM_FOR: Duration = Duration::from_secs(30);
/// How long the pool keeps an idle connection on this side: past the
/// longest usual dictation, so the one opened at key press is still there
/// at release. reqwest's default is 90 s.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Set by the app when the computer has no network at all (Wi-Fi off, no
/// cable), and cleared when it's back. Only an absent network: a slow one
/// is left to the timeouts. A shell that never sets it keeps today's way.
static NETWORK_DOWN: AtomicBool = AtomicBool::new(false);

/// Tell FnSpeak Cloud dictation whether there's any network. Without one,
/// a dictation goes to this computer at once, with `offline` as the reason.
pub fn set_network_down(down: bool) {
    set_network_flag(&NETWORK_DOWN, down);
}

fn set_network_flag(flag: &AtomicBool, down: bool) {
    if flag.swap(down, Ordering::SeqCst) != down {
        log::info!("cloud: network {}", if down { "gone, dictating on this computer" } else { "back" });
    }
}
const PASS_TIMEOUT: Duration = Duration::from_secs(8);
const WAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// A dictation's own timeout is this plus half its length, up to the cap:
/// enough for a host that is waking from idle (about 11 s) on a short
/// dictation, and for the upload and transcription of a long one.
const DICTATE_BASE_TIMEOUT: Duration = Duration::from_secs(15);
const DICTATE_MAX_TIMEOUT: Duration = Duration::from_secs(120);
/// The host keeps this much of the field text.
const TEXT_BEFORE_CHARS: usize = 2000;
/// The host keeps 40 vocabulary terms.
const VOCABULARY_TERMS: usize = 40;

#[derive(Clone, Debug)]
pub struct HostedConfig {
    /// The FnSpeak server's root, e.g. `https://cloud.fnspeak.com`. A
    /// trailing `/v1` or slash is fine.
    pub server_url: String,
    /// The account's API token.
    pub token: String,
    /// `mac`, `iphone` or `other`, so usage can tell the apps apart.
    pub client: String,
}

/// What the host made of a dictation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct HostedAnswer {
    /// Cleaned when `cleaned`, otherwise the same as `raw`.
    pub text: String,
    #[serde(default)]
    pub raw: String,
    #[serde(default)]
    pub cleaned: bool,
}

/// Why a dictation couldn't go through FnSpeak Cloud. The messages go to the
/// log, so they never carry addresses, audio or text.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostedError {
    #[error("not signed in")]
    SignedOut,
    #[error("the account's sign-in was refused")]
    SignInExpired,
    #[error("the plan doesn't include hosted dictation")]
    NotOnPlan,
    #[error("the server has no speech host")]
    NoHost,
    #[error("the speech host refused the pass")]
    PassRefused,
    #[error("couldn't connect")]
    Offline,
    #[error("timed out")]
    Timeout,
    #[error("HTTP {0}")]
    Status(u16),
    #[error("the answer couldn't be read")]
    BadAnswer,
}

impl HostedError {
    /// A short, stable name for logs and for the app to pick a message by.
    pub fn code(&self) -> &'static str {
        match self {
            HostedError::SignedOut => "signed_out",
            HostedError::SignInExpired => "sign_in_expired",
            HostedError::NotOnPlan => "not_on_plan",
            HostedError::NoHost => "no_host",
            HostedError::PassRefused => "pass_refused",
            HostedError::Offline => "offline",
            HostedError::Timeout => "timeout",
            HostedError::Status(_) => "host_error",
            HostedError::BadAnswer => "bad_answer",
        }
    }

    /// Answers about the account rather than the moment: worth remembering
    /// for a while instead of asking again on every dictation.
    fn lasting(&self) -> bool {
        matches!(self, HostedError::SignedOut | HostedError::SignInExpired | HostedError::NotOnPlan | HostedError::NoHost)
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Pass {
    url: String,
    pass: String,
    /// Milliseconds since 1970.
    expires_at: i64,
    /// The host takes dictations streamed at `/v1/dictate/stream`. Servers
    /// from before streaming leave it out.
    #[serde(default)]
    stream: bool,
}

impl Pass {
    fn usable(&self, now_ms: i64) -> bool {
        self.expires_at - now_ms > PASS_MARGIN_MS
    }
}

#[derive(Default)]
struct Cache {
    pass: Option<Pass>,
    refused: Option<(Instant, HostedError)>,
    woken: Option<Instant>,
    /// When the speech host last answered, or a request to it was started.
    host_seen: Option<Instant>,
    /// Why the last dictation didn't go through, until one does.
    failed: Option<HostedError>,
}

/// What recording start sends to the speech host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WarmUp {
    /// The once-a-minute wake.
    Wake,
    /// The same request, only to open a connection again.
    Reconnect,
    Nothing,
}

/// Connections the client has opened, counted by a layer around its
/// connector, so a request can tell whether it got a pooled one.
#[derive(Default)]
struct Connects {
    opened: AtomicU64,
    /// TCP and TLS for the latest one, in microseconds.
    last_us: AtomicU64,
}

#[derive(Clone)]
struct CountConnects(Arc<Connects>);

impl<S> tower_layer::Layer<S> for CountConnects {
    type Service = Counted<S>;
    fn layer(&self, inner: S) -> Counted<S> {
        Counted { inner, connects: self.0.clone() }
    }
}

#[derive(Clone)]
struct Counted<S> {
    inner: S,
    connects: Arc<Connects>,
}

impl<S, R> tower_service::Service<R> for Counted<S>
where
    S: tower_service::Service<R>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let connects = self.connects.clone();
        connects.opened.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let connecting = self.inner.call(req);
        Box::pin(async move {
            let out = connecting.await;
            connects.last_us.store(started.elapsed().as_micros() as u64, Ordering::Relaxed);
            out
        })
    }
}

struct Inner {
    /// The app's word that there's no network at all (`set_network_down`).
    network_down: &'static AtomicBool,
    config: HostedConfig,
    http: reqwest::blocking::Client,
    connects: Arc<Connects>,
    cache: Mutex<Cache>,
    /// Held while a pass is fetched, so a wake and a dictation that start
    /// together share one request.
    fetching: Mutex<()>,
    base_timeout: Duration,
}

/// The client for FnSpeak Cloud dictation. Cheap to clone; clones share
/// the pass cache.
#[derive(Clone)]
pub struct HostedSpeech {
    inner: Arc<Inner>,
}

/// The language every hosted dictation says it's in.
const DICTATION_LANGUAGE: &str = "en";

/// What goes with the audio: enough context for the host's cleanup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostedRequest {
    pub text_before: String,
    pub app_name: String,
    /// The app's bundle id (or Windows exe name), so the server picks the
    /// app's family by id rather than guessing from `app_name` ("Code" is
    /// VS Code). Not sent when empty.
    pub app_id: String,
    /// What of the page a built-in family needs to be picked, from
    /// [`crate::apps::page_for_cloud`]: the address cut to its host (or host
    /// and first folder), or the words a window-title rule matched. Nothing
    /// when no family needs it.
    pub url: Option<String>,
    pub window_title: Option<String>,
    pub style: String,
    pub vocabulary: Vec<String>,
    /// Said into a password field, found only after it was streamed: the
    /// host must keep nothing of it (no "Help improve FnSpeak" sample).
    /// Sent only when true.
    pub private: bool,
}

impl HostedRequest {
    pub fn new(ctx: &DictationContext, vocabulary: &[String]) -> Self {
        let chars: Vec<char> = ctx.text_before.chars().collect();
        let tail: String = chars[chars.len().saturating_sub(TEXT_BEFORE_CHARS)..].iter().collect();
        let page = crate::apps::page_for_cloud(ctx);
        HostedRequest {
            text_before: tail,
            app_name: ctx.app_name.clone(),
            app_id: ctx.app_id.trim().to_string(),
            url: page.url,
            window_title: page.window_title,
            style: ctx.style().instructions().to_string(),
            vocabulary: vocabulary.iter().take(VOCABULARY_TERMS).cloned().collect(),
            private: ctx.secure,
        }
    }

    /// The context as the host takes it, in the upload's `context` part and
    /// the stream's context frames. `language` is always English: cleanup
    /// has only been tested on English. `app_id`, `url` and `window_title`
    /// only go when there is something in them; servers from before them
    /// pass over fields they don't know.
    fn json(&self) -> String {
        let mut ctx = json!({
            "text_before": self.text_before,
            "app_name": self.app_name,
            "style": self.style,
            "language": DICTATION_LANGUAGE,
        });
        if !self.vocabulary.is_empty() {
            ctx["vocabulary"] = json!(self.vocabulary);
        }
        if !self.app_id.is_empty() {
            ctx["app_id"] = json!(self.app_id);
        }
        if let Some(url) = self.url.as_deref().filter(|u| !u.is_empty()) {
            ctx["url"] = json!(url);
        }
        if let Some(title) = self.window_title.as_deref().filter(|t| !t.is_empty()) {
            ctx["window_title"] = json!(title);
        }
        if self.private {
            ctx["private"] = json!(true);
        }
        ctx.to_string()
    }
}

impl HostedSpeech {
    pub fn new(config: HostedConfig) -> Result<Self, HostedError> {
        if config.token.trim().is_empty() {
            return Err(HostedError::SignedOut);
        }
        let connects = Arc::new(Connects::default());
        // One client for the pass, the wake and the upload, so the upload
        // goes on the connection the wake opened.
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .pool_idle_timeout(POOL_IDLE_TIMEOUT)
            .connector_layer(CountConnects(connects.clone()))
            .user_agent(concat!("FnSpeak/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| HostedError::Offline)?;
        Ok(HostedSpeech {
            inner: Arc::new(Inner {
                network_down: &NETWORK_DOWN,
                config,
                http,
                connects,
                cache: Mutex::new(Cache::default()),
                fetching: Mutex::new(()),
                base_timeout: DICTATE_BASE_TIMEOUT,
            }),
        })
    }

    /// A network flag of its own, for tests: the process-wide one is shared
    /// by every test running at once.
    #[cfg(test)]
    pub(crate) fn with_network_flag(self, flag: &'static AtomicBool) -> Self {
        let inner = Arc::try_unwrap(self.inner).ok().expect("not yet shared");
        HostedSpeech { inner: Arc::new(Inner { network_down: flag, ..inner }) }
    }

    /// No network at all, as the app last heard: nothing is tried, so a
    /// dictation goes to this Mac at once instead of after the timeouts.
    pub(crate) fn network_down(&self) -> bool {
        self.inner.network_down.load(Ordering::SeqCst)
    }

    /// Shorter timeouts, for tests.
    #[cfg(test)]
    pub(crate) fn with_base_timeout(self, timeout: Duration) -> Self {
        let inner = Arc::try_unwrap(self.inner).ok().expect("not yet shared");
        HostedSpeech { inner: Arc::new(Inner { base_timeout: timeout, ..inner }) }
    }

    /// Get a pass ready, wake the host and leave a connection to it open,
    /// in the background. Called when recording starts; returns at once.
    /// Sends one request at most, and none while a connection is likely
    /// still open from the last one.
    pub fn wake(&self) {
        if self.network_down() {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let Ok(pass) = me.pass() else { return };
            let step = me.warm_up(Instant::now());
            if step == WarmUp::Nothing {
                return;
            }
            // /wake costs the host nothing when it is already up, so it
            // doubles as the cheapest way to open a connection.
            let url = format!("{}/wake", pass.url.trim_end_matches('/'));
            let opened = me.inner.connects.opened.load(Ordering::Relaxed);
            match me.inner.http.get(url).timeout(WAKE_TIMEOUT).send() {
                Ok(_) => {
                    me.saw_host();
                    let what = if step == WarmUp::Wake { "speech host woken" } else { "connection to the speech host reopened" };
                    log::debug!("cloud: {what} on {}", me.connection_note(opened));
                }
                Err(e) => log::info!("cloud: wake failed: {}", transport(&e)),
            }
        });
    }

    /// Transcribe and clean 16 kHz mono audio on the host.
    pub fn dictate(&self, audio: &[f32], request: &HostedRequest) -> Result<HostedAnswer, HostedError> {
        let result = if self.network_down() { Err(HostedError::Offline) } else { self.upload_watching(audio, request) };
        self.inner.cache.lock().unwrap_or_else(|e| e.into_inner()).failed = result.as_ref().err().cloned();
        result
    }

    /// Why the last dictation couldn't go through FnSpeak Cloud, or `None`
    /// once one has. A streamed dictation that failed ends in an upload, so
    /// this covers both. For a shell with no speech model of its own, which
    /// has to say why a dictation was lost.
    pub fn last_failure(&self) -> Option<HostedError> {
        self.inner.cache.lock().unwrap_or_else(|e| e.into_inner()).failed.clone()
    }

    /// `upload`, given up on at once if the network goes meanwhile: it runs
    /// on a thread of its own, looked at in short waits.
    /// Once given up on, the thread sends nothing more.
    fn upload_watching(&self, audio: &[f32], request: &HostedRequest) -> Result<HostedAnswer, HostedError> {
        let (tx, rx) = std::sync::mpsc::channel();
        let abandoned = Arc::new(AtomicBool::new(false));
        let (me, clip, req, flag) = (self.clone(), audio.to_vec(), request.clone(), abandoned.clone());
        let spawned = std::thread::Builder::new().name("fnspeak-cloud-upload".into()).spawn(move || {
            let _ = tx.send(me.upload(&clip, &req, &flag));
        });
        if spawned.is_err() {
            return self.upload(audio, request, &AtomicBool::new(false));
        }
        loop {
            if self.network_down() {
                abandoned.store(true, Ordering::SeqCst);
                return Err(HostedError::Offline);
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => return result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(HostedError::Offline),
            }
        }
    }

    fn upload(&self, audio: &[f32], request: &HostedRequest, abandoned: &AtomicBool) -> Result<HostedAnswer, HostedError> {
        let boundary = format!("fnspeak-{:x}", now_ns());
        let body = multipart(&boundary, &wav(audio), &request.json());
        let seconds = audio.len() as f32 / SAMPLE_RATE as f32;
        let timeout = (self.inner.base_timeout + Duration::from_secs_f32(seconds / 2.0)).min(DICTATE_MAX_TIMEOUT);
        let given_up = || if abandoned.load(Ordering::SeqCst) { Err(HostedError::Offline) } else { Ok(()) };

        let pass = self.pass()?;
        given_up()?;
        match self.send(&pass, &boundary, &body, timeout) {
            Err(HostedError::PassRefused) => {
                // A pass the host no longer takes: one go with a fresh one.
                self.forget_pass();
                let fresh = self.pass()?;
                given_up()?;
                self.send(&fresh, &boundary, &body, timeout).inspect_err(|_| self.forget_pass())
            }
            Err(e) => {
                self.forget_pass();
                Err(e)
            }
            ok => ok,
        }
    }

    fn send(&self, pass: &Pass, boundary: &str, body: &[u8], timeout: Duration) -> Result<HostedAnswer, HostedError> {
        let url = format!("{}/v1/dictate", pass.url.trim_end_matches('/'));
        let opened = self.inner.connects.opened.load(Ordering::Relaxed);
        let started = Instant::now();
        let resp = self
            .inner
            .http
            .post(url)
            .bearer_auth(&pass.pass)
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .header("accept", "application/json")
            .timeout(timeout)
            .body(body.to_vec())
            .send()
            .map_err(|e| transport(&e))?;
        self.saw_host();
        log::debug!("cloud: upload on {}, answered in {} ms", self.connection_note(opened), started.elapsed().as_millis());
        let status = resp.status().as_u16();
        if status == 401 || status == 403 {
            return Err(HostedError::PassRefused);
        }
        if !(200..300).contains(&status) {
            return Err(HostedError::Status(status));
        }
        resp.json::<HostedAnswer>().map_err(|e| if e.is_timeout() { HostedError::Timeout } else { HostedError::BadAnswer })
    }

    /// A pass that is still good, from the cache or the server.
    fn pass(&self) -> Result<Pass, HostedError> {
        if let Some(known) = self.cached() {
            return known;
        }
        let _fetching = self.inner.fetching.lock().unwrap_or_else(|e| e.into_inner());
        // Someone else may have fetched one while this waited.
        if let Some(known) = self.cached() {
            return known;
        }
        let fetched = self.fetch_pass();
        let mut cache = self.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
        match &fetched {
            Ok(pass) => {
                cache.pass = Some(pass.clone());
                cache.refused = None;
            }
            Err(e) if e.lasting() => cache.refused = Some((Instant::now(), e.clone())),
            Err(_) => {}
        }
        fetched
    }

    fn cached(&self) -> Option<Result<Pass, HostedError>> {
        let cache = self.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pass) = cache.pass.as_ref().filter(|p| p.usable(now_ms())) {
            return Some(Ok(pass.clone()));
        }
        match &cache.refused {
            Some((when, why)) if when.elapsed() < REFUSAL_TTL => Some(Err(why.clone())),
            _ => None,
        }
    }

    fn fetch_pass(&self) -> Result<Pass, HostedError> {
        let config = &self.inner.config;
        let resp = self
            .inner
            .http
            .post(format!("{}/v1/dictate/pass", server_root(&config.server_url)))
            .bearer_auth(&config.token)
            .header("x-fnspeak-client", &config.client)
            .header("accept", "application/json")
            .timeout(PASS_TIMEOUT)
            .send()
            .map_err(|e| transport(&e))?;
        match resp.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(HostedError::SignInExpired),
            402 => return Err(HostedError::NotOnPlan),
            404 | 501 | 503 => return Err(HostedError::NoHost),
            other => return Err(HostedError::Status(other)),
        }
        let body: Value = resp.json().map_err(|_| HostedError::BadAnswer)?;
        let pass: Pass = serde_json::from_value(body).map_err(|_| HostedError::BadAnswer)?;
        if pass.url.is_empty() || pass.pass.is_empty() {
            return Err(HostedError::BadAnswer);
        }
        Ok(pass)
    }

    fn forget_pass(&self) {
        self.inner.cache.lock().unwrap_or_else(|e| e.into_inner()).pass = None;
    }

    /// A wake once a minute; otherwise a request only to open a connection
    /// when none is likely open; otherwise nothing. Claims the host, so key
    /// presses close together send one request between them.
    fn warm_up(&self, now: Instant) -> WarmUp {
        let mut cache = self.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
        let within = |then: Option<Instant>, span: Duration| then.is_some_and(|t| now.saturating_duration_since(t) < span);
        if !within(cache.woken, WAKE_EVERY) {
            cache.woken = Some(now);
            cache.host_seen = Some(now);
            return WarmUp::Wake;
        }
        if within(cache.host_seen, CONNECTION_WARM_FOR) {
            return WarmUp::Nothing;
        }
        cache.host_seen = Some(now);
        WarmUp::Reconnect
    }

    /// The speech host answered, so a connection to it is open.
    fn saw_host(&self) {
        self.inner.cache.lock().unwrap_or_else(|e| e.into_inner()).host_seen = Some(Instant::now());
    }

    /// Whether a request went on a pooled connection, given the count of
    /// connections opened before it. For the debug log only.
    fn connection_note(&self, opened_before: u64) -> String {
        let connects = &self.inner.connects;
        if connects.opened.load(Ordering::Relaxed) == opened_before {
            "a reused connection".into()
        } else {
            format!("a new connection (connect {} ms)", connects.last_us.load(Ordering::Relaxed) / 1000)
        }
    }
}

/// The server's root with any `/v1` or trailing slash taken off.
fn server_root(url: &str) -> &str {
    let url = url.trim().trim_end_matches('/');
    url.strip_suffix("/v1").unwrap_or(url)
}

fn transport(e: &reqwest::Error) -> HostedError {
    if e.is_timeout() {
        HostedError::Timeout
    } else {
        HostedError::Offline
    }
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn now_ns() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

/// 16 kHz mono 16-bit PCM WAV.
pub fn wav(audio: &[f32]) -> Vec<u8> {
    let data_len = (audio.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&pcm16(audio));
    out
}

/// Samples as signed 16-bit little-endian PCM: a WAV's data, and what a
/// stream sends.
pub fn pcm16(audio: &[f32]) -> Vec<u8> {
    audio.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes()).collect()
}

fn multipart(boundary: &str, wav: &[u8], context: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(wav.len() + context.len() + 400);
    out.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(wav);
    out.extend_from_slice(
        format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"context\"\r\n\r\n{context}\r\n--{boundary}--\r\n").as_bytes(),
    );
    out
}

#[cfg(test)]
pub(crate) mod testing {
    //! A stand-in for the FnSpeak server and the speech host on one port,
    //! including the host's websocket at `/v1/dictate/stream`.

    use serde_json::Value;
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tungstenite::protocol::Role;
    use tungstenite::{Message, WebSocket};

    pub const STREAM_PATH: &str = "/v1/dictate/stream";

    /// How the stand-in's stream route behaves, per the stream protocol.
    #[derive(Clone, Debug)]
    pub enum Play {
        /// After the end frame, send these text frames (pings first, the
        /// answer or error last) and close.
        Answer(Vec<String>),
        /// Refuse the upgrade with this HTTP status.
        Refuse(u16),
        /// Send this frame as soon as the socket is open, then close.
        Early(String),
        /// Drop the connection once this many bytes of audio have come.
        DropAfter(usize),
        /// Take everything and never answer.
        Hang,
        /// Wait this many milliseconds before the upgrade, then take
        /// everything and never answer.
        SlowUpgrade(u64),
    }

    /// What one stream brought the stand-in.
    #[derive(Clone, Debug, Default)]
    pub struct Streamed {
        pub headers: String,
        pub audio: Vec<u8>,
        /// The end frame's `context`.
        pub end: Option<Value>,
        pub cancelled: bool,
        /// Every text frame from the client, in order.
        pub texts: Vec<Value>,
        /// How much audio had come when the early `{"context":…}` frame did.
        pub audio_before_context: Option<usize>,
    }

    type Streams = Arc<Mutex<Vec<Streamed>>>;

    #[derive(Clone, Debug)]
    pub struct Seen {
        pub method: String,
        pub path: String,
        pub headers: String,
        pub body: Vec<u8>,
    }

    /// Each path's queue of (status, body) answers.
    type Routes = Arc<Mutex<Vec<(String, VecDeque<(u16, String)>)>>>;

    /// Answers by path: each path has a queue of (status, body); the last
    /// one repeats. A body of `"HANG"` waits longer than any test timeout.
    pub struct StandIn {
        pub url: String,
        pub seen: Arc<Mutex<Vec<Seen>>>,
        routes: Routes,
        accepted: Arc<AtomicUsize>,
        play: Arc<Mutex<Option<Play>>>,
        streams: Streams,
    }

    impl StandIn {
        /// One request per connection, closed after each answer.
        pub fn start() -> StandIn {
            Self::serve(false)
        }

        /// Connections stay open for more requests, as a real host's do.
        pub fn start_keep_alive() -> StandIn {
            Self::serve(true)
        }

        fn serve(keep_alive: bool) -> StandIn {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let seen = Arc::new(Mutex::new(Vec::new()));
            let routes: Routes = Arc::new(Mutex::new(Vec::new()));
            let accepted = Arc::new(AtomicUsize::new(0));
            let play: Arc<Mutex<Option<Play>>> = Arc::default();
            let streams: Streams = Arc::default();
            let (s, r, a, pl, st) = (seen.clone(), routes.clone(), accepted.clone(), play.clone(), streams.clone());
            let close = if keep_alive { "" } else { "connection: close\r\n" };
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    a.fetch_add(1, Ordering::SeqCst);
                    let (s, r, pl, st) = (s.clone(), r.clone(), pl.clone(), st.clone());
                    std::thread::spawn(move || {
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        loop {
                            let mut first = String::new();
                            if reader.read_line(&mut first).is_err() || first.is_empty() {
                                return;
                            }
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("").to_string();
                            let path = parts.next().unwrap_or("").to_string();
                            let mut headers = String::new();
                            let mut length = 0;
                            loop {
                                let mut line = String::new();
                                reader.read_line(&mut line).unwrap();
                                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                                    length = v.trim().parse().unwrap();
                                }
                                if line == "\r\n" || line.is_empty() {
                                    break;
                                }
                                headers.push_str(&line);
                            }
                            let mut body = vec![0; length];
                            reader.read_exact(&mut body).unwrap();
                            s.lock().unwrap().push(Seen { method, path: path.clone(), headers: headers.clone(), body });
                            let play = if path == STREAM_PATH { pl.lock().unwrap().clone() } else { None };
                            match play {
                                Some(Play::Refuse(status)) => {
                                    let _ = write!(stream, "HTTP/1.1 {status} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}");
                                    return;
                                }
                                Some(play) => {
                                    let leftover = reader.buffer().to_vec();
                                    return serve_stream(stream, leftover, headers, play, &st);
                                }
                                None => {}
                            }
                            let answer = {
                                let mut routes = r.lock().unwrap();
                                routes.iter_mut().find(|(p, _)| *p == path).map(|(_, q)| {
                                    if q.len() > 1 {
                                        q.pop_front().unwrap()
                                    } else {
                                        q[0].clone()
                                    }
                                })
                            };
                            let (status, body) = answer.unwrap_or((404, r#"{"error":{"code":"not_found"}}"#.into()));
                            if body == "HANG" {
                                std::thread::sleep(Duration::from_secs(5));
                                return;
                            }
                            // "SLOW:<ms>:<body>" answers <body> that late.
                            let body = match body.strip_prefix("SLOW:").and_then(|b| b.split_once(':')) {
                                Some((ms, rest)) => {
                                    std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
                                    rest.to_string()
                                }
                                None => body,
                            };
                            let reply = format!(
                                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{close}\r\n{body}",
                                body.len()
                            );
                            if stream.write_all(reply.as_bytes()).is_err() || !keep_alive {
                                return;
                            }
                        }
                    });
                }
            });
            StandIn { url, seen, routes, accepted, play, streams }
        }

        /// Serve the stream route this way from now on.
        pub fn stream_route(&self, play: Play) {
            *self.play.lock().unwrap() = Some(play);
        }

        /// Every stream so far, in the order they opened.
        pub fn streams(&self) -> Vec<Streamed> {
            self.streams.lock().unwrap().clone()
        }

        /// Wait up to three seconds for `done` to hold for the streams.
        pub fn wait_for_streams(&self, done: impl Fn(&[Streamed]) -> bool) -> Vec<Streamed> {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let streams = self.streams();
                if done(&streams) || Instant::now() > deadline {
                    return streams;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// [`pass_body`](Self::pass_body) for a host that takes streams.
        pub fn streaming_pass_body(&self, pass: &str) -> String {
            self.pass_body(pass).replacen('{', r#"{"stream":true,"#, 1)
        }

        /// TCP connections accepted so far.
        pub fn connections(&self) -> usize {
            self.accepted.load(Ordering::SeqCst)
        }

        pub fn route(&self, path: &str, answers: &[(u16, &str)]) {
            let mut routes = self.routes.lock().unwrap();
            routes.retain(|(p, _)| p != path);
            routes.push((path.into(), answers.iter().map(|(s, b)| (*s, b.to_string())).collect()));
        }

        /// A pass pointing back at this stand-in, good for ten minutes.
        pub fn pass_body(&self, pass: &str) -> String {
            let expires = super::now_ms() + 600_000;
            format!(r#"{{"url":"{}","pass":"{pass}","expires_at":{expires},"cleanup":true}}"#, self.url)
        }

        pub fn hits(&self, path: &str) -> usize {
            self.seen.lock().unwrap().iter().filter(|s| s.path == path).count()
        }

        pub fn requests(&self, path: &str) -> Vec<Seen> {
            self.seen.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect()
        }
    }

    /// The host's side of one stream, after the upgrade request was read.
    fn serve_stream(mut stream: TcpStream, leftover: Vec<u8>, headers: String, play: Play, streams: &Streams) {
        let key = headers
            .lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim()))
            .unwrap_or("");
        if let Play::SlowUpgrade(ms) = play {
            std::thread::sleep(Duration::from_millis(ms));
        }
        let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
        let upgrade = format!(
            "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {accept}\r\n\r\n"
        );
        if stream.write_all(upgrade.as_bytes()).is_err() {
            return;
        }
        let mut ws = WebSocket::from_partially_read(stream, leftover, Role::Server, None);
        let index = {
            let mut streams = streams.lock().unwrap();
            streams.push(Streamed { headers, ..Default::default() });
            streams.len() - 1
        };
        let update = |f: &dyn Fn(&mut Streamed)| f(&mut streams.lock().unwrap()[index]);
        // Reads until the client goes, so its close is answered.
        let close = |ws: &mut WebSocket<TcpStream>| {
            let _ = ws.close(None);
            while ws.read().is_ok() {}
        };
        if let Play::Early(frame) = &play {
            let _ = ws.send(Message::text(frame.clone()));
            return close(&mut ws);
        }
        loop {
            match ws.read() {
                Ok(Message::Binary(pcm)) => {
                    update(&|s| s.audio.extend_from_slice(&pcm));
                    if let Play::DropAfter(bytes) = play {
                        if streams.lock().unwrap()[index].audio.len() >= bytes {
                            let _ = ws.get_ref().shutdown(Shutdown::Both);
                            return;
                        }
                    }
                }
                Ok(Message::Text(text)) => {
                    let frame: Value = serde_json::from_str(&text).unwrap_or_default();
                    update(&|s| s.texts.push(frame.clone()));
                    if frame.get("context").is_some() && frame.get("end").is_none() {
                        update(&|s| {
                            s.audio_before_context.get_or_insert(s.audio.len());
                        });
                    }
                    if frame["cancel"] == true {
                        update(&|s| s.cancelled = true);
                        return close(&mut ws);
                    }
                    if frame["end"] == true {
                        update(&|s| s.end = Some(frame["context"].clone()));
                        match &play {
                            Play::Answer(frames) => {
                                for f in frames {
                                    let _ = ws.send(Message::text(f.clone()));
                                }
                                return close(&mut ws);
                            }
                            _ => {
                                std::thread::sleep(Duration::from_secs(5));
                                return;
                            }
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::StandIn;
    use super::*;

    const ANSWER: &str = r#"{"text":"Hello there.","raw":"hello there","cleaned":true}"#;

    fn client(host: &StandIn) -> HostedSpeech {
        HostedSpeech::new(HostedConfig { server_url: format!("{}/v1/", host.url), token: "fst_test".into(), client: "mac".into() })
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

    #[test]
    fn dictates_with_a_pass_and_caches_it() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p1"))]);
        host.route("/v1/dictate", &[(200, ANSWER)]);
        let c = client(&host);

        let answer = c.dictate(&speech(), &request()).unwrap();
        assert_eq!(answer, HostedAnswer { text: "Hello there.".into(), raw: "hello there".into(), cleaned: true });
        c.dictate(&speech(), &request()).unwrap();
        assert_eq!(host.hits("/v1/dictate/pass"), 1, "the pass is reused");

        let pass_req = &host.requests("/v1/dictate/pass")[0];
        assert_eq!(pass_req.method, "POST");
        let headers = pass_req.headers.to_ascii_lowercase();
        assert!(headers.contains("authorization: bearer fst_test"));
        assert!(headers.contains("x-fnspeak-client: mac"));

        let sent = &host.requests("/v1/dictate")[0];
        assert!(sent.headers.to_ascii_lowercase().contains("authorization: bearer p1"));
        assert!(sent.headers.to_ascii_lowercase().contains("multipart/form-data; boundary=fnspeak-"));
        let body = String::from_utf8_lossy(&sent.body);
        assert!(body.contains("name=\"audio\"; filename=\"audio.wav\""));
        assert!(body.contains("RIFF"));
        let ctx_start = body.find("name=\"context\"\r\n\r\n").unwrap() + "name=\"context\"\r\n\r\n".len();
        let ctx_end = ctx_start + body[ctx_start..].find("\r\n").unwrap();
        let ctx: Value = serde_json::from_str(&body[ctx_start..ctx_end]).unwrap();
        assert_eq!(ctx["app_name"], "Mail");
        assert_eq!(ctx["text_before"], "Dear Sam,");
        assert_eq!(ctx["style"], "prose");
        assert_eq!(ctx["vocabulary"], json!(["Corvane"]));
        assert_eq!(ctx["language"], "en", "cleanup is only tested on English");
        assert_eq!(ctx["app_id"], "com.apple.mail", "the server picks the app's family by it");
        assert!(ctx.get("url").is_none() && ctx.get("window_title").is_none(), "nothing of a page no family needs");
    }

    #[test]
    fn the_request_carries_the_app_and_only_what_a_family_needs_of_the_page() {
        let code = DictationContext {
            app_id: "com.microsoft.VSCode".into(),
            app_name: "Code".into(),
            window_title: "secret.rs — acme-payroll".into(),
            ..Default::default()
        };
        let sent: Value = serde_json::from_str(&HostedRequest::new(&code, &[]).json()).unwrap();
        assert_eq!(sent["app_id"], "com.microsoft.VSCode");
        assert_eq!(sent["app_name"], "Code");
        assert!(sent.get("window_title").is_none() && sent.get("url").is_none(), "{sent}");

        let agent = DictationContext {
            app_id: "com.mitchellh.ghostty".into(),
            window_title: "✳ Rotate the prod keys".into(),
            ..Default::default()
        };
        let sent: Value = serde_json::from_str(&HostedRequest::new(&agent, &[]).json()).unwrap();
        assert_eq!(sent["window_title"], "✳");

        let page = DictationContext {
            app_id: "com.google.Chrome".into(),
            window_title: "Plan - Google Docs - Google Chrome".into(),
            url: Some("https://docs.google.com/document/d/abc/edit?usp=sharing".into()),
            ..Default::default()
        };
        let sent: Value = serde_json::from_str(&HostedRequest::new(&page, &[]).json()).unwrap();
        assert_eq!(sent["url"], "https://docs.google.com/document");
        assert!(sent.get("window_title").is_none());

        // An app the Mac can't name sends no id at all, as before.
        assert!(serde_json::from_str::<Value>(&HostedRequest::default().json()).unwrap().get("app_id").is_none());
    }

    #[test]
    fn a_refused_pass_is_replaced_once() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("old")), (200, &host.pass_body("new"))]);
        host.route("/v1/dictate", &[(401, r#"{"error":{}}"#), (200, ANSWER)]);
        let c = client(&host);
        assert_eq!(c.dictate(&speech(), &request()).unwrap().text, "Hello there.");
        assert_eq!(host.hits("/v1/dictate/pass"), 2);
        let dictations = host.requests("/v1/dictate");
        assert!(dictations[1].headers.to_ascii_lowercase().contains("bearer new"));
    }

    #[test]
    fn refused_twice_gives_up() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(401, "{}")]);
        assert_eq!(client(&host).dictate(&speech(), &request()), Err(HostedError::PassRefused));
        assert_eq!(host.hits("/v1/dictate"), 2);
    }

    #[test]
    fn a_plan_without_dictation_is_remembered() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(402, r#"{"error":{"code":"payment_required"}}"#)]);
        let c = client(&host);
        assert_eq!(c.dictate(&speech(), &request()), Err(HostedError::NotOnPlan));
        assert_eq!(c.dictate(&speech(), &request()), Err(HostedError::NotOnPlan));
        assert_eq!(host.hits("/v1/dictate/pass"), 1, "not asked again straight away");
        assert_eq!(host.hits("/v1/dictate"), 0);
    }

    #[test]
    fn no_speech_host_and_bad_sign_in() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(503, "{}")]);
        assert_eq!(client(&host).dictate(&speech(), &request()), Err(HostedError::NoHost));
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(401, "{}")]);
        assert_eq!(client(&host).dictate(&speech(), &request()), Err(HostedError::SignInExpired));
    }

    #[test]
    fn a_host_error_drops_the_pass_and_is_not_remembered() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(502, r#"{"error":{}}"#), (200, ANSWER)]);
        let c = client(&host);
        assert_eq!(c.dictate(&speech(), &request()), Err(HostedError::Status(502)));
        assert!(c.dictate(&speech(), &request()).is_ok());
        assert_eq!(host.hits("/v1/dictate/pass"), 2, "a fresh pass after a failure");
    }

    #[test]
    fn a_hanging_host_times_out() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(200, "HANG")]);
        let started = Instant::now();
        assert_eq!(client(&host).dictate(&speech(), &request()), Err(HostedError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_network_lost_during_an_upload_ends_it_at_once() {
        static DOWN: AtomicBool = AtomicBool::new(false);
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(200, "HANG")]);
        let c = client(&host).with_network_flag(&DOWN);
        let lose = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            DOWN.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        assert_eq!(c.dictate(&speech(), &request()), Err(HostedError::Offline));
        lose.join().unwrap();
        // Otherwise it waits out the 800 ms test timeout and more.
        assert!(started.elapsed() < Duration::from_millis(600), "took {:?}", started.elapsed());
        assert_eq!(c.last_failure(), Some(HostedError::Offline));
    }

    #[test]
    fn an_upload_given_up_on_is_never_sent_later() {
        static DOWN: AtomicBool = AtomicBool::new(false);
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &format!("SLOW:300:{}", host.pass_body("p")))]);
        host.route("/v1/dictate", &[(200, ANSWER)]);
        let c = client(&host).with_network_flag(&DOWN);
        let lose = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            DOWN.store(true, Ordering::SeqCst);
        });
        assert_eq!(c.dictate(&speech(), &request()), Err(HostedError::Offline));
        lose.join().unwrap();
        // The pass comes after the caller left: the clip stays here.
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(host.hits("/v1/dictate"), 0);
    }

    #[test]
    fn no_server_is_offline() {
        let c =
            HostedSpeech::new(HostedConfig { server_url: "http://127.0.0.1:9".into(), token: "t".into(), client: "mac".into() }).unwrap();
        assert_eq!(c.dictate(&speech(), &request()), Err(HostedError::Offline));
    }

    #[test]
    fn the_last_failure_is_kept_until_a_dictation_goes_through() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(502, r#"{"error":{}}"#), (200, ANSWER)]);
        let c = client(&host);
        assert_eq!(c.last_failure(), None);
        assert!(c.dictate(&speech(), &request()).is_err());
        assert_eq!(c.last_failure(), Some(HostedError::Status(502)));
        assert!(c.dictate(&speech(), &request()).is_ok());
        assert_eq!(c.last_failure(), None);

        let offline =
            HostedSpeech::new(HostedConfig { server_url: "http://127.0.0.1:9".into(), token: "t".into(), client: "mac".into() }).unwrap();
        assert!(offline.dictate(&speech(), &request()).is_err());
        assert_eq!(offline.last_failure().map(|e| e.code()), Some("offline"));
    }

    #[test]
    fn signed_out_has_no_client() {
        assert!(matches!(
            HostedSpeech::new(HostedConfig { server_url: "http://x".into(), token: " ".into(), client: "mac".into() }),
            Err(HostedError::SignedOut)
        ));
    }

    #[test]
    fn a_garbled_answer_is_an_error() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/v1/dictate", &[(200, "<html>")]);
        assert_eq!(client(&host).dictate(&speech(), &request()), Err(HostedError::BadAnswer));
    }

    #[test]
    fn wake_fetches_a_pass_and_wakes_once_a_minute() {
        let host = StandIn::start();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/wake", &[(200, r#"{"ok":true}"#)]);
        host.route("/v1/dictate", &[(200, ANSWER)]);
        let c = client(&host);
        c.wake();
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.hits("/wake") == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.hits("/wake"), 1);
        c.wake();
        c.dictate(&speech(), &request()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(host.hits("/wake"), 1, "not again within the minute");
        assert_eq!(host.hits("/v1/dictate/pass"), 1, "the wake's pass is used for the dictation");
    }

    #[test]
    fn the_upload_goes_on_the_connection_the_wake_opened() {
        let host = StandIn::start_keep_alive();
        host.route("/v1/dictate/pass", &[(200, &host.pass_body("p"))]);
        host.route("/wake", &[(200, r#"{"ok":true}"#)]);
        host.route("/v1/dictate", &[(200, ANSWER)]);
        let c = client(&host);
        c.wake();
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.hits("/wake") == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Time for the wake's answer to be read and its connection pooled;
        // a real release comes seconds after the key press.
        std::thread::sleep(Duration::from_millis(100));
        let opened = c.inner.connects.opened.load(Ordering::Relaxed);
        c.dictate(&speech(), &request()).unwrap();
        assert_eq!(c.connection_note(opened), "a reused connection");
        assert_eq!(c.inner.connects.opened.load(Ordering::Relaxed), 1, "pass, wake and upload share one connection");
        assert_eq!(host.connections(), 1);
    }

    #[test]
    fn recording_start_sends_one_request_and_none_while_a_connection_is_open() {
        let host = StandIn::start();
        let c = client(&host);
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        assert_eq!(c.warm_up(t), WarmUp::Wake);
        assert_eq!(c.warm_up(at(5)), WarmUp::Nothing, "the wake's connection is still open");
        c.inner.cache.lock().unwrap().host_seen = Some(at(20)); // an upload answered
        assert_eq!(c.warm_up(at(40)), WarmUp::Nothing);
        assert_eq!(c.warm_up(at(55)), WarmUp::Reconnect, "idle long enough to have been closed");
        assert_eq!(c.warm_up(at(58)), WarmUp::Nothing, "one request between presses close together");
        assert_eq!(c.warm_up(at(61)), WarmUp::Wake);
    }

    /// Prints how long an upload takes on a new connection and on a pooled
    /// one, against a stand-in on this machine. Run with
    /// `cargo test -p fnspeak-core warm_and_cold -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn warm_and_cold_upload_times() {
        let host = StandIn::start_keep_alive();
        host.route("/v1/dictate", &[(200, ANSWER)]);
        let pass: Pass = serde_json::from_str(&host.pass_body("p")).unwrap();
        let audio = speech().repeat(10);
        let body = multipart("b", &wav(&audio), &request().json());
        let (mut cold, mut warm) = (Vec::new(), Vec::new());
        for _ in 0..20 {
            let c = client(&host);
            for times in [&mut cold, &mut warm] {
                let started = Instant::now();
                c.send(&pass, "b", &body, Duration::from_secs(5)).unwrap();
                times.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let median = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.total_cmp(b));
            v[v.len() / 2]
        };
        println!("loopback upload of 10 s: cold median {:.2} ms, warm median {:.2} ms", median(&mut cold), median(&mut warm));
        assert_eq!(host.connections(), 20);
    }

    #[test]
    fn request_trims_context_for_the_host() {
        let ctx = DictationContext {
            app_id: "com.apple.mail".into(),
            app_name: "Mail".into(),
            text_before: "é".repeat(3000),
            ..Default::default()
        };
        let terms: Vec<String> = (0..60).map(|i| format!("term{i}")).collect();
        let r = HostedRequest::new(&ctx, &terms);
        assert_eq!(r.text_before.chars().count(), TEXT_BEFORE_CHARS);
        assert_eq!(r.vocabulary.len(), VOCABULARY_TERMS);
        assert_eq!(r.style, ctx.style().instructions());
        assert!(!HostedRequest::default().json().contains("vocabulary"));
        let bare: Value = serde_json::from_str(&HostedRequest::default().json()).unwrap();
        assert_eq!(bare["language"], "en", "even with nothing else to say");
    }

    #[test]
    fn wav_header_is_16k_mono_pcm16() {
        let w = wav(&[0.0, 1.0, -1.0]);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(i16::from_le_bytes(w[46..48].try_into().unwrap()), i16::MAX);
    }

    #[test]
    fn server_root_drops_v1() {
        assert_eq!(server_root("https://x.test/v1/"), "https://x.test");
        assert_eq!(server_root("https://x.test"), "https://x.test");
    }
}
