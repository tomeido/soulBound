//! Minimal JSON-RPC client for tomeiChain.
//!
//! Stub for the MVP: speaks a small JSON-RPC 2.0 dialect (`tomei_queryContract`,
//! `tomei_sendTransaction`) against the home-server node and knows how to wrap
//! `SoulboundPersona` contract queries. Transaction signing is left as a TODO
//! until tomeiChain's signer crate is published.

use std::fmt;

use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct TomeiClient {
    rpc_url: String,
    chain_id: String,
    /// Deployed `SoulboundPersona` contract address.
    contract_address: String,
    /// Hot key for signing state-update transactions. Optional so read-only
    /// deployments can run without signing material.
    private_key: Option<String>,
    http: reqwest::Client,
}

#[derive(Debug)]
pub enum TomeiClientError {
    MissingEnv(&'static str),
    Http(reqwest::Error),
    Rpc { code: i64, message: String },
    MalformedResponse(&'static str),
}

impl fmt::Display for TomeiClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv(var) => write!(f, "missing required environment variable {var}"),
            Self::Http(err) => write!(f, "tomeiChain RPC transport error: {err}"),
            Self::Rpc { code, message } => write!(f, "tomeiChain RPC error {code}: {message}"),
            Self::MalformedResponse(what) => {
                write!(f, "malformed tomeiChain RPC response: {what}")
            }
        }
    }
}

impl std::error::Error for TomeiClientError {}

impl TomeiClient {
    pub fn from_env(http: reqwest::Client) -> Result<Self, TomeiClientError> {
        let rpc_url = std::env::var("TOMEI_CHAIN_RPC_URL")
            .map_err(|_| TomeiClientError::MissingEnv("TOMEI_CHAIN_RPC_URL"))?;
        let chain_id = std::env::var("TOMEI_CHAIN_ID")
            .map_err(|_| TomeiClientError::MissingEnv("TOMEI_CHAIN_ID"))?;
        let contract_address = std::env::var("TOMEI_CONTRACT_ADDRESS")
            .unwrap_or_else(|_| "tomei1soulboundpersona".to_string());
        let private_key = std::env::var("TOMEI_PRIVATE_KEY")
            .ok()
            .filter(|key| !key.is_empty());
        Ok(Self {
            rpc_url,
            chain_id,
            contract_address,
            private_key,
            http,
        })
    }

    /// Single JSON-RPC 2.0 round trip against the tomeiChain node.
    async fn rpc(&self, method: &str, params: Value) -> Result<Value, TomeiClientError> {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let response: Value = self
            .http
            .post(&self.rpc_url)
            .json(&request)
            .send()
            .await
            .map_err(TomeiClientError::Http)?
            .json()
            .await
            .map_err(TomeiClientError::Http)?;

        if let Some(err) = response.get("error").filter(|e| !e.is_null()) {
            return Err(TomeiClientError::Rpc {
                code: err["code"].as_i64().unwrap_or(0),
                message: err["message"]
                    .as_str()
                    .unwrap_or("unknown RPC error")
                    .to_string(),
            });
        }
        response
            .get("result")
            .cloned()
            .ok_or(TomeiClientError::MalformedResponse("missing `result`"))
    }

    /// Wrap a `SoulboundPersona` `QueryMsg` in a `tomei_queryContract` call.
    async fn query_contract(&self, query: Value) -> Result<Value, TomeiClientError> {
        self.rpc(
            "tomei_queryContract",
            json!({
                "contract": self.contract_address,
                "query": query,
            }),
        )
        .await
    }

    /// True when `wallet_address` owns the persona (contract `owner_of` query).
    pub async fn verify_ownership(
        &self,
        wallet_address: &str,
        token_id: u64,
    ) -> Result<bool, TomeiClientError> {
        let result = self
            .query_contract(json!({ "type": "owner_of", "token_id": token_id }))
            .await?;
        Ok(result["owner"].as_str() == Some(wallet_address))
    }

    /// The persona's personality code (e.g. `"4w5/INFJ"`), if the persona exists.
    pub async fn persona_personality(
        &self,
        token_id: u64,
    ) -> Result<Option<String>, TomeiClientError> {
        let result = self
            .query_contract(json!({ "type": "persona", "token_id": token_id }))
            .await?;
        Ok(result["persona"]["personality"].as_str().map(str::to_owned))
    }

    /// Latest anchored decentralized-memory root hash for the persona.
    pub async fn memory_root(&self, token_id: u64) -> Result<Option<String>, TomeiClientError> {
        let result = self
            .query_contract(json!({ "type": "memory_root", "token_id": token_id }))
            .await?;
        Ok(result["memory_root"]["hash"].as_str().map(str::to_owned))
    }

    /// Broadcast an `update_memory_root` execute message on behalf of
    /// `sender` (the verified persona owner or bound account, which the
    /// contract checks against `env.sender`); returns the tx hash.
    ///
    /// Stub: the payload carries the sender but is broadcast unsigned. The
    /// real flow relays a transaction already signed by the sender's wallet —
    /// user keys never leave their apps — with `private_key` covering only
    /// the backend's relay fee once tomeiChain's signer crate lands.
    pub async fn submit_memory_update(
        &self,
        sender: &str,
        token_id: u64,
        memory_hash: &str,
    ) -> Result<String, TomeiClientError> {
        let _relay_key = self
            .private_key
            .as_deref()
            .ok_or(TomeiClientError::MissingEnv("TOMEI_PRIVATE_KEY"))?;

        let result = self
            .rpc(
                "tomei_sendTransaction",
                json!({
                    "chain_id": self.chain_id,
                    "contract": self.contract_address,
                    "sender": sender,
                    "msg": {
                        "type": "update_memory_root",
                        "token_id": token_id,
                        "memory_hash": memory_hash,
                    },
                }),
            )
            .await?;
        result["tx_hash"]
            .as_str()
            .map(str::to_owned)
            .ok_or(TomeiClientError::MalformedResponse("missing `tx_hash`"))
    }
}
