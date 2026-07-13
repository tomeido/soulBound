# SOULBOUND

Rust-native monorepo for **SOULBOUND**, an AI Companion & Virtual Idol service
built around an A2A (Agent-to-Agent / App-to-App) MVP framework and optimized
for **tomeiChain** — a personal home-server blockchain with a native Rust
contract runtime.

Every AI character in SOULBOUND is anchored on-chain as a **SoulboundPersona**:
a non-transferable identity token that records who the persona belongs to, a
versioned hash of its decentralized memory, and an ERC-6551-equivalent
token-bound account that lets the persona act as its own on-chain agent.

## 한국어 안내

SOULBOUND는 개인 홈서버 체인 **tomeiChain** 위에서 동작하는 AI 컴패니언 /
버추얼 아이돌 서비스의 Rust 모노레포입니다. 모든 AI 캐릭터는 양도 불가능한
**SoulboundPersona** 토큰으로 체인에 고정되며, 소유자·기억(메모리) 해시·
토큰 바운드 계정(ERC-6551 상당)을 함께 기록합니다.

- `backend/` — Axum HTTP 서버: 채팅 API(에니어그램/MBTI 성격 엔진 + LLM 래퍼),
  메모리 루트 앵커링, tomeiChain JSON-RPC 클라이언트
- `contracts/` — tomeiChain 네이티브 Rust 컨트랙트(`init`/`execute`/`query`)
- `a2a_protocol/` — 에이전트 간(A2A) 공용 메시지 타입 라이브러리
- `shared/architecture.md` — A2A 파이프라인 전체 설계 문서

실행 방법: `cp .env.example .env` 후 `cargo run -p soulbound-backend`.
tomeiChain 노드나 LLM API 키가 없어도 오프라인 스텁 모드로 동작합니다.
https LLM 엔드포인트를 쓰려면 `--features tls` 빌드가 필요합니다(아래 참고).

## Architecture

| Crate / dir | Kind | Purpose |
|---|---|---|
| [`backend/`](backend/) | Axum binary | HTTP API: chat pipeline (personality engine + LLM wrapper) and memory anchoring, backed by a tomeiChain JSON-RPC client |
| [`contracts/`](contracts/) | Rust library (`cdylib` + `rlib`) | `SoulboundPersona` — tomeiChain-native contract with `init`/`execute`/`query` entry points, memory hash mapping, and token-bound accounts |
| [`a2a_protocol/`](a2a_protocol/) | Rust library | Shared A2A payloads: `AgentMessage`, `IdentityHandshake`, `EncryptedContext` |
| [`shared/`](shared/) | Docs | [`architecture.md`](shared/architecture.md) — the full A2A MVP pipeline |

### The A2A flow

```
App/Agent Initiate → Handshake via tomeiChain → Rust Backend (Axum)
                   → LLM Processing (Memory & Personality) → State Update on tomeiChain
```

1. An app or agent opens a session with an `AgentMessage` carrying an
   `IdentityHandshake` (wallet signature + nonce).
2. The backend verifies persona ownership against the `SoulboundPersona`
   contract over tomeiChain RPC.
3. `POST /api/v1/chat` resolves the persona's Enneagram/MBTI profile and asks
   the LLM for an in-character reply.
4. New conversation memory is hashed off-chain and anchored back on-chain via
   `POST /api/v1/persona/{id}/memory` (`UpdateMemoryRoot`).

The stage-by-stage version, including trust boundaries and what is still
stubbed, lives in [`shared/architecture.md`](shared/architecture.md).

### tomeiChain integration

- **Native Rust contracts** — `contracts/` targets tomeiChain's contract
  convention directly: typed `init`/`execute`/`query` entry points dispatched
  by the runtime. A small `tomei` shim module keeps the contract compilable
  and unit-testable off-chain until the real `tomei-sdk` is linked.
- **Soulbound semantics** — `Transfer` is rejected unconditionally; personas
  are permanently bound to their owner.
- **Decentralized memory** — conversation memory lives off-chain; only its
  SHA-256 root is anchored, versioned per update, so any agent can verify the
  context it receives.
- **Token-bound accounts** — `BindAccount` derives a deterministic account
  (ERC-6551 equivalent) that the persona itself controls, and that account is
  authorized to anchor its own memory updates.

## Quickstart

Requires a recent stable Rust toolchain (edition 2024, i.e. rustc 1.85+).

```sh
cp .env.example .env         # fill in TOMEI_* / LLM_* values as needed
cargo build --workspace
cargo test --workspace
cargo run -p soulbound-backend
```

The backend starts without a running tomeiChain node or an LLM key: ownership
checks degrade to unverified replies and the LLM wrapper returns offline stub
text until `LLM_API_KEY` is set.

Live replies against an **https** LLM endpoint (like the default
`api.anthropic.com`) additionally need the TLS build — it is opt-in so the
default build stays pure Rust with no C toolchain requirement:

```sh
cargo run -p soulbound-backend --features tls
```

### Try it

```sh
curl localhost:8080/health

curl -X POST localhost:8080/api/v1/chat \
  -H 'content-type: application/json' \
  -d '{
        "session_id": "session-1",
        "persona_token_id": 1,
        "wallet_address": "tomei1alice",
        "message": "Good morning!"
      }'

curl localhost:8080/api/v1/persona/1/memory

curl -X POST localhost:8080/api/v1/persona/1/memory \
  -H 'content-type: application/json' \
  -d '{
        "wallet_address": "tomei1alice",
        "memory_hash": "'"$(head -c 32 /dev/urandom | sha256sum | cut -d' ' -f1)"'"
      }'
```

## Layout

```
soulBound/
├── Cargo.toml              # workspace root
├── .env.example
├── a2a_protocol/           # shared A2A payload types
│   └── src/lib.rs
├── backend/                # Axum server
│   └── src/
│       ├── main.rs
│       ├── api/
│       │   ├── mod.rs      # memory anchoring endpoints
│       │   └── chat.rs     # chat handler, personality stub, LLM wrapper
│       └── blockchain/
│           ├── mod.rs
│           └── tomei_client.rs  # tomeiChain JSON-RPC client
├── contracts/              # SoulboundPersona (tomeiChain native contract)
│   └── src/lib.rs
└── shared/
    └── architecture.md     # A2A MVP pipeline
```
