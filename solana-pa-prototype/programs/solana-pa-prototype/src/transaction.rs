//! pa-evm's `IProtocolAdapter.Transaction`, the argument of `execute`: the
//! aggregated actions, the delta proof, the aggregation proof and the kind
//! tree root, in pa-evm's types. The aggregation proof proves the
//! aggregation instance `instance` restates them as; the delta proof is
//! checked as pa-evm's `DeltaProof.verify` checks it.

use anchor_lang::prelude::*;
use arm_core::aggregation_instance::{
    ActionAggregated, AggregationInstance, AggregationResourceInstance,
};
use arm_core::delta_proof::SECP256K1_HALF_ORDER;
use arm_core::logic_instance;
use arm_core::utils::{bytes_to_words, words_to_bytes};
use arm_core::Digest;
use solana_secp256k1::Secp256k1;
use solana_secp256k1_recover::secp256k1_recover;

use crate::error::PAError;
use crate::state::DELETION_CRITERION_NEVER;
use crate::U256;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    pub actions: Vec<Action>,
    pub delta_proof: Vec<u8>,
    pub aggregation_proof: Vec<u8>,
    pub kind_tree_root: [u8; 32],
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub resources: Vec<ResourceInstance>,
    pub unit_delta: Delta,
    pub action_tree_root: [u8; 32],
}

/// A consumed resource's `tag` is its nullifier, a created one's its
/// commitment. Only a consumed resource names the commitment tree root its
/// proof was made against; a created one's is zero, as pa-evm's bindings
/// convert it.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug, PartialEq, Eq)]
pub struct ResourceInstance {
    pub consumed: bool,
    pub tag: [u8; 32],
    pub logic_ref: [u8; 32],
    pub commitment_tree_root: [u8; 32],
    pub app_data: AppData,
}

/// A secp256k1 point, its coordinates as integers.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delta {
    pub x: U256,
    pub y: U256,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug, PartialEq, Eq)]
pub struct AppData {
    pub resource_payload: Vec<ExpirableBlob>,
    pub discovery_payload: Vec<ExpirableBlob>,
    pub external_payload: Vec<ExpirableBlob>,
    pub application_payload: Vec<ExpirableBlob>,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExpirableBlob {
    pub deletion_criterion: DeletionCriterion,
    pub blob: Vec<u8>,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletionCriterion {
    Immediately,
    Never,
}

impl Transaction {
    /// The aggregation instance the aggregation proof proves for this
    /// transaction: the compliance circuit's verifying key, which pa-evm
    /// injects into the journal it verifies, the kind tree root and the
    /// actions.
    ///
    /// A field the instance cannot carry fails `InvalidTransactionData`: a
    /// created resource's nonzero commitment tree root, or a blob whose length
    /// is no whole number of the instance's 32-bit words. pa-evm's journal
    /// carries both, so no proof covers them there either.
    pub fn instance(&self) -> Result<AggregationInstance> {
        Ok(AggregationInstance {
            compliance_vk: arm_core::constants::COMPLIANCE_VK,
            kind_tree_root: Digest::from_bytes(self.kind_tree_root),
            actions: self
                .actions
                .iter()
                .map(Action::aggregated)
                .collect::<Result<_>>()?,
        })
    }
}

impl Action {
    fn aggregated(&self) -> Result<ActionAggregated> {
        Ok(ActionAggregated {
            resource_instances: self
                .resources
                .iter()
                .map(ResourceInstance::aggregated)
                .collect::<Result<_>>()?,
            delta_x: coordinate_words(&self.unit_delta.x),
            delta_y: coordinate_words(&self.unit_delta.y),
            action_tree_root: Digest::from_bytes(self.action_tree_root),
        })
    }
}

impl ResourceInstance {
    fn aggregated(&self) -> Result<AggregationResourceInstance> {
        let app_data = self.app_data.aggregated()?;
        let tag = Digest::from_bytes(self.tag);
        let logic_ref = Digest::from_bytes(self.logic_ref);
        if self.consumed {
            return Ok(AggregationResourceInstance::Consumed {
                nullifier: tag,
                logic_ref,
                commitment_tree_root: Digest::from_bytes(self.commitment_tree_root),
                app_data,
            });
        }
        require!(
            self.commitment_tree_root == [0; 32],
            PAError::InvalidTransactionData
        );
        Ok(AggregationResourceInstance::Created {
            commitment: tag,
            logic_ref,
            app_data,
        })
    }
}

impl AppData {
    fn aggregated(&self) -> Result<logic_instance::AppData> {
        let blobs = |payload: &[ExpirableBlob]| -> Result<Vec<_>> {
            payload.iter().map(ExpirableBlob::aggregated).collect()
        };
        Ok(logic_instance::AppData {
            resource_payload: blobs(&self.resource_payload)?,
            discovery_payload: blobs(&self.discovery_payload)?,
            external_payload: blobs(&self.external_payload)?,
            application_payload: blobs(&self.application_payload)?,
        })
    }
}

impl ExpirableBlob {
    fn aggregated(&self) -> Result<logic_instance::ExpirableBlob> {
        let (words, rest) = self.blob.as_chunks::<4>();
        require!(rest.is_empty(), PAError::InvalidTransactionData);
        Ok(logic_instance::ExpirableBlob {
            blob: words.iter().map(|word| u32::from_ne_bytes(*word)).collect(),
            deletion_criterion: match self.deletion_criterion {
                DeletionCriterion::Immediately => 0,
                DeletionCriterion::Never => DELETION_CRITERION_NEVER,
            },
        })
    }
}

/// pa-evm's `PointNotOnCurve` check of `action`'s delta, as `execute` adds
/// it to the transaction delta after processing the action
/// (`EllipticCurve.isOnCurve`): both coordinates in `(0, p)`, and
/// `y² = x³ + 7 (mod p)`.
pub fn require_delta_on_curve(action: &ActionAggregated) -> Result<()> {
    let coordinate = |words: &[u32; 8]| -> [u8; 32] {
        words_to_bytes(words)
            .try_into()
            .expect("8 words are 32 bytes")
    };
    let (x, y) = (coordinate(&action.delta_x), coordinate(&action.delta_y));
    let mut seven = [0u8; 32];
    seven[31] = 7;
    let in_field = |c: &[u8; 32]| *c != [0; 32] && *c < Secp256k1::P;
    require!(
        in_field(&x)
            && in_field(&y)
            && Secp256k1::square_mod_p(&y)
                == Secp256k1::add_mod_p(
                    &Secp256k1::mul_mod_p(&Secp256k1::square_mod_p(&x), &x),
                    &seven
                ),
        PAError::PointNotOnCurve
    );
    Ok(())
}

/// A delta coordinate as the instance's words: its big-endian bytes, as
/// arm's `bytes_to_words` makes them.
fn coordinate_words(coordinate: &U256) -> [u32; 8] {
    let mut big_endian = coordinate.0;
    big_endian.reverse();
    bytes_to_words(&big_endian)
        .try_into()
        .expect("32 bytes are 8 words")
}

/// pa-evm's `DeltaProof.verify`, of the deltas `require_delta_on_curve`
/// checked: OpenZeppelin's `ECDSA.recover` of `proof` over the transaction
/// id, which must give the key of the deltas' sum. Returns the transaction
/// id: the Keccak-256 hash of the action tree roots, in action order, then
/// the sum's x and y, so that no delta can be fitted to a signature.
///
/// In `ECDSA.recover`'s order: a proof that is no 65-byte `r ‖ s ‖ v` fails
/// `ECDSAInvalidSignatureLength`, an `s` above half the group order
/// `ECDSAInvalidSignatureS`, and a signature from which no key is recovered
/// (`v` not 27 or 28, `r` or `s` out of range, which the syscall refuses)
/// `ECDSAInvalidSignature`. A recovered key that is not the sum's fails
/// `DeltaMismatch`.
pub fn verify_delta_proof(proof: &[u8], instance: &AggregationInstance) -> Result<[u8; 32]> {
    let proof: &[u8; 65] = proof
        .try_into()
        .map_err(|_| error!(PAError::ECDSAInvalidSignatureLength))?;
    require!(
        proof[32..64] <= SECP256K1_HALF_ORDER[..],
        PAError::ECDSAInvalidSignatureS
    );
    let recovery_id = match proof[64] {
        27 => 0,
        28 => 1,
        _ => return err!(PAError::ECDSAInvalidSignature),
    };

    // `accumulate_deltas` fails only on a point off the curve.
    let accumulated = arm_solana::delta::accumulate_deltas(instance)
        .map_err(|_| error!(PAError::PointNotOnCurve))?
        // The sum of cancelling deltas, the identity: x and y of 0 in pa-evm,
        // which no recovered key equals.
        .map_or([0; 64], |delta| delta.0);
    let transaction_id = arm_solana::delta::compute_signed_hash(
        &arm_solana::delta::collect_roots(instance),
        &accumulated,
    );
    let recovered = secp256k1_recover(&transaction_id, recovery_id, &proof[..64])
        .map_err(|_| error!(PAError::ECDSAInvalidSignature))?;
    require!(recovered.0 == accumulated, PAError::DeltaMismatch);
    Ok(transaction_id)
}
