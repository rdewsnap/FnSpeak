// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A TLS 1.2 server for exactly one cipher suite,
//! TLS_PSK_WITH_AES_128_GCM_SHA256 (RFC 4279, RFC 5487 over RFC 5246),
//! which is what the Mac's Network.framework listener is set to and so what
//! the iPhone app speaks. rustls has no pre-shared keys for TLS 1.2, and the
//! `openssl` crate's vendored build needs a native Perl this PC (and every
//! developer's) doesn't have, so the record layer and the handshake are
//! written out here; the cryptography is ring's, which the app already
//! carries for HTTPS.
//!
//! Deliberately small: no certificates, no session resumption, no
//! renegotiation, no other version or suite. When the client offers them,
//! the extended master secret (RFC 7627) is used and secure renegotiation's
//! empty extension (RFC 5746) is answered, as any current server does.
//!
//! The handshake, with no identity hint (so no ServerKeyExchange):
//!
//!     ClientHello          ->
//!                          <-  ServerHello, ServerHelloDone
//!     ClientKeyExchange (the PSK identity)
//!     ChangeCipherSpec, Finished  ->
//!                          <-  ChangeCipherSpec, Finished
//!     application data     <->

use ring::{aead, digest, hmac};
use std::io::{self, Read, Write};

/// TLS_PSK_WITH_AES_128_GCM_SHA256.
pub const CIPHER_SUITE: u16 = 0x00A8;
/// TLS_EMPTY_RENEGOTIATION_INFO_SCSV.
const RENEGOTIATION_SCSV: u16 = 0x00FF;
const EXT_EXTENDED_MASTER_SECRET: u16 = 0x0017;
const EXT_RENEGOTIATION_INFO: u16 = 0xFF01;
const TLS12: u16 = 0x0303;

const CHANGE_CIPHER_SPEC: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const APPLICATION_DATA: u8 = 23;

const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const SERVER_HELLO_DONE: u8 = 14;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;

/// Alert descriptions (RFC 5246 7.2, RFC 4279 2).
pub mod alert {
    pub const CLOSE_NOTIFY: u8 = 0;
    pub const UNEXPECTED_MESSAGE: u8 = 10;
    pub const BAD_RECORD_MAC: u8 = 20;
    pub const RECORD_OVERFLOW: u8 = 22;
    pub const HANDSHAKE_FAILURE: u8 = 40;
    pub const ILLEGAL_PARAMETER: u8 = 47;
    pub const DECODE_ERROR: u8 = 50;
    pub const DECRYPT_ERROR: u8 = 51;
    pub const PROTOCOL_VERSION: u8 = 70;
    pub const INTERNAL_ERROR: u8 = 80;
    pub const UNKNOWN_PSK_IDENTITY: u8 = 115;
}

const MAX_PLAINTEXT: usize = 1 << 14;
const MAX_CIPHERTEXT: usize = MAX_PLAINTEXT + 2048;
const EXPLICIT_NONCE: usize = 8;
const TAG: usize = 16;
/// No handshake message here comes near this; a bigger one is an attack or junk.
const MAX_HANDSHAKE: usize = 1 << 16;
const VERIFY_DATA: usize = 12;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The connection ended where a record would start.
    Eof,
    /// Something was wrong with what the peer sent; this alert went back.
    Fatal(u8, &'static str),
    /// The peer sent this fatal alert.
    Peer(u8),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Eof => write!(f, "the connection closed"),
            Error::Fatal(code, why) => write!(f, "{why} (alert {code})"),
            Error::Peer(code) => write!(f, "the other side sent alert {code}"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<Error> for io::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::Io(e) => e,
            Error::Eof => io::ErrorKind::UnexpectedEof.into(),
            other => io::Error::other(other.to_string()),
        }
    }
}

fn fatal<T>(code: u8, why: &'static str) -> Result<T, Error> {
    Err(Error::Fatal(code, why))
}

// ---- Key schedule ----

/// The TLS 1.2 PRF with SHA-256 (RFC 5246 5): P_SHA256(secret, label + seed).
pub fn prf(secret: &[u8], label: &[u8], seed: &[u8], out: &mut [u8]) {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let mut label_seed = Vec::with_capacity(label.len() + seed.len());
    label_seed.extend_from_slice(label);
    label_seed.extend_from_slice(seed);
    let mut a = hmac::sign(&key, &label_seed);
    let mut done = 0;
    while done < out.len() {
        let mut ctx = hmac::Context::with_key(&key);
        ctx.update(a.as_ref());
        ctx.update(&label_seed);
        let block = ctx.sign();
        let n = (out.len() - done).min(block.as_ref().len());
        out[done..done + n].copy_from_slice(&block.as_ref()[..n]);
        done += n;
        a = hmac::sign(&key, a.as_ref());
    }
}

/// RFC 4279 2: with no Diffie-Hellman the premaster secret is the key's
/// length, as many zeros, the length again, and the key.
fn premaster(psk: &[u8]) -> Vec<u8> {
    let n = (psk.len() as u16).to_be_bytes();
    let mut out = Vec::with_capacity(4 + 2 * psk.len());
    out.extend_from_slice(&n);
    out.extend(std::iter::repeat_n(0u8, psk.len()));
    out.extend_from_slice(&n);
    out.extend_from_slice(psk);
    out
}

/// The master secret: RFC 7627's from the handshake so far when both sides
/// agreed to it, otherwise RFC 5246's from the two randoms.
fn master_secret(psk: &[u8], ems: bool, session_hash: &[u8], client_random: &[u8; 32], server_random: &[u8; 32]) -> [u8; 48] {
    let mut master = [0u8; 48];
    if ems {
        prf(&premaster(psk), b"extended master secret", session_hash, &mut master);
    } else {
        let mut seed = client_random.to_vec();
        seed.extend_from_slice(server_random);
        prf(&premaster(psk), b"master secret", &seed, &mut master);
    }
    master
}

/// One direction's AES-128-GCM state. The nonce is the 4-byte implicit
/// salt from the key block and the record's 8-byte explicit part, which is
/// the sequence number (RFC 5288 3).
struct Direction {
    key: aead::LessSafeKey,
    salt: [u8; 4],
    seq: u64,
}

impl Direction {
    fn new(key: &[u8], salt: &[u8]) -> Direction {
        let unbound = aead::UnboundKey::new(&aead::AES_128_GCM, key).expect("a 16-byte AES key");
        Direction { key: aead::LessSafeKey::new(unbound), salt: salt.try_into().expect("a 4-byte salt"), seq: 0 }
    }

    fn nonce(&self, explicit: &[u8]) -> aead::Nonce {
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&self.salt);
        nonce[4..].copy_from_slice(explicit);
        aead::Nonce::assume_unique_for_key(nonce)
    }

    fn aad(&self, kind: u8, len: usize) -> [u8; 13] {
        let mut aad = [0u8; 13];
        aad[..8].copy_from_slice(&self.seq.to_be_bytes());
        aad[8] = kind;
        aad[9..11].copy_from_slice(&TLS12.to_be_bytes());
        aad[11..].copy_from_slice(&(len as u16).to_be_bytes());
        aad
    }
}

/// Both directions, from the master secret (RFC 5246 6.3).
fn key_block(master: &[u8; 48], client_random: &[u8; 32], server_random: &[u8; 32]) -> (Direction, Direction) {
    let mut seed = server_random.to_vec();
    seed.extend_from_slice(client_random);
    let mut block = [0u8; 40];
    prf(master, b"key expansion", &seed, &mut block);
    let client = Direction::new(&block[0..16], &block[32..36]);
    let server = Direction::new(&block[16..32], &block[36..40]);
    (client, server)
}

fn verify_data(master: &[u8; 48], label: &[u8], transcript: &digest::Context) -> [u8; VERIFY_DATA] {
    let mut out = [0u8; VERIFY_DATA];
    prf(master, label, transcript.clone().finish().as_ref(), &mut out);
    out
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn random<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom;
    let mut out = [0u8; N];
    ring::rand::SystemRandom::new().fill(&mut out).expect("the system's random number generator");
    out
}

// ---- Records ----

struct Records<S> {
    stream: S,
    read: Option<Direction>,
    write: Option<Direction>,
    /// Handshake bytes received but not yet taken as a message.
    handshake: Vec<u8>,
}

impl<S: Read + Write> Records<S> {
    fn new(stream: S) -> Self {
        Records { stream, read: None, write: None, handshake: Vec::new() }
    }

    /// The next record's type and plaintext.
    fn read_record(&mut self) -> Result<(u8, Vec<u8>), Error> {
        let mut header = [0u8; 5];
        let mut got = 0;
        while got < header.len() {
            match self.stream.read(&mut header[got..]) {
                Ok(0) if got == 0 => return Err(Error::Eof),
                Ok(0) => return Err(Error::Io(io::ErrorKind::UnexpectedEof.into())),
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Error::Io(e)),
            }
        }
        let kind = header[0];
        let len = u16::from_be_bytes([header[3], header[4]]) as usize;
        if header[1] != 3 {
            return fatal(alert::PROTOCOL_VERSION, "not a TLS record");
        }
        let limit = if self.read.is_some() { MAX_CIPHERTEXT } else { MAX_PLAINTEXT };
        if len > limit {
            return fatal(alert::RECORD_OVERFLOW, "a record over the limit");
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body)?;
        let Some(dir) = self.read.as_mut() else { return Ok((kind, body)) };
        if len < EXPLICIT_NONCE + TAG {
            return fatal(alert::BAD_RECORD_MAC, "a record too short to decrypt");
        }
        let nonce = dir.nonce(&body[..EXPLICIT_NONCE]);
        let aad = dir.aad(kind, len - EXPLICIT_NONCE - TAG);
        let plain_len = match dir.key.open_in_place(nonce, aead::Aad::from(aad), &mut body[EXPLICIT_NONCE..]) {
            Ok(plain) => plain.len(),
            // Most often a phone with an old key, after Reset Pairing.
            Err(_) => return fatal(alert::BAD_RECORD_MAC, "a record that didn't decrypt"),
        };
        dir.seq += 1;
        body.drain(..EXPLICIT_NONCE);
        body.truncate(plain_len);
        if plain_len > MAX_PLAINTEXT {
            return fatal(alert::RECORD_OVERFLOW, "a decrypted record over the limit");
        }
        Ok((kind, body))
    }

    fn write_record(&mut self, kind: u8, data: &[u8]) -> Result<(), Error> {
        let mut out = Vec::with_capacity(5 + EXPLICIT_NONCE + data.len() + TAG);
        out.push(kind);
        out.extend_from_slice(&TLS12.to_be_bytes());
        match self.write.as_mut() {
            None => {
                out.extend_from_slice(&(data.len() as u16).to_be_bytes());
                out.extend_from_slice(data);
            }
            Some(dir) => {
                out.extend_from_slice(&((EXPLICIT_NONCE + data.len() + TAG) as u16).to_be_bytes());
                let explicit = dir.seq.to_be_bytes();
                out.extend_from_slice(&explicit);
                let start = out.len();
                out.extend_from_slice(data);
                let nonce = dir.nonce(&explicit);
                let aad = dir.aad(kind, data.len());
                let tag = dir
                    .key
                    .seal_in_place_separate_tag(nonce, aead::Aad::from(aad), &mut out[start..])
                    .map_err(|_| Error::Fatal(alert::INTERNAL_ERROR, "couldn't encrypt"))?;
                out.extend_from_slice(tag.as_ref());
                dir.seq += 1;
            }
        }
        self.stream.write_all(&out)?;
        Ok(())
    }

    /// Tell the peer why, as well as possible; the connection is over anyway.
    fn send_alert(&mut self, level: u8, code: u8) {
        let _ = self.write_record(ALERT, &[level, code]);
        let _ = self.stream.flush();
    }

    /// The next handshake message: its type, body and the whole message as
    /// sent, for the transcript. Messages can span records, or share one.
    fn handshake_message(&mut self) -> Result<(u8, Vec<u8>, Vec<u8>), Error> {
        loop {
            if self.handshake.len() >= 4 {
                let len = u32::from_be_bytes([0, self.handshake[1], self.handshake[2], self.handshake[3]]) as usize;
                if len > MAX_HANDSHAKE {
                    return fatal(alert::DECODE_ERROR, "a handshake message over the limit");
                }
                if self.handshake.len() >= 4 + len {
                    let whole: Vec<u8> = self.handshake.drain(..4 + len).collect();
                    return Ok((whole[0], whole[4..].to_vec(), whole));
                }
            }
            match self.read_record()? {
                (HANDSHAKE, data) if !data.is_empty() => self.handshake.extend_from_slice(&data),
                (ALERT, data) => return Err(peer_alert(&data)),
                _ => return fatal(alert::UNEXPECTED_MESSAGE, "expected a handshake message"),
            }
        }
    }

    /// The peer's ChangeCipherSpec, which can't come mid-message.
    fn change_cipher_spec(&mut self) -> Result<(), Error> {
        match self.read_record()? {
            (CHANGE_CIPHER_SPEC, data) if data == [1] && self.handshake.is_empty() => Ok(()),
            (ALERT, data) => Err(peer_alert(&data)),
            _ => fatal(alert::UNEXPECTED_MESSAGE, "expected ChangeCipherSpec"),
        }
    }
}

fn peer_alert(data: &[u8]) -> Error {
    match data {
        [_, code] => Error::Peer(*code),
        _ => Error::Fatal(alert::DECODE_ERROR, "a malformed alert"),
    }
}

fn handshake_bytes(kind: u8, body: &[u8]) -> Vec<u8> {
    let len = (body.len() as u32).to_be_bytes();
    let mut out = vec![kind, len[1], len[2], len[3]];
    out.extend_from_slice(body);
    out
}

/// Reads a handshake message's fields; anything short is a decode error.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if self.0.len() < n {
            return fatal(alert::DECODE_ERROR, "a handshake message cut short");
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn vec8(&mut self) -> Result<&'a [u8], Error> {
        let n = self.u8()? as usize;
        self.take(n)
    }
    fn vec16(&mut self) -> Result<&'a [u8], Error> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    fn done(&self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            fatal(alert::DECODE_ERROR, "extra bytes after a handshake message")
        }
    }
}

/// What the server takes from a ClientHello.
struct Hello {
    random: [u8; 32],
    extended_master_secret: bool,
    secure_renegotiation: bool,
}

fn parse_client_hello(body: &[u8]) -> Result<Hello, Error> {
    let mut f = Fields(body);
    let version = f.u16()?;
    let random: [u8; 32] = f.take(32)?.try_into().expect("32 bytes");
    let session_id = f.vec8()?;
    if session_id.len() > 32 {
        return fatal(alert::ILLEGAL_PARAMETER, "a session id over 32 bytes");
    }
    let suites = f.vec16()?;
    if suites.is_empty() || suites.len() % 2 != 0 {
        return fatal(alert::DECODE_ERROR, "a malformed cipher suite list");
    }
    let compressions = f.vec8()?;
    let mut hello = Hello { random, extended_master_secret: false, secure_renegotiation: false };
    if !f.0.is_empty() {
        let mut extensions = Fields(f.vec16()?);
        while !extensions.0.is_empty() {
            let kind = extensions.u16()?;
            let data = extensions.vec16()?;
            match kind {
                EXT_EXTENDED_MASTER_SECRET if data.is_empty() => hello.extended_master_secret = true,
                EXT_EXTENDED_MASTER_SECRET => return fatal(alert::DECODE_ERROR, "a malformed extended_master_secret"),
                // On a first handshake the renegotiated_connection is empty.
                EXT_RENEGOTIATION_INFO if data == [0] => hello.secure_renegotiation = true,
                EXT_RENEGOTIATION_INFO => return fatal(alert::HANDSHAKE_FAILURE, "a renegotiation_info on a first handshake"),
                _ => {}
            }
        }
    }
    f.done()?;
    if version < TLS12 {
        return fatal(alert::PROTOCOL_VERSION, "a client older than TLS 1.2");
    }
    if !compressions.contains(&0) {
        return fatal(alert::ILLEGAL_PARAMETER, "no null compression");
    }
    let offers = |suite: u16| suites.as_chunks::<2>().0.iter().any(|s| u16::from_be_bytes(*s) == suite);
    if offers(RENEGOTIATION_SCSV) {
        hello.secure_renegotiation = true;
    }
    if !offers(CIPHER_SUITE) {
        return fatal(alert::HANDSHAKE_FAILURE, "the client doesn't offer TLS_PSK_WITH_AES_128_GCM_SHA256");
    }
    Ok(hello)
}

fn server_hello(random: &[u8; 32], hello: &Hello) -> Vec<u8> {
    let mut body = TLS12.to_be_bytes().to_vec();
    body.extend_from_slice(random);
    // No session id: nothing is resumed.
    body.push(0);
    body.extend_from_slice(&CIPHER_SUITE.to_be_bytes());
    body.push(0);
    let mut extensions = Vec::new();
    if hello.secure_renegotiation {
        extensions.extend_from_slice(&EXT_RENEGOTIATION_INFO.to_be_bytes());
        extensions.extend_from_slice(&[0, 1, 0]);
    }
    if hello.extended_master_secret {
        extensions.extend_from_slice(&EXT_EXTENDED_MASTER_SECRET.to_be_bytes());
        extensions.extend_from_slice(&[0, 0]);
    }
    if !extensions.is_empty() {
        body.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
        body.extend_from_slice(&extensions);
    }
    handshake_bytes(SERVER_HELLO, &body)
}

/// Take a connection's handshake as the server. Only a client with `psk`
/// under `identity` gets through; anyone else gets an alert.
pub fn accept<S: Read + Write>(stream: S, psk: &[u8], identity: &[u8]) -> Result<Session<S>, Error> {
    let mut records = Records::new(stream);
    match server_handshake(&mut records, psk, identity) {
        Ok(()) => Ok(Session { records, plain: Vec::new(), pos: 0, closed: false }),
        Err(Error::Fatal(code, why)) => {
            records.send_alert(2, code);
            Err(Error::Fatal(code, why))
        }
        Err(e) => Err(e),
    }
}

fn server_handshake<S: Read + Write>(records: &mut Records<S>, psk: &[u8], identity: &[u8]) -> Result<(), Error> {
    let mut transcript = digest::Context::new(&digest::SHA256);
    let (kind, body, whole) = records.handshake_message()?;
    if kind != CLIENT_HELLO {
        return fatal(alert::UNEXPECTED_MESSAGE, "expected ClientHello");
    }
    let hello = parse_client_hello(&body)?;
    transcript.update(&whole);

    let server_random: [u8; 32] = random();
    let mut flight = server_hello(&server_random, &hello);
    transcript.update(&flight);
    let done = handshake_bytes(SERVER_HELLO_DONE, &[]);
    transcript.update(&done);
    flight.extend_from_slice(&done);
    records.write_record(HANDSHAKE, &flight)?;
    records.stream.flush()?;

    let (kind, body, whole) = records.handshake_message()?;
    if kind != CLIENT_KEY_EXCHANGE {
        return fatal(alert::UNEXPECTED_MESSAGE, "expected ClientKeyExchange");
    }
    let mut f = Fields(&body);
    let their_identity = f.vec16()?;
    f.done()?;
    if their_identity != identity {
        return fatal(alert::UNKNOWN_PSK_IDENTITY, "an unknown PSK identity");
    }
    transcript.update(&whole);

    let session_hash = transcript.clone().finish();
    let master = master_secret(psk, hello.extended_master_secret, session_hash.as_ref(), &hello.random, &server_random);
    let (client, server) = key_block(&master, &hello.random, &server_random);

    records.change_cipher_spec()?;
    records.read = Some(client);
    let (kind, body, whole) = records.handshake_message()?;
    if kind != FINISHED {
        return fatal(alert::UNEXPECTED_MESSAGE, "expected Finished");
    }
    let expected = verify_data(&master, b"client finished", &transcript);
    if !same(&body, &expected) {
        return fatal(alert::DECRYPT_ERROR, "the client's Finished didn't match");
    }
    transcript.update(&whole);

    records.write_record(CHANGE_CIPHER_SPEC, &[1])?;
    records.write = Some(server);
    let finished = verify_data(&master, b"server finished", &transcript);
    records.write_record(HANDSHAKE, &handshake_bytes(FINISHED, &finished))?;
    records.stream.flush()?;
    Ok(())
}

/// An established connection: plaintext in and out.
pub struct Session<S> {
    records: Records<S>,
    plain: Vec<u8>,
    pos: usize,
    closed: bool,
}

impl<S: Read + Write> Session<S> {
    /// The connection underneath, for timeouts and shutting down.
    pub fn get_ref(&self) -> &S {
        &self.records.stream
    }

    /// Say we're done sending (close_notify).
    pub fn close(&mut self) -> io::Result<()> {
        self.records.write_record(ALERT, &[1, alert::CLOSE_NOTIFY])?;
        self.records.stream.flush()
    }
}

impl<S: Read + Write> Read for Session<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.plain.len() {
            if self.closed {
                return Ok(0);
            }
            match self.records.read_record() {
                Ok((APPLICATION_DATA, data)) => {
                    self.plain = data;
                    self.pos = 0;
                }
                Ok((ALERT, data)) if data.get(1) == Some(&alert::CLOSE_NOTIFY) => self.closed = true,
                Ok((ALERT, data)) if data.first() == Some(&1) => {}
                Ok((ALERT, data)) => return Err(peer_alert(&data).into()),
                // Renegotiation isn't offered, and nothing else belongs here.
                Ok(_) => {
                    self.records.send_alert(2, alert::UNEXPECTED_MESSAGE);
                    return Err(io::Error::other("unexpected record after the handshake"));
                }
                // A peer that hangs up without close_notify: nothing more to read.
                Err(Error::Eof) => self.closed = true,
                Err(Error::Fatal(code, why)) => {
                    self.records.send_alert(2, code);
                    return Err(Error::Fatal(code, why).into());
                }
                Err(e) => return Err(e.into()),
            }
        }
        let n = buf.len().min(self.plain.len() - self.pos);
        buf[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl<S: Read + Write> Write for Session<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(MAX_PLAINTEXT);
        if n > 0 {
            self.records.write_record(APPLICATION_DATA, &buf[..n])?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.records.stream.flush()
    }
}

/// The client side, for tests: what the iPhone does, as far as a TLS 1.2
/// PSK client goes.
#[cfg(test)]
pub mod client {
    use super::*;

    pub struct Options<'a> {
        pub psk: &'a [u8],
        pub identity: &'a [u8],
        pub version: u16,
        pub suites: &'a [u16],
        pub extended_master_secret: bool,
        /// Split each handshake message into one-byte records.
        pub fragment: bool,
    }

    impl<'a> Options<'a> {
        pub fn new(psk: &'a [u8], identity: &'a [u8]) -> Self {
            Options {
                psk,
                identity,
                version: TLS12,
                suites: &[CIPHER_SUITE, RENEGOTIATION_SCSV],
                extended_master_secret: true,
                fragment: false,
            }
        }
    }

    fn send<S: Read + Write>(records: &mut Records<S>, message: &[u8], fragment: bool) -> Result<(), Error> {
        if fragment {
            for byte in message {
                records.write_record(HANDSHAKE, &[*byte])?;
            }
            Ok(())
        } else {
            records.write_record(HANDSHAKE, message)
        }
    }

    pub fn connect<S: Read + Write>(stream: S, o: &Options) -> Result<Session<S>, Error> {
        let mut records = Records::new(stream);
        let mut transcript = digest::Context::new(&digest::SHA256);
        let client_random: [u8; 32] = random();
        let mut body = o.version.to_be_bytes().to_vec();
        body.extend_from_slice(&client_random);
        body.push(0);
        body.extend_from_slice(&((o.suites.len() * 2) as u16).to_be_bytes());
        for suite in o.suites {
            body.extend_from_slice(&suite.to_be_bytes());
        }
        body.extend_from_slice(&[1, 0]);
        let mut extensions = Vec::new();
        if o.extended_master_secret {
            extensions.extend_from_slice(&[0x00, 0x17, 0, 0]);
        }
        // Something the server doesn't know, which it must skip.
        extensions.extend_from_slice(&[0x00, 0x0d, 0, 4, 0, 2, 4, 3]);
        body.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
        body.extend_from_slice(&extensions);
        let hello = handshake_bytes(CLIENT_HELLO, &body);
        transcript.update(&hello);
        send(&mut records, &hello, o.fragment)?;

        let (kind, body, whole) = records.handshake_message()?;
        assert_eq!(kind, SERVER_HELLO);
        transcript.update(&whole);
        let mut f = Fields(&body);
        assert_eq!(f.u16()?, TLS12);
        let server_random: [u8; 32] = f.take(32)?.try_into().unwrap();
        f.vec8()?;
        assert_eq!(f.u16()?, CIPHER_SUITE);
        f.u8()?;
        let mut ems = false;
        if !f.0.is_empty() {
            let mut ext = Fields(f.vec16()?);
            while !ext.0.is_empty() {
                let kind = ext.u16()?;
                ext.vec16()?;
                ems |= kind == EXT_EXTENDED_MASTER_SECRET;
            }
        }
        let (kind, _, whole) = records.handshake_message()?;
        assert_eq!(kind, SERVER_HELLO_DONE);
        transcript.update(&whole);

        let mut cke = (o.identity.len() as u16).to_be_bytes().to_vec();
        cke.extend_from_slice(o.identity);
        let cke = handshake_bytes(CLIENT_KEY_EXCHANGE, &cke);
        transcript.update(&cke);
        send(&mut records, &cke, o.fragment)?;
        let session_hash = transcript.clone().finish();
        let master = master_secret(o.psk, ems, session_hash.as_ref(), &client_random, &server_random);
        let (client, server) = key_block(&master, &client_random, &server_random);
        records.write_record(CHANGE_CIPHER_SPEC, &[1])?;
        records.write = Some(client);
        let finished = handshake_bytes(FINISHED, &verify_data(&master, b"client finished", &transcript));
        transcript.update(&finished);
        records.write_record(HANDSHAKE, &finished)?;
        records.stream.flush()?;

        records.change_cipher_spec()?;
        records.read = Some(server);
        let (kind, body, _) = records.handshake_message()?;
        assert_eq!(kind, FINISHED);
        assert!(same(&body, &verify_data(&master, b"server finished", &transcript)), "the server's Finished didn't match");
        Ok(Session { records, plain: Vec::new(), pos: 0, closed: false })
    }
}

#[cfg(test)]
mod tests {
    use super::client::{connect, Options};
    use super::*;
    use std::net::{TcpListener, TcpStream};

    fn hex(text: &str) -> Vec<u8> {
        let text: String = text.split_whitespace().collect();
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn prf_matches_the_published_tls12_sha256_vector() {
        // The P_SHA256 test vector circulated on the IETF TLS list for RFC 5246.
        let secret = hex("9b be 43 6b a9 40 f0 17 b1 76 52 84 9a 71 db 35");
        let seed = hex("a0 ba 9f 93 6c da 31 18 27 a6 f7 96 ff d5 19 8c");
        let mut out = [0u8; 100];
        prf(&secret, b"test label", &seed, &mut out);
        let expected = hex("e3 f2 29 ba 72 7b e1 7b 8d 12 26 20 55 7c d4 53 c2 aa b2 1d 07 c3 d4 95 32 9b 52 d4 e6 1e db 5a
             6b 30 17 91 e9 0d 35 c9 c9 a4 6b 4e 14 ba f9 af 0f a0 22 f7 07 7d ef 17 ab fd 37 97 c0 56 4b
             ab 4f bc 91 66 6e 9d ef 9b 97 fc e3 4f 79 67 89 ba a4 80 82 d1 22 ee 42 c5 a7 2e 5a 51 10 ff
             f7 01 87 34 7b 66");
        assert_eq!(out.to_vec(), expected);
    }

    #[test]
    fn premaster_is_lengths_zeros_and_key() {
        assert_eq!(premaster(&[7, 8]), vec![0, 2, 0, 0, 0, 2, 7, 8]);
    }

    /// A server on a loopback port taking one connection with `psk`; it
    /// echoes what it reads, then closes. Its result comes back on the handle.
    fn echo_server(psk: [u8; 32]) -> (u16, std::thread::JoinHandle<Result<Vec<u8>, Error>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let mut session = accept(stream, &psk, b"fnspeak-link")?;
            let mut got = Vec::new();
            let mut len = [0u8; 4];
            session.read_exact(&mut len)?;
            got.resize(u32::from_be_bytes(len) as usize, 0);
            session.read_exact(&mut got)?;
            session.write_all(&got)?;
            session.close()?;
            Ok(got)
        });
        (port, handle)
    }

    fn round_trip(options: Options, payload: &[u8]) -> (Result<Vec<u8>, Error>, Result<Vec<u8>, Error>) {
        let psk = [42u8; 32];
        let (port, server) = echo_server(psk);
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let client = (|| {
            let mut session = connect(stream, &options)?;
            session.write_all(&(payload.len() as u32).to_be_bytes())?;
            session.write_all(payload)?;
            let mut back = Vec::new();
            session.read_to_end(&mut back)?;
            Ok(back)
        })();
        (client, server.join().unwrap())
    }

    #[test]
    fn talks_both_ways_across_many_records() {
        let payload: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let (client, server) = round_trip(Options::new(&[42u8; 32], b"fnspeak-link"), &payload);
        assert_eq!(server.unwrap(), payload);
        assert_eq!(client.unwrap(), payload);
    }

    #[test]
    fn works_without_extended_master_secret_and_with_fragments() {
        let mut options = Options::new(&[42u8; 32], b"fnspeak-link");
        options.extended_master_secret = false;
        options.fragment = true;
        let (client, server) = round_trip(options, b"hello");
        assert_eq!(server.unwrap(), b"hello");
        assert_eq!(client.unwrap(), b"hello");
    }

    #[test]
    fn a_wrong_key_fails_with_bad_record_mac() {
        let (client, server) = round_trip(Options::new(&[1u8; 32], b"fnspeak-link"), b"x");
        assert!(matches!(server, Err(Error::Fatal(alert::BAD_RECORD_MAC, _))), "{server:?}");
        assert!(matches!(client, Err(Error::Peer(alert::BAD_RECORD_MAC))), "{client:?}");
    }

    #[test]
    fn refuses_other_identities_suites_and_versions() {
        let (_, server) = round_trip(Options::new(&[42u8; 32], b"someone-else"), b"x");
        assert!(matches!(server, Err(Error::Fatal(alert::UNKNOWN_PSK_IDENTITY, _))), "{server:?}");

        let mut options = Options::new(&[42u8; 32], b"fnspeak-link");
        options.suites = &[0x009C, 0xC02F];
        let (client, server) = round_trip(options, b"x");
        assert!(matches!(server, Err(Error::Fatal(alert::HANDSHAKE_FAILURE, _))), "{server:?}");
        assert!(matches!(client, Err(Error::Peer(alert::HANDSHAKE_FAILURE))), "{client:?}");

        let mut options = Options::new(&[42u8; 32], b"fnspeak-link");
        options.version = 0x0302;
        let (_, server) = round_trip(options, b"x");
        assert!(matches!(server, Err(Error::Fatal(alert::PROTOCOL_VERSION, _))), "{server:?}");
    }

    #[test]
    fn refuses_junk_that_isnt_tls() {
        let (port, server) = echo_server([42u8; 32]);
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let result = server.join().unwrap();
        assert!(matches!(result, Err(Error::Fatal(alert::PROTOCOL_VERSION, _))), "{result:?}");
    }

    #[test]
    fn reads_client_hello_extensions() {
        let mut body = TLS12.to_be_bytes().to_vec();
        body.extend_from_slice(&[9u8; 32]);
        body.push(0);
        body.extend_from_slice(&[0, 2, 0x00, 0xA8, 1, 0]);
        body.extend_from_slice(&[0, 9, 0xFF, 0x01, 0, 1, 0, 0x00, 0x17, 0, 0]);
        let hello = parse_client_hello(&body).unwrap();
        assert!(hello.extended_master_secret && hello.secure_renegotiation);
        // A renegotiation_info that isn't empty on a first handshake.
        let mut bad = body.clone();
        let at = bad.len() - 5;
        bad[at] = 1;
        assert!(matches!(
            parse_client_hello(&bad),
            Err(Error::Fatal(alert::HANDSHAKE_FAILURE, _)) | Err(Error::Fatal(alert::DECODE_ERROR, _))
        ));
        // Cut short.
        assert!(matches!(parse_client_hello(&body[..40]), Err(Error::Fatal(alert::DECODE_ERROR, _))));
    }
}
