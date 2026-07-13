//! # SoulboundPersona — tomeiChain native smart contract
//!
//! A non-transferable ("soulbound") identity token representing one AI
//! character in the SOULBOUND service. Each persona anchors:
//!
//! - **Ownership** — the account the persona is bound to, checked by the
//!   backend during the A2A handshake.
//! - **Decentralized memory** — a versioned SHA-256 root hash of the
//!   persona's off-chain memory store ([`MemoryRecord`]).
//! - **Token-bound account** — an ERC-6551-equivalent deterministic account
//!   owned by the persona itself, allowing the AI agent to hold assets and
//!   sign its own memory updates.
//!
//! Entry points follow tomeiChain's native contract convention: the runtime
//! dispatches into [`init`], [`execute`], and [`query`] with the contract's
//! storage handle and the invocation [`tomei::Env`]. The [`tomei`] module is a
//! minimal shim of the runtime API so the contract compiles and unit-tests
//! off-chain; on-chain builds link the real `tomei-sdk`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

pub mod tomei {
    //! Minimal shim of the tomeiChain contract runtime API.

    use std::collections::BTreeMap;

    /// Bech32-style tomeiChain account address.
    pub type Address = String;

    /// Invocation context supplied by the chain for every entry-point call.
    #[derive(Debug, Clone)]
    pub struct Env {
        pub chain_id: String,
        pub block_height: u64,
        pub block_time_unix: u64,
        /// Verified signer of the transaction being executed.
        pub sender: Address,
        pub contract_address: Address,
    }

    /// Contract key/value storage handle provided by the runtime.
    pub trait Storage {
        fn get(&self, key: &[u8]) -> Option<Vec<u8>>;
        fn set(&mut self, key: &[u8], value: &[u8]);
        fn remove(&mut self, key: &[u8]);
    }

    /// In-memory storage used by unit tests and local tooling.
    #[derive(Debug, Default)]
    pub struct MemStorage {
        inner: BTreeMap<Vec<u8>, Vec<u8>>,
    }

    impl Storage for MemStorage {
        fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
            self.inner.get(key).cloned()
        }

        fn set(&mut self, key: &[u8], value: &[u8]) {
            self.inner.insert(key.to_vec(), value.to_vec());
        }

        fn remove(&mut self, key: &[u8]) {
            self.inner.remove(key);
        }
    }

    /// Event emitted into the tomeiChain transaction log.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Event {
        pub kind: String,
        pub attributes: Vec<(String, String)>,
    }

    /// Successful execution result returned to the runtime.
    #[derive(Debug, Default, Clone, PartialEq, Eq)]
    pub struct Response {
        pub events: Vec<Event>,
        pub data: Option<Vec<u8>>,
    }

    impl Response {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn add_event(
            mut self,
            kind: impl Into<String>,
            attributes: Vec<(String, String)>,
        ) -> Self {
            self.events.push(Event {
                kind: kind.into(),
                attributes,
            });
            self
        }
    }
}

use tomei::{Address, Env, Response, Storage};

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum ContractError {
    AlreadyInitialized,
    NotInitialized,
    Unauthorized {
        sender: Address,
        action: &'static str,
    },
    PersonaNotFound {
        token_id: u64,
    },
    /// Personas are soulbound: transfers are rejected unconditionally.
    Soulbound,
    AccountAlreadyBound {
        token_id: u64,
    },
    InvalidMemoryHash,
    Serialization(String),
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyInitialized => write!(f, "contract is already initialized"),
            Self::NotInitialized => write!(f, "contract is not initialized"),
            Self::Unauthorized { sender, action } => {
                write!(f, "{sender} is not authorized to {action}")
            }
            Self::PersonaNotFound { token_id } => write!(f, "persona #{token_id} does not exist"),
            Self::Soulbound => write!(f, "personas are soulbound and cannot be transferred"),
            Self::AccountAlreadyBound { token_id } => {
                write!(f, "persona #{token_id} already has a bound account")
            }
            Self::InvalidMemoryHash => {
                write!(f, "memory hash must be a hex-encoded SHA-256 digest (64 hex chars)")
            }
            Self::Serialization(msg) => write!(f, "state serialization failed: {msg}"),
        }
    }
}

impl std::error::Error for ContractError {}

fn ser_err(err: serde_json::Error) -> ContractError {
    ContractError::Serialization(err.to_string())
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

const CONFIG_KEY: &[u8] = b"soulbound/config";

fn persona_key(token_id: u64) -> Vec<u8> {
    let mut key = b"soulbound/persona/".to_vec();
    key.extend_from_slice(&token_id.to_be_bytes());
    key
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub collection_name: String,
    pub symbol: String,
    /// Account allowed to mint personas and revoke abandoned ones.
    pub admin: Address,
    pub next_token_id: u64,
}

/// A non-transferable identity token representing one AI character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoulboundPersona {
    pub token_id: u64,
    /// The account this persona is soulbound to. Never changes.
    pub owner: Address,
    pub name: String,
    /// Compact personality code (e.g. `"4w5/INFJ"`) interpreted off-chain by
    /// the backend's Enneagram/MBTI engine.
    pub personality: String,
    /// Latest anchored decentralized-memory root.
    pub memory: Option<MemoryRecord>,
    /// Token-bound account (ERC-6551 equivalent): a deterministic chain
    /// account owned by the persona itself.
    pub bound_account: Option<Address>,
    pub created_at_height: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    /// Hex-encoded SHA-256 root of the persona's off-chain memory store.
    pub hash: String,
    /// Monotonically increasing update counter, starting at 1.
    pub version: u64,
    pub updated_at_height: u64,
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitMsg {
    pub collection_name: String,
    pub symbol: String,
    /// Defaults to the instantiating sender when omitted.
    pub admin: Option<Address>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExecuteMsg {
    /// Admin mints a new persona bound to `to`.
    Mint {
        to: Address,
        name: String,
        personality: String,
    },
    /// Owner — or the persona's own bound account — anchors a new memory root.
    UpdateMemoryRoot { token_id: u64, memory_hash: String },
    /// Owner derives and attaches the persona's token-bound account.
    BindAccount { token_id: u64, salt: Option<String> },
    /// Always rejected: personas are soulbound.
    Transfer { token_id: u64, to: Address },
    /// Owner or admin burns the persona.
    Revoke { token_id: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueryMsg {
    Config {},
    Persona { token_id: u64 },
    OwnerOf { token_id: u64 },
    MemoryRoot { token_id: u64 },
    BoundAccount { token_id: u64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigResponse {
    pub config: Config,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonaResponse {
    pub persona: SoulboundPersona,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnerOfResponse {
    pub token_id: u64,
    pub owner: Address,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRootResponse {
    pub token_id: u64,
    pub memory_root: Option<MemoryRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundAccountResponse {
    pub token_id: u64,
    pub bound_account: Option<Address>,
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Instantiate the collection. Called once by the tomeiChain runtime on deploy.
pub fn init(storage: &mut dyn Storage, env: &Env, msg: InitMsg) -> Result<Response, ContractError> {
    if load_config(storage).is_ok() {
        return Err(ContractError::AlreadyInitialized);
    }
    let config = Config {
        collection_name: msg.collection_name,
        symbol: msg.symbol,
        admin: msg.admin.unwrap_or_else(|| env.sender.clone()),
        next_token_id: 1,
    };
    save_config(storage, &config)?;
    Ok(Response::new().add_event(
        "soulbound/init",
        vec![
            ("collection".to_string(), config.collection_name.clone()),
            ("admin".to_string(), config.admin.clone()),
        ],
    ))
}

/// State-mutating entry point, dispatched per signed transaction.
pub fn execute(
    storage: &mut dyn Storage,
    env: &Env,
    msg: ExecuteMsg,
) -> Result<Response, ContractError> {
    match msg {
        ExecuteMsg::Mint {
            to,
            name,
            personality,
        } => exec_mint(storage, env, to, name, personality),
        ExecuteMsg::UpdateMemoryRoot {
            token_id,
            memory_hash,
        } => exec_update_memory(storage, env, token_id, memory_hash),
        ExecuteMsg::BindAccount { token_id, salt } => {
            exec_bind_account(storage, env, token_id, salt)
        }
        ExecuteMsg::Transfer { .. } => Err(ContractError::Soulbound),
        ExecuteMsg::Revoke { token_id } => exec_revoke(storage, env, token_id),
    }
}

/// Read-only entry point; returns the JSON-encoded response type for `msg`.
pub fn query(storage: &dyn Storage, msg: QueryMsg) -> Result<Vec<u8>, ContractError> {
    match msg {
        QueryMsg::Config {} => to_binary(&ConfigResponse {
            config: load_config(storage)?,
        }),
        QueryMsg::Persona { token_id } => to_binary(&PersonaResponse {
            persona: load_persona(storage, token_id)?,
        }),
        QueryMsg::OwnerOf { token_id } => {
            let persona = load_persona(storage, token_id)?;
            to_binary(&OwnerOfResponse {
                token_id,
                owner: persona.owner,
            })
        }
        QueryMsg::MemoryRoot { token_id } => {
            let persona = load_persona(storage, token_id)?;
            to_binary(&MemoryRootResponse {
                token_id,
                memory_root: persona.memory,
            })
        }
        QueryMsg::BoundAccount { token_id } => {
            let persona = load_persona(storage, token_id)?;
            to_binary(&BoundAccountResponse {
                token_id,
                bound_account: persona.bound_account,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Execute handlers
// ---------------------------------------------------------------------------

fn exec_mint(
    storage: &mut dyn Storage,
    env: &Env,
    to: Address,
    name: String,
    personality: String,
) -> Result<Response, ContractError> {
    let mut config = load_config(storage)?;
    if env.sender != config.admin {
        return Err(ContractError::Unauthorized {
            sender: env.sender.clone(),
            action: "mint",
        });
    }
    let token_id = config.next_token_id;
    config.next_token_id += 1;
    save_config(storage, &config)?;

    let persona = SoulboundPersona {
        token_id,
        owner: to.clone(),
        name,
        personality,
        memory: None,
        bound_account: None,
        created_at_height: env.block_height,
    };
    save_persona(storage, &persona)?;

    Ok(Response::new().add_event(
        "soulbound/mint",
        vec![
            ("token_id".to_string(), token_id.to_string()),
            ("owner".to_string(), to),
        ],
    ))
}

fn exec_update_memory(
    storage: &mut dyn Storage,
    env: &Env,
    token_id: u64,
    memory_hash: String,
) -> Result<Response, ContractError> {
    if !is_valid_memory_hash(&memory_hash) {
        return Err(ContractError::InvalidMemoryHash);
    }
    let mut persona = load_persona(storage, token_id)?;
    let authorized = env.sender == persona.owner
        || persona.bound_account.as_deref() == Some(env.sender.as_str());
    if !authorized {
        return Err(ContractError::Unauthorized {
            sender: env.sender.clone(),
            action: "update_memory_root",
        });
    }
    let version = persona.memory.as_ref().map(|m| m.version + 1).unwrap_or(1);
    persona.memory = Some(MemoryRecord {
        hash: memory_hash.clone(),
        version,
        updated_at_height: env.block_height,
    });
    save_persona(storage, &persona)?;

    Ok(Response::new().add_event(
        "soulbound/memory_update",
        vec![
            ("token_id".to_string(), token_id.to_string()),
            ("version".to_string(), version.to_string()),
            ("hash".to_string(), memory_hash),
        ],
    ))
}

fn exec_bind_account(
    storage: &mut dyn Storage,
    env: &Env,
    token_id: u64,
    salt: Option<String>,
) -> Result<Response, ContractError> {
    let mut persona = load_persona(storage, token_id)?;
    if env.sender != persona.owner {
        return Err(ContractError::Unauthorized {
            sender: env.sender.clone(),
            action: "bind_account",
        });
    }
    if persona.bound_account.is_some() {
        return Err(ContractError::AccountAlreadyBound { token_id });
    }
    let account =
        derive_bound_account(&env.contract_address, token_id, salt.as_deref().unwrap_or(""));
    persona.bound_account = Some(account.clone());
    save_persona(storage, &persona)?;

    Ok(Response::new().add_event(
        "soulbound/bind_account",
        vec![
            ("token_id".to_string(), token_id.to_string()),
            ("account".to_string(), account),
        ],
    ))
}

fn exec_revoke(
    storage: &mut dyn Storage,
    env: &Env,
    token_id: u64,
) -> Result<Response, ContractError> {
    let config = load_config(storage)?;
    let persona = load_persona(storage, token_id)?;
    if env.sender != persona.owner && env.sender != config.admin {
        return Err(ContractError::Unauthorized {
            sender: env.sender.clone(),
            action: "revoke",
        });
    }
    storage.remove(&persona_key(token_id));
    Ok(Response::new().add_event(
        "soulbound/revoke",
        vec![("token_id".to_string(), token_id.to_string())],
    ))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn to_binary<T: Serialize>(value: &T) -> Result<Vec<u8>, ContractError> {
    serde_json::to_vec(value).map_err(ser_err)
}

fn load_config(storage: &dyn Storage) -> Result<Config, ContractError> {
    let raw = storage.get(CONFIG_KEY).ok_or(ContractError::NotInitialized)?;
    serde_json::from_slice(&raw).map_err(ser_err)
}

fn save_config(storage: &mut dyn Storage, config: &Config) -> Result<(), ContractError> {
    storage.set(CONFIG_KEY, &serde_json::to_vec(config).map_err(ser_err)?);
    Ok(())
}

fn load_persona(storage: &dyn Storage, token_id: u64) -> Result<SoulboundPersona, ContractError> {
    let raw = storage
        .get(&persona_key(token_id))
        .ok_or(ContractError::PersonaNotFound { token_id })?;
    serde_json::from_slice(&raw).map_err(ser_err)
}

fn save_persona(storage: &mut dyn Storage, persona: &SoulboundPersona) -> Result<(), ContractError> {
    storage.set(
        &persona_key(persona.token_id),
        &serde_json::to_vec(persona).map_err(ser_err)?,
    );
    Ok(())
}

fn is_valid_memory_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Deterministic token-bound account address — the ERC-6551 registry
/// equivalent: `sha256(contract || token_id || salt)`, hex-truncated under a
/// `tomei1tba` prefix. Placeholder until tomeiChain exposes its native
/// address-derivation host function.
pub fn derive_bound_account(contract: &str, token_id: u64, salt: &str) -> Address {
    let mut hasher = Sha256::new();
    hasher.update(contract.as_bytes());
    hasher.update(token_id.to_be_bytes());
    hasher.update(salt.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("tomei1tba{}", &hex[..32])
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tomei::MemStorage;

    const ADMIN: &str = "tomei1admin";
    const ALICE: &str = "tomei1alice";
    const MALLORY: &str = "tomei1mallory";
    const CONTRACT: &str = "tomei1soulboundpersona";

    fn env_as(sender: &str) -> Env {
        Env {
            chain_id: "tomei-local-1".to_string(),
            block_height: 42,
            block_time_unix: 1_700_000_000,
            sender: sender.to_string(),
            contract_address: CONTRACT.to_string(),
        }
    }

    fn setup_with_persona() -> MemStorage {
        let mut storage = MemStorage::default();
        init(
            &mut storage,
            &env_as(ADMIN),
            InitMsg {
                collection_name: "Soulbound Personas".to_string(),
                symbol: "SBP".to_string(),
                admin: None,
            },
        )
        .unwrap();
        execute(
            &mut storage,
            &env_as(ADMIN),
            ExecuteMsg::Mint {
                to: ALICE.to_string(),
                name: "Tomei".to_string(),
                personality: "2w3/ENFJ".to_string(),
            },
        )
        .unwrap();
        storage
    }

    #[test]
    fn mint_assigns_ids_and_owner() {
        let storage = setup_with_persona();
        let raw = query(&storage, QueryMsg::OwnerOf { token_id: 1 }).unwrap();
        let owner: OwnerOfResponse = serde_json::from_slice(&raw).unwrap();
        assert_eq!(owner.owner, ALICE);
    }

    #[test]
    fn only_admin_mints() {
        let mut storage = setup_with_persona();
        let err = execute(
            &mut storage,
            &env_as(MALLORY),
            ExecuteMsg::Mint {
                to: MALLORY.to_string(),
                name: "Fake".to_string(),
                personality: "8w7/ESTP".to_string(),
            },
        )
        .unwrap_err();
        assert!(matches!(err, ContractError::Unauthorized { .. }));
    }

    #[test]
    fn transfer_is_always_rejected() {
        let mut storage = setup_with_persona();
        let err = execute(
            &mut storage,
            &env_as(ALICE),
            ExecuteMsg::Transfer {
                token_id: 1,
                to: MALLORY.to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(err, ContractError::Soulbound);
    }

    #[test]
    fn memory_updates_are_gated_and_versioned() {
        let mut storage = setup_with_persona();

        let err = execute(
            &mut storage,
            &env_as(MALLORY),
            ExecuteMsg::UpdateMemoryRoot {
                token_id: 1,
                memory_hash: "a".repeat(64),
            },
        )
        .unwrap_err();
        assert!(matches!(err, ContractError::Unauthorized { .. }));

        for hash in ["a".repeat(64), "b".repeat(64)] {
            execute(
                &mut storage,
                &env_as(ALICE),
                ExecuteMsg::UpdateMemoryRoot {
                    token_id: 1,
                    memory_hash: hash,
                },
            )
            .unwrap();
        }

        let raw = query(&storage, QueryMsg::MemoryRoot { token_id: 1 }).unwrap();
        let view: MemoryRootResponse = serde_json::from_slice(&raw).unwrap();
        let record = view.memory_root.unwrap();
        assert_eq!(record.version, 2);
        assert_eq!(record.hash, "b".repeat(64));
    }

    #[test]
    fn invalid_memory_hash_is_rejected() {
        let mut storage = setup_with_persona();
        let err = execute(
            &mut storage,
            &env_as(ALICE),
            ExecuteMsg::UpdateMemoryRoot {
                token_id: 1,
                memory_hash: "not-hex".to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(err, ContractError::InvalidMemoryHash);
    }

    #[test]
    fn bound_account_is_deterministic_and_gains_memory_agency() {
        let mut storage = setup_with_persona();
        execute(
            &mut storage,
            &env_as(ALICE),
            ExecuteMsg::BindAccount {
                token_id: 1,
                salt: None,
            },
        )
        .unwrap();

        let raw = query(&storage, QueryMsg::BoundAccount { token_id: 1 }).unwrap();
        let view: BoundAccountResponse = serde_json::from_slice(&raw).unwrap();
        let account = view.bound_account.unwrap();
        assert_eq!(account, derive_bound_account(CONTRACT, 1, ""));

        // Re-binding is rejected.
        let err = execute(
            &mut storage,
            &env_as(ALICE),
            ExecuteMsg::BindAccount {
                token_id: 1,
                salt: None,
            },
        )
        .unwrap_err();
        assert_eq!(err, ContractError::AccountAlreadyBound { token_id: 1 });

        // The persona's own account may anchor memory (ERC-6551-style agency).
        execute(
            &mut storage,
            &env_as(&account),
            ExecuteMsg::UpdateMemoryRoot {
                token_id: 1,
                memory_hash: "c".repeat(64),
            },
        )
        .unwrap();
    }
}
