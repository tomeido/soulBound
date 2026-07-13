# SOULBOUND — A2A MVP Pipeline

This document describes the complete Agent-to-Agent / App-to-App (A2A) MVP
pipeline, end to end:

```
┌────────────────────┐
│ 1. App/Agent       │  AgentMessage envelope (a2a_protocol)
│    Initiate        │  kind: handshake_request | chat | memory_sync
└─────────┬──────────┘
          ▼
┌────────────────────┐  IdentityHandshake: wallet signature + nonce
│ 2. Handshake via   │  Backend queries SoulboundPersona.owner_of over
│    tomeiChain      │  tomeiChain RPC → session is bound to a persona
└─────────┬──────────┘
          ▼
┌────────────────────┐  POST /api/v1/chat (Axum)
│ 3. Rust Backend    │  Routes traffic, enforces ownership, tracks the
│    (Axum)          │  session ↔ persona binding
└─────────┬──────────┘
          ▼
┌────────────────────┐  Personality: Enneagram/MBTI code from chain →
│ 4. LLM Processing  │  system prompt; memory roots anchored on-chain
│    (Memory &       │  for verification; reqwest → Messages API
│    Personality)    │
└─────────┬──────────┘
          ▼
┌────────────────────┐  UpdateMemoryRoot { token_id, memory_hash }
│ 5. State Update on │  New memory root anchored + versioned on the
│    tomeiChain      │  SoulboundPersona contract
└────────────────────┘
```

## Stage 1 — App/Agent Initiate

Any participant (companion app, idol front-end, another persona's agent
runtime) starts an exchange by constructing an `AgentMessage` from
`a2a_protocol`:

- `from` / `to` are `AgentIdentity` values — an `agent_id`, a role
  (`user | companion | idol | service`), and optionally the tomeiChain wallet
  and `SoulboundPersona` token backing that identity.
- `body` is either plain `text`, a `handshake`, or an `encrypted` context
  blob (`EncryptedContext`) when agents relay private memory through
  untrusted hops.
- The sender signs `AgentMessage::signing_payload()` (the envelope minus the
  signature field, canonical JSON) with its wallet key.

Because apps and agents share one envelope type, app-to-app and
agent-to-agent traffic flow through the same pipeline.

## Stage 2 — Handshake via tomeiChain

The first message of a session carries an `IdentityHandshake`:

| Field | Purpose |
|---|---|
| `wallet_address`, `chain_id` | Which tomeiChain account is authenticating |
| `persona_token_id` | The `SoulboundPersona` the session will address |
| `nonce`, `issued_at_unix`, `expires_at_unix` | Replay protection window |
| `signature` | Wallet signature over the canonical payload |

The backend (MVP: `TomeiClient::verify_ownership`) resolves the handshake
against chain state — `owner_of(token_id)` on the `SoulboundPersona`
contract — so a session can only be opened by the wallet the persona is
soulbound to. Signature verification against tomeiChain's key scheme is
stubbed in the MVP.

## Stage 3 — Rust Backend (Axum)

`backend/` exposes the pipeline over HTTP:

| Route | Role in the pipeline |
|---|---|
| `POST /api/v1/chat` | Stages 3–4: ownership check → personality → LLM |
| `GET /api/v1/persona/{id}/memory` | Read the anchored memory root |
| `POST /api/v1/persona/{id}/memory` | Stage 5: anchor a new memory root |
| `GET /health` | Liveness |

Chat is read-only, so an unreachable chain degrades gracefully (the reply is
marked `ownership_verified: false`). Memory anchoring mutates chain state and
therefore fails closed.

## Stage 4 — LLM Processing (Memory & Personality)

- **Personality** — each persona stores a compact code on-chain (e.g.
  `"4w5/INFJ"`). `parse_personality` expands it into an Enneagram/MBTI
  profile template (type, wing, speech style, core values) and renders the
  in-character system prompt. The MVP ships one tuned template with parsing;
  per-type tuning comes later.
- **Memory** — conversation memory lives off-chain (client- or home-server
  side). Its SHA-256 root is anchored on-chain, so any agent receiving an
  `EncryptedContext` can check `context_hash` against the persona's anchored
  root before trusting it. The chat path does not yet inject memory context
  into the prompt (see MVP status).
- **LLM** — `call_llm` POSTs a single-turn request to an
  Anthropic-Messages-compatible endpoint via reqwest (configurable through
  `LLM_API_URL` / `LLM_MODEL`). Without an API key it returns stub replies so
  the whole pipeline runs offline; https endpoints need the opt-in `tls`
  build feature.

## Stage 5 — State Update on tomeiChain

After a session produces new memory, the client (or backend) hashes the
updated memory store and submits `UpdateMemoryRoot { token_id, memory_hash }`.
The contract:

1. validates the hash shape (64 hex chars),
2. authorizes the sender — the owner **or the persona's own token-bound
   account**, so autonomous agents can persist their own memories,
3. bumps `MemoryRecord.version` and records the block height,
4. emits a `soulbound/memory_update` event that other agents can subscribe to
   (→ `MessageKind::StateNotification` back at Stage 1).

## On-chain model (`contracts/`)

`SoulboundPersona` state per token:

| Field | Notes |
|---|---|
| `owner` | Soulbound: `Transfer` is rejected unconditionally |
| `personality` | Enneagram/MBTI code interpreted off-chain |
| `memory` | `Option<MemoryRecord { hash, version, updated_at_height }>` |
| `bound_account` | ERC-6551-equivalent deterministic account (`BindAccount`) |

Entry points: `init` (collection config + admin), `execute`
(`Mint | UpdateMemoryRoot | BindAccount | Transfer | Revoke`), `query`
(`Config | Persona | OwnerOf | MemoryRoot | BoundAccount`).

## Trust & security model

The payload types carry everything these properties need; enforcement that is
not yet wired up is tracked in the MVP status table below.

- **Replay protection** — handshake nonces are designed to be single-use
  within an expiry window, and envelopes carry timestamps plus wallet
  signatures over the canonical payload.
- **Memory integrity** — agents can verify received context hashes against
  the on-chain memory root before use.
- **Confidentiality** — `EncryptedContext` keeps plaintext memory off relays;
  only the addressed agent can open it.
- **Key hygiene** — `TOMEI_PRIVATE_KEY` is a hot relay key for the backend's
  own transactions only; user wallets never leave their apps, so state
  updates are attributed to their verified `sender` and (post-MVP) relayed
  with the sender's own signature.

## MVP status

| Piece | Status |
|---|---|
| Workspace, crates, routes, contract entry points | ✅ implemented (this repo) |
| Ownership check over RPC, personality parsing, LLM wrapper | ✅ implemented, ready for a live node/key (https endpoints need the `tls` build feature) |
| Handshake endpoint & verification (signatures, nonce replay, expiry) | 🔲 stub — types ready, needs tomeiChain key scheme |
| Transaction signing (`tomei_sendTransaction`) | 🔲 stub — verified sender attached, broadcast unsigned; real flow relays a wallet-signed tx |
| Memory context injection into chat prompts | 🔲 not wired — anchoring/verification only |
| Encrypted memory sync between agents | 🔲 types defined, transport not wired |
| Per-personality tuned templates | 🔲 single default template |
