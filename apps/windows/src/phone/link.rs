// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The tray's side of the phone link, after PhoneLink.swift: the setting,
//! the pairing key, and the listener and its announcement. Requests are
//! handed to the tray on its own thread, which answers them with the engine.

use super::bonjour::{self, Advert};
use super::listener::{self, Event, Listener, Respond};
use super::protocol::{self, Request};
use crate::{ipc, secret};
use std::sync::Arc;

/// Where the pairing key is kept, encrypted like the API keys. A test copy
/// with its own data folder has its own Keys folder, so its own key.
pub const KEY_ACCOUNT: &str = "phone-link-key";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Off,
    Starting,
    Listening(u16),
    Failed(String),
}

/// What the listener's threads hand the tray.
pub enum Notice {
    /// From the listener started `generation`-th; an older one's are ignored.
    Event(u64, Event),
    Request(Request, Respond),
}

pub type Post = Arc<dyn Fn(Notice) + Send + Sync>;

pub struct PhoneLink {
    post: Post,
    generation: u64,
    listener: Option<Listener>,
    advert: Option<Advert>,
    pub state: State,
}

/// The 32-byte key, kept as base64url as the code shows it.
pub fn load_key() -> Option<[u8; protocol::KEY_BYTES]> {
    let stored = secret::read(KEY_ACCOUNT)?;
    protocol::from_base64url(&stored)?.try_into().ok()
}

fn create_key() -> Option<[u8; protocol::KEY_BYTES]> {
    if let Some(key) = load_key() {
        return Some(key);
    }
    let key: [u8; protocol::KEY_BYTES] = super::tls::random();
    if let Err(e) = secret::write(KEY_ACCOUNT, &protocol::base64url(&key)) {
        log::error!("Couldn't save the phone link's pairing key: {e}");
        return None;
    }
    // Read it back, so a key that wasn't kept isn't mistaken for a pairing.
    load_key().filter(|k| *k == key)
}

/// What the phone scans, while listening. Read by the window too, which
/// takes the port from status.json and the key from the Keys folder.
pub fn pairing_string(port: u16) -> Option<String> {
    let key = load_key()?;
    Some(protocol::pairing_string(&bonjour::computer_name(), &bonjour::local_host_name(), port, &key))
}

impl PhoneLink {
    pub fn new(post: Post) -> PhoneLink {
        PhoneLink { post, generation: 0, listener: None, advert: None, state: State::Off }
    }

    /// Follow the setting: start listening, or stop.
    pub fn set_enabled(&mut self, enabled: bool) {
        match (enabled, &self.state) {
            (true, State::Off | State::Failed(_)) => self.start(),
            (false, State::Off) => {}
            (false, _) => self.stop(),
            _ => {}
        }
    }

    /// A new key: every phone paired so far has to scan the new code.
    pub fn reset_pairing(&mut self, enabled: bool) {
        if let Err(e) = secret::write(KEY_ACCOUNT, "") {
            log::error!("Couldn't remove the phone link's pairing key: {e}");
        }
        log::info!("Phone link pairing reset");
        if enabled {
            self.start();
        }
    }

    fn start(&mut self) {
        self.stop();
        let Some(key) = create_key() else {
            self.state = State::Failed("Couldn't save the pairing key on this PC.".into());
            return;
        };
        self.state = State::Starting;
        self.generation += 1;
        let generation = self.generation;
        let events = self.post.clone();
        let requests = self.post.clone();
        self.listener = Some(Listener::start(
            key,
            move |event| events(Notice::Event(generation, event)),
            Arc::new(move |request, respond| requests(Notice::Request(request, respond))),
        ));
    }

    fn stop(&mut self) {
        if let Some(mut listener) = self.listener.take() {
            listener.stop();
        }
        self.advert = None;
        self.state = State::Off;
    }

    /// Stop listening without changing the setting, as FnSpeak quits.
    pub fn shutdown(&mut self) {
        self.stop();
    }

    /// The listener says where it's listening, or why it couldn't.
    pub fn event(&mut self, generation: u64, event: Event) {
        if generation != self.generation || self.listener.is_none() {
            return;
        }
        match event {
            Event::Listening(port) => {
                self.state = State::Listening(port);
                self.advert = Advert::start(&bonjour::computer_name(), port, listener::loopback_only());
            }
            Event::Failed(message) => {
                self.listener = None;
                self.advert = None;
                self.state = State::Failed(message);
            }
        }
    }

    pub fn status(&self) -> ipc::PhoneLinkStatus {
        let (state, port, message) = match &self.state {
            State::Off => ("off", None, None),
            State::Starting => ("starting", None, None),
            State::Listening(port) => ("listening", Some(*port), None),
            State::Failed(m) => ("failed", None, Some(m.clone())),
        };
        ipc::PhoneLinkStatus { state: state.into(), port, message }
    }
}
