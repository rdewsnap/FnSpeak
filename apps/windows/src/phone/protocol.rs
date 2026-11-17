// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The phone link's messages, read and written as the Mac's
//! PhoneLinkListener.swift does. Plain Rust, so it's tested everywhere.

use serde_json::{json, Map, Value};
use std::io::{self, Read};

/// Advertised over DNS-SD, as on the Mac.
pub const SERVICE_TYPE: &str = "_fnspeak-link._tcp";
/// The identity the phone sends with the pre-shared key.
pub const PSK_IDENTITY: &str = "fnspeak-link";
pub const DEFAULT_PORT: u16 = 47823;
/// What phone dictations are filed under in History.
pub const APP_ID: &str = "com.fnspeak.iphone";
pub const KEY_BYTES: usize = 32;

pub const MAX_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_AUDIO_BYTES: usize = 32 * 1024 * 1024;
/// Connections being read or answered at once. More than this are told to
/// try again; more than twice this are dropped without a word.
pub const MAX_CONNECTIONS: usize = 4;
/// A connection that sends nothing for this long is closed.
pub const IDLE_TIMEOUT_SECS: u64 = 15;
/// Rates the phone may record at. Anything but 16 kHz is converted.
pub const SAMPLE_RATES: [u32; 9] = [8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000];
/// Text before the cursor beyond this is no help to the cleanup.
pub const MAX_TEXT_BEFORE: usize = 2_000;
/// Under ~0.3 s at 16 kHz there's nothing to transcribe, as on the Mac.
pub const MIN_SAMPLES: usize = 4_800;

pub const UNREADABLE: &str = "Your PC couldn't read that request. Update the FnSpeak iPhone app.";
pub const VERSION: &str = "Update FnSpeak on your iPhone and your PC so they can work together.";
pub const FORMAT: &str = "Your PC can't use that audio format. Update the FnSpeak iPhone app.";
pub const NO_AUDIO: &str = "No audio arrived. Try again.";
pub const TOO_LONG: &str = "That recording is too long for your PC. Keep it under 15 minutes.";
pub const BAD_RECORDING: &str = "Your PC couldn't read that recording. Try again.";
pub const BUSY: &str = "Your PC is busy with other requests. Try again in a moment.";
pub const SHUTTING_DOWN: &str = "FnSpeak on your PC is shutting down.";

/// What a header asks for, before any audio is read.
#[derive(Clone, Debug, PartialEq)]
pub enum Header {
    Ping,
    Dictate { bytes: usize, rate: u32, text_before: String, app_name: String },
}

/// A request, read in full.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Ping,
    /// 16 kHz mono samples, ready for the engine.
    Dictate {
        audio: Vec<f32>,
        text_before: String,
        app_name: String,
    },
}

/// `{"ok":false,"error":â€¦}`.
pub fn failure(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

/// A JSON number that's a whole number, as Foundation's `as? Int` takes it.
fn int(value: Option<&Value>) -> Option<i64> {
    let number = value?.as_number()?;
    number.as_i64().or_else(|| number.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15).map(|f| f as i64))
}

/// What the header asks for, or the message to send back (PhoneLinkListener.parse).
pub fn parse(header: &Map<String, Value>) -> Result<Header, &'static str> {
    if int(header.get("v")) != Some(1) {
        return Err(VERSION);
    }
    match header.get("type").and_then(Value::as_str) {
        Some("ping") => Ok(Header::Ping),
        Some("dictate") => {
            let bytes = int(header.get("audio_bytes")).ok_or(FORMAT)?;
            if bytes <= 0 {
                return Err(NO_AUDIO);
            }
            if bytes > MAX_AUDIO_BYTES as i64 {
                return Err(TOO_LONG);
            }
            let encoding = match header.get("encoding") {
                None => Some("pcm_s16le"),
                Some(v) => v.as_str(),
            };
            let channels = match header.get("channels") {
                None => Some(1),
                v => int(v),
            };
            if encoding != Some("pcm_s16le") || bytes % 2 != 0 || channels != Some(1) {
                return Err(FORMAT);
            }
            let rate = match header.get("sample_rate") {
                None => Some(16_000),
                v => int(v),
            };
            let rate = rate.and_then(|r| u32::try_from(r).ok()).filter(|r| SAMPLE_RATES.contains(r)).ok_or(FORMAT)?;
            let text = header.get("text_before").and_then(Value::as_str).unwrap_or_default();
            let skip = text.chars().count().saturating_sub(MAX_TEXT_BEFORE);
            let text_before: String = text.chars().skip(skip).collect();
            let app_name = header
                .get("app_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(100).collect())
                .unwrap_or_else(|| "iPhone".to_string());
            Ok(Header::Dictate { bytes: bytes as usize, rate, text_before, app_name })
        }
        _ => Err(VERSION),
    }
}

/// Read one request: a 4-byte big-endian length, the JSON header, then the
/// audio it announces. An I/O error means the phone hung up or went quiet,
/// and the connection is just closed; `Ok(Err(â€¦))` is a message to send back.
pub fn read_request(r: &mut impl Read) -> io::Result<Result<Request, &'static str>> {
    let mut length = [0u8; 4];
    r.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_HEADER_BYTES {
        return Ok(Err(UNREADABLE));
    }
    let mut header = vec![0u8; length];
    r.read_exact(&mut header)?;
    let Ok(Value::Object(header)) = serde_json::from_slice::<Value>(&header) else { return Ok(Err(UNREADABLE)) };
    match parse(&header) {
        Err(problem) => Ok(Err(problem)),
        Ok(Header::Ping) => Ok(Ok(Request::Ping)),
        Ok(Header::Dictate { bytes, rate, text_before, app_name }) => {
            // In pieces, so a header that promises 32 MB and sends nothing
            // doesn't get 32 MB set aside.
            let mut audio = Vec::with_capacity(bytes.min(1 << 20));
            let mut chunk = vec![0u8; 64 * 1024];
            while audio.len() < bytes {
                let want = (bytes - audio.len()).min(chunk.len());
                r.read_exact(&mut chunk[..want])?;
                audio.extend_from_slice(&chunk[..want]);
            }
            Ok(match samples(&audio, rate) {
                Some(audio) => Ok(Request::Dictate { audio, text_before, app_name }),
                None => Err(BAD_RECORDING),
            })
        }
    }
}

/// Little-endian 16-bit samples to the 16 kHz floats the engine takes.
pub fn samples(data: &[u8], rate: u32) -> Option<Vec<f32>> {
    if data.is_empty() {
        return None;
    }
    let floats: Vec<f32> = data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32_768.0).collect();
    if rate == 16_000 {
        return Some(floats);
    }
    let mut resampler = crate::resample::Resampler::new(rate, 16_000);
    let mut out = resampler.process(&floats);
    // The filter holds back its last few samples; a little silence lets them out.
    out.extend(resampler.process(&vec![0.0; (rate as usize / 16_000 + 1) * 40]));
    out.truncate((floats.len() as u64 * 16_000 / rate as u64) as usize);
    Some(out)
}

/// The answer as it goes on the wire: a 4-byte big-endian length and the JSON.
pub fn frame(reply: &Value) -> Vec<u8> {
    let body =
        serde_json::to_vec(reply).unwrap_or_else(|_| br#"{"ok":false,"error":"Something went wrong on your PC. Try again."}"#.to_vec());
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    out
}

/// Write a request as the phone does, for tests.
#[cfg(test)]
pub fn write_request(w: &mut impl std::io::Write, header: &Value, audio: &[u8]) -> io::Result<()> {
    let body = serde_json::to_vec(header)?;
    w.write_all(&(body.len() as u32).to_be_bytes())?;
    w.write_all(&body)?;
    w.write_all(audio)?;
    w.flush()
}

// ---- Pairing ----

/// Unpadded base64url, as the Mac writes the key.
pub fn base64url(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// base64url back to bytes, with or without padding, and plain base64's
/// `+` and `/` too, as Foundation's decoder takes them after the swap.
pub fn from_base64url(text: &str) -> Option<Vec<u8>> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for c in text.trim_end_matches('=').bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    // A lone leftover character can't be a whole byte.
    (count < 6).then_some(out)
}

/// Percent-encode everything but RFC 3986's unreserved characters.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What the phone scans: `fnspeak://pair?name=â€¦&host=â€¦.local&port=â€¦&key=â€¦`.
pub fn pairing_string(name: &str, host: &str, port: u16, key: &[u8]) -> String {
    format!("fnspeak://pair?name={}&host={}&port={port}&key={}", encoded(name), encoded(host), base64url(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn reads_headers_like_the_mac() {
        assert_eq!(parse(&header(json!({"v":1,"type":"ping"}))), Ok(Header::Ping));
        let dictate = parse(&header(
            json!({"v":1,"type":"dictate","audio_bytes":32000,"sample_rate":48000,"encoding":"pcm_s16le","text_before":"Dear Sam,","app_name":"Mail"}),
        ));
        assert_eq!(dictate, Ok(Header::Dictate { bytes: 32000, rate: 48000, text_before: "Dear Sam,".into(), app_name: "Mail".into() }));
        // Everything but the length has a default.
        assert_eq!(
            parse(&header(json!({"v":1,"type":"dictate","audio_bytes":2}))),
            Ok(Header::Dictate { bytes: 2, rate: 16000, text_before: String::new(), app_name: "iPhone".into() })
        );
        // A whole number written as 1.0 is still 1, as with NSNumber.
        assert_eq!(parse(&header(json!({"v":1.0,"type":"ping"}))), Ok(Header::Ping));
    }

    #[test]
    fn says_what_is_wrong_with_a_header() {
        assert_eq!(parse(&header(json!({"type":"ping"}))), Err(VERSION));
        assert_eq!(parse(&header(json!({"v":2,"type":"ping"}))), Err(VERSION));
        assert_eq!(parse(&header(json!({"v":1,"type":"teleport"}))), Err(VERSION));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate"}))), Err(FORMAT));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate","audio_bytes":0}))), Err(NO_AUDIO));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate","audio_bytes":MAX_AUDIO_BYTES + 2}))), Err(TOO_LONG));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate","audio_bytes":3}))), Err(FORMAT));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate","audio_bytes":4,"encoding":"opus"}))), Err(FORMAT));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate","audio_bytes":4,"channels":2}))), Err(FORMAT));
        assert_eq!(parse(&header(json!({"v":1,"type":"dictate","audio_bytes":4,"sample_rate":96000}))), Err(FORMAT));
    }

    #[test]
    fn trims_text_and_app_name() {
        let long = "x".repeat(MAX_TEXT_BEFORE) + "tail";
        let name = "n".repeat(150);
        let Ok(Header::Dictate { text_before, app_name, .. }) =
            parse(&header(json!({"v":1,"type":"dictate","audio_bytes":2,"text_before":long,"app_name":name})))
        else {
            panic!()
        };
        assert_eq!(text_before.chars().count(), MAX_TEXT_BEFORE);
        assert!(text_before.ends_with("tail"));
        assert_eq!(app_name.chars().count(), 100);
        let Ok(Header::Dictate { app_name, .. }) = parse(&header(json!({"v":1,"type":"dictate","audio_bytes":2,"app_name":""}))) else {
            panic!()
        };
        assert_eq!(app_name, "iPhone");
    }

    #[test]
    fn reads_a_whole_request_off_the_wire() {
        let pcm: Vec<u8> = [0i16, 16384, -32768, 32767].iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wire = Vec::new();
        write_request(&mut wire, &json!({"v":1,"type":"dictate","audio_bytes":pcm.len(),"text_before":"hi"}), &pcm).unwrap();
        let request = read_request(&mut wire.as_slice()).unwrap().unwrap();
        assert_eq!(
            request,
            Request::Dictate { audio: vec![0.0, 0.5, -1.0, 32767.0 / 32768.0], text_before: "hi".into(), app_name: "iPhone".into() }
        );

        let mut ping = Vec::new();
        write_request(&mut ping, &json!({"v":1,"type":"ping"}), &[]).unwrap();
        assert_eq!(read_request(&mut ping.as_slice()).unwrap(), Ok(Request::Ping));
    }

    #[test]
    fn answers_or_hangs_up_on_a_bad_request() {
        // A length of zero, or over the limit, or a header that isn't JSON.
        assert_eq!(read_request(&mut [0u8, 0, 0, 0].as_slice()).unwrap(), Err(UNREADABLE));
        assert_eq!(read_request(&mut [0u8, 1, 0, 1].as_slice()).unwrap(), Err(UNREADABLE));
        assert_eq!(read_request(&mut [0u8, 0, 0, 2, b'[', b']'].as_slice()).unwrap(), Err(UNREADABLE));
        // Audio cut short: the phone went away, so nothing is sent.
        let mut short = Vec::new();
        write_request(&mut short, &json!({"v":1,"type":"dictate","audio_bytes":10}), &[0, 0]).unwrap();
        assert!(read_request(&mut short.as_slice()).is_err());
    }

    #[test]
    fn converts_other_rates_to_16k() {
        let tone: Vec<u8> = (0..48_000)
            .flat_map(|i| (((i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 8000.0) as i16).to_le_bytes())
            .collect();
        let out = samples(&tone, 48_000).unwrap();
        assert_eq!(out.len(), 16_000);
        let rms = (out[1000..15000].iter().map(|s| s * s).sum::<f32>() / 14000.0).sqrt();
        assert!((rms - 8000.0 / 32768.0 / 2f32.sqrt()).abs() < 0.01, "rms {rms}");
        assert_eq!(samples(&[], 16_000), None);
    }

    #[test]
    fn frames_answers_with_a_length() {
        let framed = frame(&json!({"ok":true,"text":"a/b"}));
        assert_eq!(&framed[..4], &(framed.len() as u32 - 4).to_be_bytes());
        // Slashes aren't escaped, as with .withoutEscapingSlashes.
        assert_eq!(&framed[4..], br#"{"ok":true,"text":"a/b"}"#);
        assert_eq!(failure("nope"), json!({"ok":false,"error":"nope"}));
    }

    #[test]
    fn base64url_round_trips_without_padding() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff, 0xfe]), "-__-");
        let key: Vec<u8> = (0..32).map(|i| (i * 37 + 11) as u8).collect();
        let text = base64url(&key);
        assert_eq!(text.len(), 43);
        assert!(!text.contains('=') && !text.contains('+') && !text.contains('/'));
        assert_eq!(from_base64url(&text), Some(key));
        assert_eq!(from_base64url("Zm8="), Some(b"fo".to_vec()));
        assert_eq!(from_base64url("Z"), None);
        assert_eq!(from_base64url("a b"), None);
    }

    #[test]
    fn writes_the_pairing_code_like_the_mac() {
        let code = pairing_string("Ryan's PC", "RYAN-PC.local", 47823, &[0xfb; 32]);
        assert_eq!(code, format!("fnspeak://pair?name=Ryan%27s%20PC&host=RYAN-PC.local&port=47823&key={}", base64url(&[0xfb; 32])));
        // And FnSpeak's own link reader takes it apart again.
        let crate::links::Link::Pair(fields) = crate::links::parse(&code).unwrap() else { panic!() };
        assert_eq!(fields[0], ("name".into(), "Ryan's PC".into()));
        assert_eq!(from_base64url(&fields[3].1), Some(vec![0xfb; 32]));
    }
}
