//! # a2a_protocol — SOULBOUND shared A2A library
//!
//! Standard data payloads for Agent-to-Agent and App-to-App communication in
//! the SOULBOUND service. Every party in the pipeline (companion apps, agent
//! runtimes, the Axum backend) exchanges these types as JSON:
//!
//! - [`AgentMessage`] — the transport envelope for any A2A exchange.
//! - [`IdentityHandshake`] — wallet-backed authentication, anchored to a
//!   tomeiChain address and (optionally) a `SoulboundPersona` token.
//! - [`EncryptedContext`] — sealed conversation/memory context so agents can
//!   relay private state through untrusted hops.
//!
//! Signing and encryption are performed by the caller with their tomeiChain
//! wallet key; this crate only defines canonical byte layouts.

use serde::{Deserialize, Serialize};

/// Version negotiated during the handshake and stamped on every envelope.
pub const PROTOCOL_VERSION: &str = "0.1.0";

// ---------------------------------------------------------------------------
// Identities
// ---------------------------------------------------------------------------

/// One endpoint of an A2A exchange — an end user, an AI persona, or a service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIdentity {
    /// Stable identifier within the SOULBOUND network (e.g. `"tomei.idol.01"`).
    pub agent_id: String,
    pub role: AgentRole,
    /// tomeiChain wallet backing this identity, when it has one.
    pub wallet_address: Option<String>,
    /// `SoulboundPersona` token this agent embodies, when it is an AI character.
    pub persona_token_id: Option<u64>,
    /// Originating application, for app-to-app flows.
    pub app_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    /// A human end user acting through a wallet-holding app.
    User,
    /// A personal AI companion persona.
    Companion,
    /// A public-facing virtual idol persona.
    Idol,
    /// Infrastructure services (indexers, relays, moderation).
    Service,
}

// ---------------------------------------------------------------------------
// Message envelope
// ---------------------------------------------------------------------------

/// Transport envelope for all A2A traffic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentMessage {
    /// Caller-assigned unique id (UUID/ULID recommended).
    pub id: String,
    pub protocol_version: String,
    /// Conversation/session correlation id shared by both parties.
    pub session_id: String,
    pub from: AgentIdentity,
    pub to: AgentIdentity,
    pub kind: MessageKind,
    pub body: MessageBody,
    pub sent_at_unix: u64,
    /// Hex-encoded wallet signature over [`AgentMessage::signing_payload`].
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// Conversational turn between a user/agent and a persona.
    Chat,
    /// First leg of app-to-app wallet authentication.
    HandshakeRequest,
    /// Counter-signature completing the handshake.
    HandshakeAck,
    /// Exchange of encrypted memory context between agents.
    MemorySync,
    /// Notification that on-chain persona state changed (memory root, binding).
    StateNotification,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageBody {
    Text { content: String },
    Handshake(IdentityHandshake),
    Encrypted(EncryptedContext),
}

impl AgentMessage {
    /// Build an unsigned chat message. The caller assigns `id` and signs
    /// [`Self::signing_payload`] with its wallet key before dispatch.
    pub fn chat(
        id: impl Into<String>,
        session_id: impl Into<String>,
        from: AgentIdentity,
        to: AgentIdentity,
        content: impl Into<String>,
        sent_at_unix: u64,
    ) -> Self {
        Self {
            id: id.into(),
            protocol_version: PROTOCOL_VERSION.to_string(),
            session_id: session_id.into(),
            from,
            to,
            kind: MessageKind::Chat,
            body: MessageBody::Text {
                content: content.into(),
            },
            sent_at_unix,
            signature: None,
        }
    }

    /// Canonical bytes to sign: the JSON encoding of the envelope with the
    /// `signature` field removed and object keys sorted (serde_json's default
    /// `Map` is ordered, so the output is deterministic).
    pub fn signing_payload(&self) -> String {
        let mut value = serde_json::to_value(self).expect("AgentMessage always serializes");
        if let Some(object) = value.as_object_mut() {
            object.remove("signature");
        }
        value.to_string()
    }
}

// ---------------------------------------------------------------------------
// Identity handshake (app-to-app wallet authentication)
// ---------------------------------------------------------------------------

/// Wallet-backed authentication payload.
///
/// The initiating app proves control of `wallet_address` by signing
/// [`Self::signing_payload`]; the backend then checks persona ownership
/// against the `SoulboundPersona` contract on tomeiChain before opening a
/// session. The `nonce` + expiry window prevents replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IdentityHandshake {
    pub wallet_address: String,
    /// tomeiChain chain id the wallet lives on (e.g. `"tomei-local-1"`).
    pub chain_id: String,
    /// Persona the session will address, if already known.
    pub persona_token_id: Option<u64>,
    pub app_id: String,
    /// Single-use random challenge issued by the responder.
    pub nonce: String,
    pub issued_at_unix: u64,
    pub expires_at_unix: u64,
    /// Hex-encoded wallet signature over [`Self::signing_payload`].
    pub signature: String,
}

impl IdentityHandshake {
    /// Canonical bytes the wallet signs: everything except `signature`.
    pub fn signing_payload(&self) -> String {
        let mut value = serde_json::to_value(self).expect("IdentityHandshake always serializes");
        if let Some(object) = value.as_object_mut() {
            object.remove("signature");
        }
        value.to_string()
    }

    pub fn is_expired(&self, now_unix: u64) -> bool {
        now_unix >= self.expires_at_unix
    }
}

// ---------------------------------------------------------------------------
// Encrypted context
// ---------------------------------------------------------------------------

/// Sealed conversation/memory context exchanged between agents.
///
/// The plaintext never touches relays: only the recipient (key-agreement via
/// `sender_public_key`) can open it, while `context_hash` lets anyone verify
/// the payload against the memory root anchored on tomeiChain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncryptedContext {
    pub scheme: EncryptionScheme,
    /// Base64-encoded ephemeral public key of the sender.
    pub sender_public_key: String,
    /// Base64-encoded AEAD nonce.
    pub nonce: String,
    /// Base64-encoded ciphertext.
    pub ciphertext: String,
    /// Hex-encoded SHA-256 of the plaintext, comparable against the
    /// `SoulboundPersona` memory root on tomeiChain.
    pub context_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncryptionScheme {
    X25519ChaCha20Poly1305,
    Aes256Gcm,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(agent_id: &str, role: AgentRole) -> AgentIdentity {
        AgentIdentity {
            agent_id: agent_id.to_string(),
            role,
            wallet_address: Some(format!("tomei1{agent_id}")),
            persona_token_id: Some(1),
            app_id: Some("soulbound-app".to_string()),
        }
    }

    #[test]
    fn agent_message_round_trips_through_json() {
        let msg = AgentMessage::chat(
            "msg-001",
            "session-abc",
            identity("user", AgentRole::User),
            identity("tomei", AgentRole::Companion),
            "Good morning!",
            1_700_000_000,
        );
        let encoded = serde_json::to_string(&msg).unwrap();
        let decoded: AgentMessage = serde_json::from_str(&encoded).unwrap();
        assert_eq!(msg, decoded);
    }

    #[test]
    fn signing_payload_is_stable_and_excludes_the_signature() {
        let mut msg = AgentMessage::chat(
            "msg-002",
            "session-abc",
            identity("user", AgentRole::User),
            identity("tomei", AgentRole::Idol),
            "Sign me",
            1_700_000_000,
        );
        let unsigned = msg.signing_payload();
        msg.signature = Some("deadbeef".to_string());
        assert_eq!(msg.signing_payload(), unsigned);
        assert!(!unsigned.contains("deadbeef"));
    }

    #[test]
    fn handshake_expiry_window() {
        let handshake = IdentityHandshake {
            wallet_address: "tomei1user".to_string(),
            chain_id: "tomei-local-1".to_string(),
            persona_token_id: Some(1),
            app_id: "soulbound-app".to_string(),
            nonce: "6f1d2c3b".to_string(),
            issued_at_unix: 1_700_000_000,
            expires_at_unix: 1_700_000_600,
            signature: "ed25519sig".to_string(),
        };
        assert!(!handshake.is_expired(1_700_000_300));
        assert!(handshake.is_expired(1_700_000_600));
        assert!(!handshake.signing_payload().contains("ed25519sig"));
    }
}
