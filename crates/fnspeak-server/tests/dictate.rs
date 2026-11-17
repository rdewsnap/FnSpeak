// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

mod common;

use axum::body::Body;
use axum::extract::Multipart;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use common::TestApp;
use fnspeak_server::config::{LlmConfig, LlmProvider, SttConfig};
use fnspeak_server::Config;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const AUDIO: &[u8] = b"RIFF....WAVEfmt fake-audio-bytes";

#[derive(Default)]
struct SttSeen {
    auth: String,
    file: Vec<u8>,
    model: String,
    prompt: Option<String>,
}

type Stt = Arc<Mutex<Vec<SttSeen>>>;
type Llm = Arc<Mutex<Vec<Value>>>;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// A stand-in for an OpenAI-compatible transcription API.
async fn fake_stt(transcript: &'static str) -> (String, Stt) {
    let seen: Stt = Arc::default();
    let log = seen.clone();
    let app = Router::new().route(
        "/v1/audio/transcriptions",
        post(move |headers: HeaderMap, mut form: Multipart| {
            let log = log.clone();
            async move {
                let mut got = SttSeen { auth: headers["authorization"].to_str().unwrap().into(), ..Default::default() };
                while let Some(field) = form.next_field().await.unwrap() {
                    match field.name().unwrap().to_string().as_str() {
                        "file" => got.file = field.bytes().await.unwrap().to_vec(),
                        "model" => got.model = field.text().await.unwrap(),
                        "prompt" => got.prompt = Some(field.text().await.unwrap()),
                        _ => {}
                    }
                }
                log.lock().unwrap().push(got);
                Json(json!({ "text": transcript }))
            }
        }),
    );
    (format!("{}/v1", serve(app).await), seen)
}

/// A stand-in for the Messages API; `status` lets a test make it fail.
async fn fake_llm(status: StatusCode) -> (String, Llm) {
    let seen: Llm = Arc::default();
    let log = seen.clone();
    let app = Router::new().route(
        "/v1/messages",
        post(move |Json(body): Json<Value>| {
            let log = log.clone();
            async move {
                log.lock().unwrap().push(body);
                if !status.is_success() {
                    return (status, Json(json!({ "error": { "message": "boom" } })));
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "type": "message", "role": "assistant", "stop_reason": "end_turn",
                        "content": [{ "type": "text", "text": "Send it to Priya on Friday." }],
                        "usage": { "input_tokens": 10, "output_tokens": 5 },
                    })),
                )
            }
        }),
    );
    (serve(app).await, seen)
}

fn app_config(stt: Option<&str>, llm: Option<&str>) -> Config {
    let mut config = Config::for_tests();
    config.stt = stt.map(|url| SttConfig {
        base_url: url.to_string(),
        api_key: "stt-test".into(),
        model: "whisper-large-v3-turbo".into(),
    });
    config.llm = llm.map(|url| LlmConfig {
        provider: LlmProvider::Anthropic,
        base_url: url.to_string(),
        api_key: "sk-test".into(),
        model: "claude-haiku-5-5".into(),
        summary_model: "claude-haiku-5-5".into(),
        reasoning_effort: None,
    });
    config
}

const BOUNDARY: &str = "fnspeak-test-boundary";

/// A multipart body of (name, content) parts.
fn multipart(parts: &[(&str, &[u8])]) -> Body {
    let mut body = Vec::new();
    for (name, content) in parts {
        body.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"").as_bytes());
        if *name == "audio" {
            body.extend_from_slice(b"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav");
        }
        body.extend_from_slice(b"\r\n\r\n");
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    Body::from(body)
}

async fn dictate(app: &TestApp, token: Option<&str>, body: Body) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/v1/dictate")
        .header("host", "localhost:8080")
        .header("content-type", format!("multipart/form-data; boundary={BOUNDARY}"));
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    app.send(req.body(body).unwrap()).await
}

fn context() -> Vec<u8> {
    json!({ "text_before": "Hi team,", "app_name": "Slack", "style": "Casual chat.", "vocabulary": ["Priya", "FnSpeak"] })
        .to_string()
        .into_bytes()
}

#[tokio::test]
async fn dictation_is_transcribed_then_cleaned_up() {
    let (stt_url, stt) = fake_stt("um send it to sam on friday actually priya instead").await;
    let (llm_url, llm) = fake_llm(StatusCode::OK).await;
    let app = TestApp::with_config(app_config(Some(&stt_url), Some(&llm_url))).await;
    let token = app.sign_in("dictate@example.com").await;

    let ctx = context();
    let (status, body) = dictate(&app, Some(&token), multipart(&[("audio", AUDIO), ("context", &ctx)])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "Send it to Priya on Friday.");
    assert_eq!(body["raw"], "um send it to sam on friday actually priya instead");
    assert_eq!(body["cleaned"], true);

    let stt = stt.lock().unwrap();
    assert_eq!(stt[0].auth, "Bearer stt-test");
    assert_eq!(stt[0].file, AUDIO);
    assert_eq!(stt[0].model, "whisper-large-v3-turbo");
    assert_eq!(stt[0].prompt.as_deref(), Some("Vocabulary: Priya, FnSpeak."));

    let llm = llm.lock().unwrap();
    let user = llm[0]["messages"][0]["content"].as_str().unwrap();
    assert!(user.contains("App: Slack"));
    assert!(user.contains("Text before cursor: Hi team,"));
    assert!(user.contains("<vocabulary>Priya, FnSpeak</vocabulary>"));
    assert!(user.ends_with("<transcript>um send it to sam on friday actually priya instead</transcript>"));
}

#[tokio::test]
async fn context_is_optional() {
    let (stt_url, stt) = fake_stt("hello there").await;
    let app = TestApp::with_config(app_config(Some(&stt_url), None)).await;
    let token = app.sign_in("noctx@example.com").await;

    let (status, body) = dictate(&app, Some(&token), multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "hello there");
    assert!(stt.lock().unwrap()[0].prompt.is_none());
}

#[tokio::test]
async fn without_a_cleanup_model_the_raw_transcript_comes_back() {
    let (stt_url, _) = fake_stt("send it to priya").await;
    let app = TestApp::with_config(app_config(Some(&stt_url), None)).await;
    let token = app.sign_in("rawonly@example.com").await;

    let (status, body) = dictate(&app, Some(&token), multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "text": "send it to priya", "raw": "send it to priya", "cleaned": false }));
}

#[tokio::test]
async fn a_failing_cleanup_model_does_not_lose_the_dictation() {
    let (stt_url, _) = fake_stt("send it to priya").await;
    let (llm_url, llm) = fake_llm(StatusCode::INTERNAL_SERVER_ERROR).await;
    let app = TestApp::with_config(app_config(Some(&stt_url), Some(&llm_url))).await;
    let token = app.sign_in("llmdown@example.com").await;

    let (status, body) = dictate(&app, Some(&token), multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "text": "send it to priya", "raw": "send it to priya", "cleaned": false }));
    assert_eq!(llm.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn silence_returns_empty_text_without_calling_the_model() {
    let (stt_url, _) = fake_stt("  ").await;
    let (llm_url, llm) = fake_llm(StatusCode::OK).await;
    let app = TestApp::with_config(app_config(Some(&stt_url), Some(&llm_url))).await;
    let token = app.sign_in("silence@example.com").await;

    let (status, body) = dictate(&app, Some(&token), multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "");
    assert!(llm.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dictation_is_off_without_a_speech_upstream() {
    let app = TestApp::new().await;
    let token = app.sign_in("nostt@example.com").await;
    let (status, body) = dictate(&app, Some(&token), multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "unavailable");
}

#[tokio::test]
async fn missing_or_empty_audio_is_a_bad_request() {
    let (stt_url, stt) = fake_stt("hello").await;
    let app = TestApp::with_config(app_config(Some(&stt_url), None)).await;
    let token = app.sign_in("noaudio@example.com").await;

    let ctx = context();
    let (status, body) = dictate(&app, Some(&token), multipart(&[("context", &ctx)])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");

    let (status, _) = dictate(&app, Some(&token), multipart(&[("audio", b"")])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = app.post("/v1/dictate", &token, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(stt.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dictate_needs_a_signed_in_user() {
    let (stt_url, stt) = fake_stt("hello").await;
    let app = TestApp::with_config(app_config(Some(&stt_url), None)).await;
    let (status, _) = dictate(&app, None, multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = dictate(&app, Some("not-a-token"), multipart(&[("audio", AUDIO)])).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(stt.lock().unwrap().is_empty());
}
