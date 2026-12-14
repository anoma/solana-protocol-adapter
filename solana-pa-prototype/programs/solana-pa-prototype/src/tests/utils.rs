use anchor_lang::prelude::Pubkey;

/// Declare an `AccountInfo` with owned backing storage via name-shadowing.
///
/// The first binding creates a `(u64, Vec<u8>)` tuple that owns lamports and data.
/// The second binding shadows it with the `AccountInfo` that borrows from the tuple.
/// Shadowing keeps the original tuple alive for the scope's duration.
macro_rules! make_account_info {
    ($name:ident, $key:expr, owner: $owner:expr, lamports: $lamports:expr,
     signer: $signer:expr, writable: $writable:expr, executable: $executable:expr) => {
        #[allow(unused_mut)]
        let mut $name = ($lamports as u64, Vec::<u8>::new());
        let $name = ::anchor_lang::prelude::AccountInfo::new(
            $key,
            $signer,
            $writable,
            &mut $name.0,
            &mut $name.1,
            $owner,
            $executable,
        );
    };
}
pub(crate) use make_account_info;

/// Like `make_account_info!` but with caller-supplied account data, for testing
/// the reject-on-data branch of marker creation.
macro_rules! make_account_info_with_data {
    ($name:ident, $key:expr, owner: $owner:expr, lamports: $lamports:expr,
     data: $data:expr, signer: $signer:expr, writable: $writable:expr,
     executable: $executable:expr) => {
        #[allow(unused_mut)]
        let mut $name = ($lamports as u64, $data);
        let $name = ::anchor_lang::prelude::AccountInfo::new(
            $key,
            $signer,
            $writable,
            &mut $name.0,
            &mut $name.1,
            $owner,
            $executable,
        );
    };
}
pub(crate) use make_account_info_with_data;

/// Assert that a Result is an AnchorError whose `error_name` matches the given PAError variant.
///
/// Anchor wraps `#[error_code]` variants into `AnchorError { error_name, error_code_number, .. }`.
/// This helper extracts the error name and compares it to avoid stringly-typed checks at call sites.
macro_rules! assert_anchor_err {
    ($result:expr, $variant:ident) => {{
        let err = $result.expect_err(concat!("Expected PAError::", stringify!($variant)));
        match err {
            ::anchor_lang::error::Error::AnchorError(ref e) => {
                assert_eq!(
                    e.error_name,
                    stringify!($variant),
                    "Expected PAError::{}, got PAError::{}",
                    stringify!($variant),
                    e.error_name,
                );
            }
            _ => panic!(
                "Expected AnchorError(PAError::{}), got non-Anchor error: {:?}",
                stringify!($variant),
                err,
            ),
        }
    }};
}
pub(crate) use assert_anchor_err;

use crate::merkle::EMPTY_TREE_ROOT_INITIAL;
use crate::state::{PAStateAccount, TxDataAccount, EMPTY_KIND_TREE_ROOT};
use crate::transaction::{
    Action, AppData, DeletionCriterion, Delta, ExpirableBlob, ResourceInstance, Transaction,
};
use crate::verifier_router::types::{Proof, Seal};
use crate::U256;
use arm_core::aggregation_instance::{
    ActionAggregated, AggregationInstance, AggregationResourceInstance,
};
use arm_core::logic_instance;
use arm_core::utils::words_to_bytes;
use arm_core::Digest;

/// A consumed resource with nullifier `[tag; 32]` and logic ref
/// `[tag + 100; 32]`, anchored to the initial tree root.
pub fn consumed(tag: u8) -> AggregationResourceInstance {
    AggregationResourceInstance::Consumed {
        nullifier: Digest::from_bytes([tag; 32]),
        logic_ref: Digest::from_bytes([tag + 100; 32]),
        commitment_tree_root: EMPTY_TREE_ROOT_INITIAL,
        app_data: logic_instance::AppData::default(),
    }
}

/// A created resource with commitment `[tag; 32]` and logic ref
/// `[tag + 100; 32]`.
pub fn created(tag: u8) -> AggregationResourceInstance {
    AggregationResourceInstance::Created {
        commitment: Digest::from_bytes([tag; 32]),
        logic_ref: Digest::from_bytes([tag + 100; 32]),
        app_data: logic_instance::AppData::default(),
    }
}

/// One action with one consumed and one created resource, anchored to the
/// initial tree root and pinned to the compliance VK and empty kind tree.
pub fn minimal_instance() -> AggregationInstance {
    AggregationInstance {
        compliance_vk: arm_core::constants::COMPLIANCE_VK,
        kind_tree_root: Digest::from_bytes(EMPTY_KIND_TREE_ROOT),
        actions: vec![ActionAggregated {
            resource_instances: vec![consumed(1), created(2)],
            delta_x: [0u32; 8],
            delta_y: [0u32; 8],
            action_tree_root: Digest::from_bytes([5u8; 32]),
        }],
    }
}

/// `instance` as pa-evm's bindings convert an aggregated transaction
/// (`conversion`): a created resource's commitment tree root is zero, a
/// delta coordinate is the big-endian integer of its words' bytes, a blob is
/// its words' bytes. The delta proof is 65 bytes of no signature, the
/// aggregation proof the fake seal.
pub fn typed_transaction(instance: &AggregationInstance) -> Transaction {
    let blob = |blob: &logic_instance::ExpirableBlob| ExpirableBlob {
        deletion_criterion: match blob.deletion_criterion {
            0 => DeletionCriterion::Immediately,
            _ => DeletionCriterion::Never,
        },
        blob: words_to_bytes(&blob.blob).to_vec(),
    };
    let app_data = |app_data: &logic_instance::AppData| AppData {
        resource_payload: app_data.resource_payload.iter().map(blob).collect(),
        discovery_payload: app_data.discovery_payload.iter().map(blob).collect(),
        external_payload: app_data.external_payload.iter().map(blob).collect(),
        application_payload: app_data.application_payload.iter().map(blob).collect(),
    };
    let coordinate = |words: &[u32; 8]| {
        let mut little_endian: [u8; 32] = words_to_bytes(words).try_into().unwrap();
        little_endian.reverse();
        U256(little_endian)
    };
    Transaction {
        actions: instance
            .actions
            .iter()
            .map(|action| Action {
                resources: action
                    .resource_instances
                    .iter()
                    .map(|resource| ResourceInstance {
                        consumed: resource.is_consumed(),
                        tag: resource.tag().into(),
                        logic_ref: resource.logic_ref().into(),
                        commitment_tree_root: resource
                            .commitment_tree_root()
                            .map_or([0; 32], Into::into),
                        app_data: app_data(resource.app_data()),
                    })
                    .collect(),
                unit_delta: Delta {
                    x: coordinate(&action.delta_x),
                    y: coordinate(&action.delta_y),
                },
                action_tree_root: action.action_tree_root.into(),
            })
            .collect(),
        delta_proof: vec![0; 65],
        aggregation_proof: fake_aggregation_proof_bytes(),
        kind_tree_root: instance.kind_tree_root.into(),
    }
}

/// Arbitrary value; verifies the proof parser extracts the selector correctly.
pub const FAKE_SELECTOR: [u8; 4] = [0x31, 0x0f, 0xe5, 0x98];

pub fn fake_aggregation_proof_bytes() -> Vec<u8> {
    let proof = Proof {
        pi_a: [0u8; 64],
        pi_b: [1u8; 128],
        pi_c: [2u8; 64],
    };
    let seal = Seal {
        selector: FAKE_SELECTOR,
        proof,
    };

    borsh::to_vec(&seal).unwrap()
}

/// Variable-depth tree starting at depth 0 (capacity = 1 leaf).
pub fn create_test_pa_state() -> PAStateAccount {
    PAStateAccount::running(0, Pubkey::new_unique())
}

/// An upload buffer of `capacity` payload bytes, none written yet.
pub fn make_txdata(capacity: usize, expires_slot: u64) -> TxDataAccount {
    TxDataAccount {
        bump: 0,
        authority: Pubkey::default(),
        written_len: 0,
        expires_slot,
        payload: vec![0u8; capacity],
    }
}

/// An account's encoding as Anchor stores it: discriminator, then Borsh.
pub fn serialized<T: anchor_lang::AccountSerialize>(account: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    account
        .try_serialize(&mut bytes)
        .expect("the account serializes");
    bytes
}
