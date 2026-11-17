// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The network half of the phone link, after PhoneLinkListener.swift: a TCP
//! listener whose connections each carry one TLS-PSK request. It knows
//! nothing about the engine; `handle` answers each request.

use super::protocol::{self, Request};
use super::tls;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Event {
    Listening(u16),
    Failed(String),
}

/// Answers a request, once, from any thread.
pub type Respond = Box<dyn FnOnce(Value) + Send>;
pub type Handler = Arc<dyn Fn(Request, Respond) + Send + Sync>;

/// A test copy run with FNSPEAK_LINK_LOOPBACK set listens on this PC alone
/// (and so never brings up Windows Firewall's prompt).
pub fn loopback_only() -> bool {
    std::env::var_os("FNSPEAK_LINK_LOOPBACK").is_some_and(|v| !v.is_empty())
}

pub struct Listener {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    /// Listen with `key`. `on_event` hears where, or why it couldn't.
    pub fn start(key: [u8; protocol::KEY_BYTES], on_event: impl Fn(Event) + Send + 'static, handle: Handler) -> Listener {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let spawned = std::thread::Builder::new().name("phone-link".into()).spawn(move || run(key, stopping, on_event, handle));
        if let Err(e) = &spawned {
            log::error!("Couldn't start the phone link: {e}");
        }
        Listener { stop, thread: spawned.ok() }
    }

    /// Stop taking connections, and wait (a tenth of a second at most) for
    /// the port to be let go, so listening again gets the same one.
    /// Connections already taken are still answered.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

fn bind() -> std::io::Result<TcpListener> {
    let address = if loopback_only() { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
    match TcpListener::bind((address, protocol::DEFAULT_PORT)) {
        Ok(listener) => Ok(listener),
        Err(e) => {
            // Something else has the usual port: take any free one. The
            // pairing code carries the port, so the phone follows.
            log::info!("Phone link: port {} is taken ({e}), using another", protocol::DEFAULT_PORT);
            TcpListener::bind((address, 0))
        }
    }
}

fn run(key: [u8; protocol::KEY_BYTES], stop: Arc<AtomicBool>, on_event: impl Fn(Event), handle: Handler) {
    let listener = match bind().and_then(|l| l.set_nonblocking(true).map(|_| l)) {
        Ok(l) => l,
        Err(e) => {
            log::error!("Phone link couldn't listen: {e}");
            return on_event(Event::Failed(format!("Couldn't open a port for your iPhone ({e}).")));
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    log::info!("Phone link listening on port {port}");
    on_event(Event::Listening(port));
    let active = Arc::new(AtomicUsize::new(0));
    let mut failures = 0;
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                failures = 0;
                let now = active.load(Ordering::Relaxed);
                if now >= protocol::MAX_CONNECTIONS * 2 {
                    continue;
                }
                let full = now >= protocol::MAX_CONNECTIONS;
                active.fetch_add(1, Ordering::Relaxed);
                let active = active.clone();
                let handle = handle.clone();
                let spawned = std::thread::Builder::new().name("phone-link-connection".into()).spawn(move || {
                    serve(stream, &key, full, &handle);
                    active.fetch_sub(1, Ordering::Relaxed);
                });
                if spawned.is_err() {
                    log::error!("Phone link: couldn't take a connection");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e)
                if e.kind() == std::io::ErrorKind::Interrupted
                    || e.kind() == std::io::ErrorKind::ConnectionReset
                    || e.kind() == std::io::ErrorKind::ConnectionAborted => {}
            Err(e) => {
                failures += 1;
                if failures < 20 {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                log::error!("Phone link stopped: {e}");
                return on_event(Event::Failed(format!("The link stopped ({e}). Turn it off and on to try again.")));
            }
        }
    }
}

/// One connection: the handshake, one request, the answer, then close.
fn serve(stream: TcpStream, key: &[u8], full: bool, handle: &Handler) {
    let idle = Some(Duration::from_secs(protocol::IDLE_TIMEOUT_SECS));
    let setup = stream
        .set_nonblocking(false)
        .and_then(|_| stream.set_read_timeout(idle))
        .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(30))));
    if setup.is_err() {
        return;
    }
    let _ = stream.set_nodelay(true);
    let mut session = match tls::accept(stream, key, protocol::PSK_IDENTITY.as_bytes()) {
        Ok(session) => session,
        Err(e) => {
            // Most often a phone with an old key, after Reset Pairing.
            log::debug!("Phone link connection failed: {e}");
            return;
        }
    };
    let reply = if full {
        protocol::failure(protocol::BUSY)
    } else {
        match protocol::read_request(&mut session) {
            Ok(Ok(request)) => {
                // Reading is done; the answer can take as long as the engine needs.
                let _ = session.get_ref().set_read_timeout(None);
                let (tx, rx) = std::sync::mpsc::channel();
                handle(
                    request,
                    Box::new(move |reply| {
                        let _ = tx.send(reply);
                    }),
                );
                rx.recv().unwrap_or_else(|_| protocol::failure(protocol::SHUTTING_DOWN))
            }
            Ok(Err(problem)) => protocol::failure(problem),
            Err(e) => {
                log::debug!("Phone link: closing a connection that went quiet or hung up ({e})");
                return;
            }
        }
    };
    finish(&mut session, &reply);
}

/// Send the answer and close our side. An early answer (busy, a bad header)
/// can leave part of the request unread, and closing on unread data resets
/// the connection, which can lose the answer before the phone reads it. So
/// read and drop whatever is left until the phone hangs up, for a few
/// seconds at most, as the Mac does.
fn finish(session: &mut tls::Session<TcpStream>, reply: &Value) {
    if session.write_all(&protocol::frame(reply)).and_then(|_| session.close()).is_err() {
        return;
    }
    let stream = session.get_ref();
    let _ = stream.shutdown(Shutdown::Write);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut sink = [0u8; 16 * 1024];
    let mut raw = stream;
    while Instant::now() < deadline {
        let _ = raw.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(10))));
        match raw.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}
