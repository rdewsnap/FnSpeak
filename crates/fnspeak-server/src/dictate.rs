// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hosted dictation: speech-to-text through an OpenAI-compatible
//! transcription API, then the same cleanup as `/v1/cleanup`.
//!
//! Audio and transcript text are never logged or stored. A dictation is never
//! lost to a cleanup problem: if the model is off, fails or times out, the raw
//! transcript is returned.

use axum::body::Bytes;
use axum::extract::multipart::{Multipart, MultipartRejection};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

use crate::auth::AuthUser;
use crate::config::SttConfig;
use crate::error::{ApiError, ApiResult};
use crate::llm::{self, CleanupRequest};
use crate::AppState;

const MAX_AUDIO_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONTEXT_JSON_BYTES: usize = 64 * 1024;
const STT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_VOCAB: usize = 40;
const MAX_PROMPT_CHARS: usize = 500;

/// The optional `context` part.
#[derive(Default, Deserialize)]
#[serde(default)]
struct DictateContext {
    text_before: String,
    app_name: String,
    style: String,
    vocabulary: Vec<String>,
}

/// `POST /v1/dictate`
pub async fn dictate(
    State(state): State<AppState>,
    _user: AuthUser,
    multipart: Result<Multipart, MultipartRejection>,
) -> ApiResult<Json<Value>> {
    let stt = state.config.stt.as_ref().ok_or_else(|| ApiError::Unavailable("hosted dictation isn't set up on this server".into()))?;
    let mut multipart = multipart.map_err(|_| ApiError::bad("send the dictation as multipart/form-data"))?;

    let mut audio: Option<Bytes> = None;
    let mut context = DictateContext::default();
    while let Some(field) = multipart.next_field().await.map_err(|_| ApiError::bad("couldn't read the upload"))? {
        match field.name() {
            Some("audio") => {
                let bytes = field.bytes().await.map_err(|_| ApiError::bad("couldn't read the audio (is it too large?)"))?;
                if bytes.len() > MAX_AUDIO_BYTES {
                    return Err(ApiError::bad("audio is too large"));
                }
                audio = Some(bytes);
            }
            Some("context") => {
                let bytes = field.bytes().await.map_err(|_| ApiError::bad("couldn't read the context"))?;
                if bytes.len() > MAX_CONTEXT_JSON_BYTES {
                    return Err(ApiError::bad("context is too large"));
                }
                if !bytes.iter().all(u8::is_ascii_whitespace) {
                    context = serde_json::from_slice(&bytes).map_err(|_| ApiError::bad("context must be a JSON object"))?;
                }
            }
            _ => {}
        }
    }
    let audio = audio.filter(|a| !a.is_empty()).ok_or_else(|| ApiError::bad("an audio part is required"))?;

    let raw = transcribe(&state, stt, audio, &context.vocabulary).await?;
    if raw.is_empty() {
        return Ok(Json(json!({ "text": "", "raw": "", "cleaned": false })));
    }

    match cleaned(&state, &raw, context).await {
        Some(text) => Ok(Json(json!({ "text": text, "raw": raw, "cleaned": true }))),
        None => Ok(Json(json!({ "text": raw, "raw": raw, "cleaned": false }))),
    }
}

/// Hosted cleanup of the transcript, or `None` to fall back to the raw text.
async fn cleaned(state: &AppState, raw: &str, ctx: DictateContext) -> Option<String> {
    let llm = state.config.llm.as_ref()?;
    if raw.chars().count() > llm::MAX_DICTATION_CHARS {
        return None;
    }
    let req = CleanupRequest {
        transcript: raw.to_string(),
        app_name: ctx.app_name,
        window_title: String::new(),
        text_before: ctx.text_before,
        style: ctx.style,
        vocabulary: ctx.vocabulary,
        likely_fixes: Vec::new(),
    };
    // Failures are already logged (without any text) where the call is made.
    let out = llm::run_cleanup(state, llm, &llm::cleanup_message(&req)).await.ok()?;
    let text = llm::tidy(&out.text);
    (!text.is_empty()).then_some(text)
}

async fn transcribe(state: &AppState, stt: &SttConfig, audio: Bytes, vocabulary: &[String]) -> ApiResult<String> {
    // Hand the upload's buffer straight to reqwest rather than copying it.
    let len = audio.len() as u64;
    let file = reqwest::multipart::Part::stream_with_length(audio, len)
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(|e| ApiError::Internal(e.into()))?;
    let mut form = reqwest::multipart::Form::new().part("file", file).text("model", stt.model.clone());
    if let Some(prompt) = vocabulary_prompt(vocabulary) {
        form = form.text("prompt", prompt);
    }
    let resp = state
        .http
        .post(format!("{}/audio/transcriptions", stt.base_url))
        .timeout(STT_TIMEOUT)
        .bearer_auth(&stt.api_key)
        .multipart(form)
        .send()
        .await
        .map_err(|e| {
            // reqwest errors can include the URL but never the body.
            tracing::warn!(error = %e, "speech-to-text request failed");
            ApiError::Upstream("speech recognition couldn't be reached; try again".into())
        })?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let message = v["error"]["message"].as_str().unwrap_or("no message");
        tracing::warn!(%status, message, "speech-to-text returned an error");
        return Err(if status.as_u16() == 429 || status.is_server_error() {
            ApiError::Unavailable("speech recognition is busy; try again shortly".into())
        } else {
            ApiError::Upstream(format!("speech recognition rejected the audio ({status})"))
        });
    }
    Ok(v["text"].as_str().unwrap_or_default().trim().to_string())
}

/// Spelling hints for the recognizer, in the style Whisper prompts expect.
fn vocabulary_prompt(vocabulary: &[String]) -> Option<String> {
    let terms: Vec<&str> = vocabulary.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).take(MAX_VOCAB).collect();
    if terms.is_empty() {
        return None;
    }
    let prompt: String = format!("Vocabulary: {}.", terms.join(", ")).chars().take(MAX_PROMPT_CHARS).collect();
    Some(prompt)
}
