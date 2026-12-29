//! The adapter's events, and their emission as Anchor CPI events.
//!
//! Program logs are truncated by the runtime at 10 KB per transaction, so an
//! event carried in a log line can be lost while the settlement succeeds.
//! A CPI event is the instruction data of a self-invocation; it is part of the
//! transaction and cannot be truncated. The adapter emits from free functions
//! that have no `ctx` in scope, so this module performs the same invocation
//! Anchor's `emit_cpi!` macro expands to, with the authority captured once per
//! instruction.

use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_lang::solana_program::program::invoke_signed;

use crate::state::DELETION_CRITERION_NEVER;
use crate::U256;

/// Instruction data of a CPI event: Anchor's event tag, then the event's own
/// discriminator and Borsh body. The body is measured first and then written
/// into a buffer of exactly that size: the BPF bump allocator never frees a
/// grown-out buffer, and the counting pass costs fewer compute units than the
/// reallocations of a growing one.
pub fn event_instruction_data<E: anchor_lang::Event>(event: &E) -> Result<Vec<u8>> {
    let mut data = Vec::with_capacity(
        anchor_lang::event::EVENT_IX_TAG_LE.len()
            + E::DISCRIMINATOR.len()
            + borsh::object_length(event)?,
    );
    data.extend_from_slice(anchor_lang::event::EVENT_IX_TAG_LE);
    data.extend_from_slice(E::DISCRIMINATOR);
    event.serialize(&mut data)?;
    Ok(data)
}

/// The event authority PDA, as `#[event_cpi]` validates it.
pub struct EventCpi<'info> {
    pub authority: AccountInfo<'info>,
}

impl EventCpi<'_> {
    /// Emit one event as a self-invocation signed by the event authority.
    pub fn emit<E: anchor_lang::Event>(&self, event: &E) -> Result<()> {
        let ix = Instruction {
            program_id: crate::ID,
            accounts: vec![AccountMeta::new_readonly(*self.authority.key, true)],
            data: event_instruction_data(event)?,
        };
        invoke_signed(
            &ix,
            std::slice::from_ref(&self.authority),
            &[&[b"__event_authority", &[crate::EVENT_AUTHORITY_AND_BUMP.1]]],
        )
        .map_err(Error::from)
    }
}

/// An event's discriminator: the first 8 bytes of
/// `sha256("event:" ++ signature)`, where the signature is the event's name
/// followed by its field types in order, as [`idl_event_signature`] spells
/// them. A change to the name or to any field's type changes the
/// discriminator, so a consumer never decodes one layout as another.
pub const fn event_discriminator(signature: &str) -> [u8; 8] {
    let hash = sha2_const_stable::Sha256::new()
        .update(b"event:")
        .update(signature.as_bytes())
        .finalize();
    let [a, b, c, d, e, f, g, h, ..] = hash;
    [a, b, c, d, e, f, g, h]
}

/// The signature of `event` in `idl`: its name, then the types of its fields
/// in order, comma-separated in parentheses. A primitive is spelled by its
/// IDL name; `option<T>`, `vec<T>` and `[T;N]` by their element types; a
/// defined alias by its target; a defined struct by its name and its fields'
/// types, as an event. Any other type panics.
#[cfg(feature = "idl-build")]
pub fn idl_event_signature(idl: &anchor_lang::idl::types::Idl, event: &str) -> String {
    use anchor_lang::idl::types::{
        Idl, IdlArrayLen, IdlDefinedFields, IdlType, IdlTypeDef, IdlTypeDefTy,
    };

    fn type_def<'a>(idl: &'a Idl, name: &str) -> &'a IdlTypeDef {
        idl.types
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("the IDL defines no type {name}"))
    }

    fn struct_sig(idl: &Idl, event: &str, def: &IdlTypeDef) -> String {
        let types: Vec<String> = match &def.ty {
            IdlTypeDefTy::Struct { fields: None } => Vec::new(),
            IdlTypeDefTy::Struct {
                fields: Some(IdlDefinedFields::Named(fields)),
            } => fields
                .iter()
                .map(|f| ty(idl, event, &f.name, &f.ty))
                .collect(),
            IdlTypeDefTy::Struct {
                fields: Some(IdlDefinedFields::Tuple(types)),
            } => types
                .iter()
                .enumerate()
                .map(|(i, t)| ty(idl, event, &i.to_string(), t))
                .collect(),
            other => panic!(
                "event {event}: type {} is {other:?}, which the signature spelling does not cover",
                def.name
            ),
        };
        format!("{}({})", def.name, types.join(","))
    }

    fn ty(idl: &Idl, event: &str, field: &str, t: &IdlType) -> String {
        let uncovered = || -> ! {
            panic!(
                "event {event}: field {field} has type {t:?}, which the signature spelling does not cover"
            )
        };
        match t {
            IdlType::Bool => "bool".into(),
            IdlType::U8 => "u8".into(),
            IdlType::I8 => "i8".into(),
            IdlType::U16 => "u16".into(),
            IdlType::I16 => "i16".into(),
            IdlType::U32 => "u32".into(),
            IdlType::I32 => "i32".into(),
            IdlType::F32 => "f32".into(),
            IdlType::U64 => "u64".into(),
            IdlType::I64 => "i64".into(),
            IdlType::F64 => "f64".into(),
            IdlType::U128 => "u128".into(),
            IdlType::I128 => "i128".into(),
            IdlType::U256 => "u256".into(),
            IdlType::I256 => "i256".into(),
            IdlType::Bytes => "bytes".into(),
            IdlType::String => "string".into(),
            IdlType::Pubkey => "pubkey".into(),
            IdlType::Option(inner) => format!("option<{}>", ty(idl, event, field, inner)),
            IdlType::Vec(inner) => format!("vec<{}>", ty(idl, event, field, inner)),
            IdlType::Array(inner, IdlArrayLen::Value(len)) => {
                format!("[{};{len}]", ty(idl, event, field, inner))
            }
            IdlType::Defined { name, generics } if generics.is_empty() => {
                let def = type_def(idl, name);
                match &def.ty {
                    IdlTypeDefTy::Type { alias } => ty(idl, event, field, alias),
                    IdlTypeDefTy::Struct { .. } if def.generics.is_empty() => {
                        struct_sig(idl, event, def)
                    }
                    _ => uncovered(),
                }
            }
            _ => uncovered(),
        }
    }

    struct_sig(idl, event, type_def(idl, event))
}

// Four separate event structs with identical fields: each has its own name and
// so its own discriminator, enabling indexers to filter by payload category at
// the log-parsing level without decoding the event body. Every event's
// discriminator is `events::event_discriminator` of its signature, the name
// followed by its field types.

/// Mirrors pa-evm: `event ResourcePayload(bytes32 indexed tag, uint256 index,
/// bytes blob);`.
#[event(discriminator = &event_discriminator("ResourcePayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct ResourcePayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event DiscoveryPayload(bytes32 indexed tag, uint256
/// index, bytes blob);`.
#[event(discriminator = &event_discriminator("DiscoveryPayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct DiscoveryPayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event ExternalPayload(bytes32 indexed tag, uint256 index,
/// bytes blob);`.
#[event(discriminator = &event_discriminator("ExternalPayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct ExternalPayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event ApplicationPayload(bytes32 indexed tag, uint256
/// index, bytes blob);`.
#[event(discriminator = &event_discriminator("ApplicationPayload([u8;32],u256,bytes)"))]
#[derive(Debug)]
pub struct ApplicationPayload {
    pub tag: [u8; 32],
    pub index: U256,
    pub blob: Vec<u8>,
}

/// Mirrors pa-evm: `event KindTreeRootUpdated(bytes32 indexed kindTreeRoot);`.
#[event(discriminator = &event_discriminator("KindTreeRootUpdated([u8;32])"))]
#[derive(Debug)]
pub struct KindTreeRootUpdated {
    pub kind_tree_root: [u8; 32],
}

/// Mirrors OpenZeppelin Pausable: `event Paused(address account);`.
#[event(discriminator = &event_discriminator("Paused(pubkey)"))]
#[derive(Debug)]
pub struct Paused {
    pub account: Pubkey,
}

/// Mirrors OpenZeppelin Pausable: `event Unpaused(address account);`.
#[event(discriminator = &event_discriminator("Unpaused(pubkey)"))]
#[derive(Debug)]
pub struct Unpaused {
    pub account: Pubkey,
}

/// Mirrors OpenZeppelin Ownable: `event OwnershipTransferred(address indexed
/// previousOwner, address indexed newOwner);`. The zero key stands for no
/// owner: the previous owner when `initialize` sets the first one, the new owner when `renounce_ownership` gives it up.
#[event(discriminator = &event_discriminator("OwnershipTransferred(pubkey,pubkey)"))]
#[derive(Debug)]
pub struct OwnershipTransferred {
    pub previous_owner: Pubkey,
    pub new_owner: Pubkey,
}

/// Mirrors OpenZeppelin Initializable: `event Initialized(uint64 version);`.
/// `initialize` announces the state's schema version.
#[event(discriminator = &event_discriminator("Initialized(u64)"))]
#[derive(Debug)]
pub struct Initialized {
    pub version: u64,
}

/// Mirrors ERC1967: `event Upgraded(address indexed implementation);`. A
/// Solana program keeps its address across upgrades, so the new code is
/// named by its executable hash: sha256 of the code without trailing zero
/// bytes, which `solana-verify get-program-hash` reports for the deployed
/// program.
#[event(discriminator = &event_discriminator("Upgraded([u8;32])"))]
#[derive(Debug)]
pub struct Upgraded {
    pub implementation_hash: [u8; 32],
}

/// Mirrors pa-evm: `event CommitmentTreeRootAdded(bytes32 root);`: the
/// empty tree's root at initialization, then the root each settlement that
/// appends commitments produces.
#[event(discriminator = &event_discriminator("CommitmentTreeRootAdded([u8;32])"))]
#[derive(Debug)]
pub struct CommitmentTreeRootAdded {
    pub root: [u8; 32],
}

/// Mirrors pa-evm: `event LogicRefDenied(bytes32 indexed logicRef, bool
/// consumed);`.
#[event(discriminator = &event_discriminator("LogicRefDenied([u8;32],bool)"))]
#[derive(Debug)]
pub struct LogicRefDenied {
    pub logic_ref: [u8; 32],
    pub consumed: bool,
}

/// Mirrors pa-evm: `event ActionExecuted(bytes32 actionTreeRoot,
/// bytes32[] nullifiers, bytes32[] consumedLogicRefs, bytes32[] commitments,
/// bytes32[] createdLogicRefs);`. The commitments are appended to the tree in
/// the order listed, action after action.
#[event(discriminator = &event_discriminator(
    "ActionExecuted([u8;32],vec<[u8;32]>,vec<[u8;32]>,vec<[u8;32]>,vec<[u8;32]>)"
))]
#[derive(Debug)]
pub struct ActionExecuted {
    pub action_tree_root: [u8; 32],
    pub nullifiers: Vec<[u8; 32]>,
    pub consumed_logic_refs: Vec<[u8; 32]>,
    pub commitments: Vec<[u8; 32]>,
    pub created_logic_refs: Vec<[u8; 32]>,
}

/// Mirrors pa-evm: `event TransactionExecuted(bytes32 indexed transactionId);`,
/// the Keccak-256 hash of the concatenated action tree roots, then the x and
/// the y coordinate of the transaction delta: the hash the delta proof signs,
/// unique per transaction and known to the sender before submission.
#[event(discriminator = &event_discriminator("TransactionExecuted([u8;32])"))]
#[derive(Debug)]
pub struct TransactionExecuted {
    pub transaction_id: [u8; 32],
}

/// Mirrors pa-evm: `event ForwarderCallExecuted(address indexed
/// untrustedForwarder, bytes input, bytes output);`.
#[event(discriminator = &event_discriminator("ForwarderCallExecuted(pubkey,bytes,bytes)"))]
#[derive(Debug)]
pub struct ForwarderCallExecuted {
    pub untrusted_forwarder: Pubkey,
    pub input: Vec<u8>,
    pub output: Vec<u8>,
}

pub(crate) fn emit_app_data_events(
    events: &EventCpi,
    tag: &arm_core::Digest,
    app_data: &arm_core::logic_instance::AppData,
) -> Result<()> {
    let tag_bytes: [u8; 32] = (*tag).into();

    macro_rules! emit_payloads {
        ($payloads:expr, $Event:ident) => {
            for (i, payload) in $payloads.iter().enumerate() {
                if payload.deletion_criterion == DELETION_CRITERION_NEVER {
                    events.emit(&$Event {
                        tag: tag_bytes,
                        index: U256::from(i),
                        blob: arm_core::utils::words_to_bytes(&payload.blob).to_vec(),
                    })?;
                }
            }
        };
    }

    emit_payloads!(app_data.resource_payload, ResourcePayload);
    emit_payloads!(app_data.discovery_payload, DiscoveryPayload);
    emit_payloads!(app_data.external_payload, ExternalPayload);
    emit_payloads!(app_data.application_payload, ApplicationPayload);
    Ok(())
}
