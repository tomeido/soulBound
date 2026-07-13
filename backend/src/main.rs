//! SOULBOUND backend — Axum server fronting the A2A MVP pipeline.
//!
//! Routes:
//! - `GET  /health` — liveness probe
//! - `POST /api/v1/chat` — user/agent chat (personality engine + LLM)
//! - `GET  /api/v1/persona/{token_id}/memory` — read the anchored memory root
//! - `POST /api/v1/persona/{token_id}/memory` — anchor a new memory root on-chain

mod api;
mod blockchain;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};

use api::chat::LlmConfig;
use blockchain::tomei_client::TomeiClient;

#[derive(Clone)]
pub struct AppState {
    pub http: reqwest::Client,
    pub tomei: Arc<TomeiClient>,
    pub llm: Arc<LlmConfig>,
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let http = reqwest::Client::new();
    let tomei = match TomeiClient::from_env(http.clone()) {
        Ok(client) => Arc::new(client),
        Err(err) => {
            eprintln!("failed to configure tomeiChain client: {err}");
            eprintln!("hint: copy .env.example to .env and fill in the TOMEI_* values");
            std::process::exit(1);
        }
    };
    let llm = Arc::new(LlmConfig::from_env());

    let state = AppState { http, tomei, llm };

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/v1/chat", post(api::chat::handle_chat))
        .route(
            "/api/v1/persona/{token_id}/memory",
            get(api::get_memory_root).post(api::commit_memory_root),
        )
        .with_state(state);

    let addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("failed to bind {addr}: {err}"));
    println!("SOULBOUND backend listening on http://{addr}");
    axum::serve(listener, app).await.expect("server error");
}

async fn health() -> &'static str {
    "ok"
}
