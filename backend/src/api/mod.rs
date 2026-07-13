//! HTTP API surface for the SOULBOUND backend.

pub mod chat;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::blockchain::tomei_client::TomeiClientError;
use chat::ApiError;

#[derive(Debug, Serialize)]
pub struct MemoryRootView {
    pub token_id: u64,
    /// Hex-encoded SHA-256 root, or null when nothing is anchored yet.
    pub memory_root: Option<String>,
}

/// `GET /api/v1/persona/{token_id}/memory`
pub async fn get_memory_root(
    State(state): State<AppState>,
    Path(token_id): Path<u64>,
) -> Result<Json<MemoryRootView>, ApiError> {
    let memory_root = state
        .tomei
        .memory_root(token_id)
        .await
        .map_err(|err| ApiError::from_chain_lookup(err, "tomeiChain query failed"))?;
    Ok(Json(MemoryRootView {
        token_id,
        memory_root,
    }))
}

#[derive(Debug, Deserialize)]
pub struct MemoryCommitRequest {
    pub wallet_address: String,
    /// Hex-encoded SHA-256 root of the persona's off-chain memory store.
    pub memory_hash: String,
}

#[derive(Debug, Serialize)]
pub struct MemoryCommitResponse {
    pub token_id: u64,
    pub tx_hash: String,
}

/// `POST /api/v1/persona/{token_id}/memory` — anchor a new memory root on
/// tomeiChain. Unlike chat, this mutates chain state, so an unreachable chain
/// fails closed.
pub async fn commit_memory_root(
    State(state): State<AppState>,
    Path(token_id): Path<u64>,
    Json(req): Json<MemoryCommitRequest>,
) -> Result<Json<MemoryCommitResponse>, ApiError> {
    let is_hex_sha256 =
        req.memory_hash.len() == 64 && req.memory_hash.bytes().all(|b| b.is_ascii_hexdigit());
    if !is_hex_sha256 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "memory_hash must be a hex-encoded SHA-256 digest (64 hex chars)",
        ));
    }

    match state
        .tomei
        .verify_ownership(&req.wallet_address, token_id)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                format!(
                    "wallet {} does not own persona #{token_id}",
                    req.wallet_address
                ),
            ));
        }
        Err(err) => {
            return Err(ApiError::from_chain_lookup(
                err,
                "tomeiChain ownership check failed",
            ));
        }
    }

    let tx_hash = state
        .tomei
        .submit_memory_update(&req.wallet_address, token_id, &req.memory_hash)
        .await
        .map_err(|err| match &err {
            // A healthy node relaying a contract rejection is the caller's
            // problem, not an upstream outage.
            TomeiClientError::Rpc { .. } => ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("tomeiChain rejected the update: {err}"),
            ),
            _ => ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("tomeiChain submit failed: {err}"),
            ),
        })?;

    Ok(Json(MemoryCommitResponse { token_id, tx_hash }))
}
