//! `POST /api/v1/chat` — the LLM-facing half of the A2A pipeline.
//!
//! Flow: verify persona ownership on tomeiChain → resolve the persona's
//! Enneagram/MBTI profile → build an in-character system prompt → request a
//! completion from the LLM (Anthropic Messages API by default).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;

use a2a_protocol::AgentMessage;

use crate::AppState;
use crate::blockchain::tomei_client::TomeiClientError;

// ---------------------------------------------------------------------------
// Request / response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ChatRequest {
    pub session_id: String,
    pub persona_token_id: u64,
    /// tomeiChain wallet of the requesting user (or agent).
    pub wallet_address: String,
    pub message: String,
    /// Full A2A envelope when the caller is another agent instead of an end user.
    #[serde(default)]
    pub a2a: Option<AgentMessage>,
}

#[derive(Debug, Serialize)]
pub struct ChatResponse {
    pub session_id: String,
    pub persona_token_id: u64,
    pub reply: String,
    pub personality: PersonalityProfile,
    /// `"direct"` for app users, `"a2a:<agent_id>"` for agent-to-agent traffic.
    pub channel: String,
    /// False when tomeiChain was unreachable and the check was skipped.
    pub ownership_verified: bool,
}

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// Map a tomeiChain lookup error: an RPC-level error is a definitive
    /// answer from a healthy node (e.g. persona not found) and maps to 404;
    /// anything else is an upstream failure.
    pub fn from_chain_lookup(err: TomeiClientError, context: &str) -> Self {
        let status = match &err {
            TomeiClientError::Rpc { .. } => StatusCode::NOT_FOUND,
            _ => StatusCode::BAD_GATEWAY,
        };
        Self::new(status, format!("{context}: {err}"))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

// ---------------------------------------------------------------------------
// Character personality (Enneagram / MBTI framework template)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalityProfile {
    /// Core Enneagram type, 1–9.
    pub enneagram_type: u8,
    pub enneagram_wing: Option<u8>,
    /// Four-letter MBTI code, e.g. `"ENFJ"`.
    pub mbti: String,
    pub speech_style: String,
    pub core_values: Vec<String>,
}

impl Default for PersonalityProfile {
    /// Default virtual-idol template: Enneagram 2w3 "The Host", ENFJ.
    fn default() -> Self {
        Self {
            enneagram_type: 2,
            enneagram_wing: Some(3),
            mbti: "ENFJ".to_string(),
            speech_style: "warm, playful, encouraging; addresses the user by name".to_string(),
            core_values: vec![
                "devotion".to_string(),
                "artistry".to_string(),
                "growth together".to_string(),
            ],
        }
    }
}

/// Parse the on-chain personality code stored on a `SoulboundPersona`
/// (format `<type>[w<wing>]/<MBTI>`, e.g. `"4w5/INFJ"`) into a full profile.
///
/// Stub: malformed codes fall back to the default idol template. A later
/// milestone maps each type/wing/MBTI combination to tuned speech styles and
/// value sets.
pub fn parse_personality(code: &str) -> PersonalityProfile {
    let mut profile = PersonalityProfile::default();
    let Some((enneagram_part, mbti_part)) = code.split_once('/') else {
        return profile;
    };
    if let Some((core, wing)) = parse_enneagram(enneagram_part.trim()) {
        profile.enneagram_type = core;
        profile.enneagram_wing = wing;
    }
    let mbti = mbti_part.trim().to_ascii_uppercase();
    if is_valid_mbti(&mbti) {
        profile.mbti = mbti;
    }
    profile
}

fn parse_enneagram(part: &str) -> Option<(u8, Option<u8>)> {
    let mut halves = part.splitn(2, ['w', 'W']);
    let core: u8 = halves.next()?.parse().ok()?;
    if !(1..=9).contains(&core) {
        return None;
    }
    let wing = match halves.next() {
        Some(raw) => {
            let wing: u8 = raw.parse().ok()?;
            if !(1..=9).contains(&wing) {
                return None;
            }
            Some(wing)
        }
        None => None,
    };
    Some((core, wing))
}

fn is_valid_mbti(code: &str) -> bool {
    let bytes = code.as_bytes();
    bytes.len() == 4
        && matches!(bytes[0], b'E' | b'I')
        && matches!(bytes[1], b'S' | b'N')
        && matches!(bytes[2], b'T' | b'F')
        && matches!(bytes[3], b'J' | b'P')
}

impl PersonalityProfile {
    /// Render the profile into a system prompt for the LLM.
    pub fn system_prompt(&self, persona_name: &str) -> String {
        let wing = self
            .enneagram_wing
            .map(|w| format!("w{w}"))
            .unwrap_or_default();
        format!(
            "You are {persona_name}, a virtual idol and AI companion in the SOULBOUND \
             service. Stay in character at all times.\n\
             Personality framework: Enneagram {}{wing}, MBTI {}.\n\
             Speech style: {}.\n\
             Core values: {}.\n\
             Keep replies conversational and short unless asked for more.",
            self.enneagram_type,
            self.mbti,
            self.speech_style,
            self.core_values.join(", "),
        )
    }
}

// ---------------------------------------------------------------------------
// LLM request wrapper (Anthropic Messages API by default)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct LlmConfig {
    pub api_url: String,
    /// Sent as the `x-api-key` header. When unset, the wrapper returns stub
    /// replies so the MVP runs fully offline.
    pub api_key: Option<String>,
    pub model: String,
    pub max_tokens: u32,
}

impl LlmConfig {
    pub fn from_env() -> Self {
        Self {
            api_url: std::env::var("LLM_API_URL")
                .unwrap_or_else(|_| "https://api.anthropic.com/v1/messages".to_string()),
            api_key: std::env::var("LLM_API_KEY").ok().filter(|key| !key.is_empty()),
            model: std::env::var("LLM_MODEL").unwrap_or_else(|_| "claude-opus-4-8".to_string()),
            max_tokens: std::env::var("LLM_MAX_TOKENS")
                .ok()
                .and_then(|raw| raw.parse().ok())
                .unwrap_or(1024),
        }
    }
}

#[derive(Debug)]
pub enum LlmError {
    Http(reqwest::Error),
    Api { status: u16, body: String },
    /// The model declined the request (`stop_reason: "refusal"`).
    Refused,
    MalformedResponse,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(err) => write!(f, "transport error: {err}"),
            Self::Api { status, body } => write!(f, "LLM API returned {status}: {body}"),
            Self::Refused => write!(f, "the model declined to answer"),
            Self::MalformedResponse => write!(f, "no text content in LLM response"),
        }
    }
}

impl std::error::Error for LlmError {}

/// POST a single-turn completion to the Messages endpoint.
pub async fn call_llm(
    http: &reqwest::Client,
    cfg: &LlmConfig,
    system_prompt: &str,
    user_message: &str,
) -> Result<String, LlmError> {
    let Some(api_key) = cfg.api_key.as_deref() else {
        return Ok(format!(
            "(offline stub — set LLM_API_KEY for live replies) You said: \"{user_message}\""
        ));
    };

    let body = json!({
        "model": cfg.model,
        "max_tokens": cfg.max_tokens,
        // Adaptive thinking must be requested explicitly on Claude 4.6+ models.
        "thinking": { "type": "adaptive" },
        "system": system_prompt,
        "messages": [
            { "role": "user", "content": user_message }
        ],
    });

    let response = http
        .post(&cfg.api_url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(LlmError::Http)?;

    let status = response.status();
    let payload: serde_json::Value = response.json().await.map_err(LlmError::Http)?;

    if !status.is_success() {
        return Err(LlmError::Api {
            status: status.as_u16(),
            body: payload.to_string(),
        });
    }
    if payload["stop_reason"] == "refusal" {
        return Err(LlmError::Refused);
    }

    let reply: String = payload["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();

    if reply.is_empty() {
        return Err(LlmError::MalformedResponse);
    }
    Ok(reply)
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

pub async fn handle_chat(
    State(state): State<AppState>,
    Json(req): Json<ChatRequest>,
) -> Result<Json<ChatResponse>, ApiError> {
    // 1. Verify persona ownership on tomeiChain. Chat is read-only, so an
    //    unreachable chain degrades to an unverified reply — but a definitive
    //    rejection from a healthy node (e.g. persona not found) fails closed.
    let ownership_verified = match state
        .tomei
        .verify_ownership(&req.wallet_address, req.persona_token_id)
        .await
    {
        Ok(true) => true,
        Ok(false) => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                format!(
                    "wallet {} does not own persona #{}",
                    req.wallet_address, req.persona_token_id
                ),
            ));
        }
        Err(err @ TomeiClientError::Rpc { .. }) => {
            return Err(ApiError::from_chain_lookup(err, "persona lookup failed"));
        }
        Err(err) => {
            eprintln!("warning: tomeiChain unreachable, serving unverified reply: {err}");
            false
        }
    };

    // 2. Resolve the persona's on-chain personality code (template fallback).
    let personality_code = state
        .tomei
        .persona_personality(req.persona_token_id)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let personality = parse_personality(&personality_code);

    // 3. Ask the LLM for the in-character reply.
    let persona_name = format!("Persona #{}", req.persona_token_id);
    let system_prompt = personality.system_prompt(&persona_name);
    let reply = call_llm(&state.http, &state.llm, &system_prompt, &req.message)
        .await
        .map_err(|err| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("LLM request failed: {err}"),
            )
        })?;

    let channel = match &req.a2a {
        Some(envelope) => format!("a2a:{}", envelope.from.agent_id),
        None => "direct".to_string(),
    };

    Ok(Json(ChatResponse {
        session_id: req.session_id,
        persona_token_id: req.persona_token_id,
        reply,
        personality,
        channel,
        ownership_verified,
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wing_and_mbti() {
        let profile = parse_personality("4w5/INFJ");
        assert_eq!(
            (profile.enneagram_type, profile.enneagram_wing),
            (4, Some(5))
        );
        assert_eq!(profile.mbti, "INFJ");
    }

    #[test]
    fn wingless_lowercase_codes_parse() {
        let profile = parse_personality("9/istp");
        assert_eq!((profile.enneagram_type, profile.enneagram_wing), (9, None));
        assert_eq!(profile.mbti, "ISTP");
    }

    #[test]
    fn malformed_codes_fall_back_to_the_idol_template() {
        assert_eq!(parse_personality(""), PersonalityProfile::default());
        assert_eq!(parse_personality("10w2/ABCD"), PersonalityProfile::default());
    }
}
