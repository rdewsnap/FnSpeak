// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Lets the FnSpeak iPhone keyboard dictate through this PC: the phone
//! records, sends the audio here, and gets back text from the same pipeline
//! a dictation on the PC goes through. Off until the user turns it on. A
//! port of apps/mac/Sources/FnSpeak/PhoneLink, whose code is the protocol's
//! only specification (the iPhone app isn't in this repository).
//!
//! Protocol v1, as PhoneLink.swift and PhoneLinkListener.swift implement it:
//!
//! - TCP, TLS 1.2 only, cipher suite TLS_PSK_WITH_AES_128_GCM_SHA256 (0x00A8)
//!   only, keyed by the 32-byte pairing key under the PSK identity
//!   `fnspeak-link`. No certificates. (tls.rs)
//! - Port 47823, or any free port when that one is taken; the pairing code
//!   carries the port, so the phone follows.
//! - Advertised over DNS-SD as `_fnspeak-link._tcp`, instance name = the
//!   computer's name, no TXT keys. (bonjour.rs)
//! - One request per connection. The phone sends a 4-byte big-endian length
//!   (1 to 65 536), that many bytes of JSON header, then `audio_bytes` bytes
//!   of mono 16-bit little-endian PCM. The answer is a 4-byte big-endian
//!   length and JSON, then the PC closes its side (close_notify, FIN):
//!
//!       {"v":1,"type":"ping"}  ->  {"ok":true,"name":"…","version":"…"}
//!       {"v":1,"type":"dictate","audio_bytes":N,"sample_rate":16000,
//!        "encoding":"pcm_s16le","channels":1,"text_before":"…",
//!        "app_name":"iPhone"}  ->  {"ok":true,"text":"…","raw":"…"}
//!       anything that fails    ->  {"ok":false,"error":"…"}
//!
//!   `v` must be 1. `sample_rate` (default 16000) is one of 8000, 11025,
//!   12000, 16000, 22050, 24000, 32000, 44100, 48000; `encoding` defaults to
//!   pcm_s16le and `channels` to 1, and nothing else is taken. `audio_bytes`
//!   is even, over 0 and at most 32 MiB. `text_before` keeps its last 2000
//!   characters, `app_name` its first 100 (empty means "iPhone"). Under
//!   4800 samples at 16 kHz the answer is ok with empty text.
//! - A connection that sends nothing for 15 s is closed. Four are served at
//!   once; up to four more are answered "busy"; past eight they're dropped.
//!   After answering early, the PC reads and drops what's left of the
//!   request for up to 5 s, so the phone gets the answer before a reset.
//! - Pairing: `fnspeak://pair?name=…&host=….local&port=…&key=…`, shown as a
//!   QR code and as text, the key in unpadded base64url and the name and
//!   host percent-encoded. There's one key for every phone; Reset Pairing
//!   makes a new one, which unpairs them all. Nothing a phone sends is
//!   logged.
//!
//! The answer's "text" is what the PC would have inserted (snippets
//! expanded), "raw" what the speech model heard. The PC doesn't paste it
//! anywhere: the phone's keyboard types it, on the phone.

pub mod protocol;

#[cfg(windows)]
pub mod bonjour;
#[cfg(windows)]
pub mod link;
#[cfg(windows)]
pub mod listener;
#[cfg(windows)]
pub mod tls;
