//! pa-evm's transaction as `execute` takes it: the aggregation instance it
//! restates for the proof, and the delta proof checked in the order and
//! under the names of pa-evm's `DeltaProof.verify` (OpenZeppelin's
//! `ECDSA.recover`).

use crate::error::PAError;
use crate::tests::utils::{consumed, created, minimal_instance, typed_transaction};
use crate::transaction::{verify_delta_proof, DeletionCriterion, ExpirableBlob, Transaction};
use crate::U256;
use anchor_lang::prelude::*;
use arm_core::aggregation_instance::{ActionAggregated, AggregationInstance};
use arm_core::delta_proof::SECP256K1_HALF_ORDER;
use arm_core::utils::words_to_bytes;
use arm_core::Digest;
use k256::ecdsa::{RecoveryId, SigningKey};

fn error_of<T: std::fmt::Debug>(result: Result<T>) -> anchor_lang::error::Error {
    result.expect_err("the call must fail")
}

fn is(error: &anchor_lang::error::Error, expected: PAError) -> bool {
    *error == anchor_lang::error::Error::from(expected)
}

#[test]
fn the_instance_restates_the_transaction_with_the_compliance_key_injected() {
    let expected = minimal_instance();
    let tx = typed_transaction(&expected);
    let instance = tx.instance().unwrap();
    println!("{instance:?}");
    assert_eq!(
        instance, expected,
        "the typed transaction must restate the instance it was made from"
    );
    assert_eq!(
        instance.compliance_vk,
        arm_core::constants::COMPLIANCE_VK,
        "the compliance key is the circuit's, which the transaction cannot name"
    );
}

#[test]
fn a_delta_coordinate_is_the_big_endian_integer_of_the_instances_words() {
    let mut tx = typed_transaction(&minimal_instance());
    // x = 0x0102…20 as an integer: its little-endian bytes are reversed.
    let big_endian: [u8; 32] = core::array::from_fn(|i| i as u8 + 1);
    let mut little_endian = big_endian;
    little_endian.reverse();
    tx.actions[0].unit_delta.x = U256(little_endian);
    let instance = tx.instance().unwrap();
    let words = words_to_bytes(&instance.actions[0].delta_x);
    println!("delta_x bytes: {words:02x?}");
    assert_eq!(
        words, big_endian,
        "pa-evm's bindings read the words' bytes as a big-endian uint256"
    );
}

#[test]
fn a_blob_is_the_instances_words_as_bytes() {
    let mut tx = typed_transaction(&minimal_instance());
    let bytes: Vec<u8> = (1..=8).collect();
    tx.actions[0].resources[0].app_data.resource_payload = vec![ExpirableBlob {
        deletion_criterion: DeletionCriterion::Never,
        blob: bytes.clone(),
    }];
    let instance = tx.instance().unwrap();
    let blob = &instance.actions[0].resource_instances[0]
        .app_data()
        .resource_payload[0];
    println!("{blob:?}");
    assert_eq!(words_to_bytes(&blob.blob), bytes.as_slice());
    assert_eq!(
        blob.deletion_criterion, 1,
        "Never is the instance's criterion 1"
    );
}

#[test]
fn a_blob_of_no_whole_number_of_words_has_no_instance() {
    let mut tx = typed_transaction(&minimal_instance());
    tx.actions[0].resources[0].app_data.external_payload = vec![ExpirableBlob {
        deletion_criterion: DeletionCriterion::Immediately,
        blob: vec![1, 2, 3],
    }];
    let error = error_of(tx.instance());
    println!("{error:?}");
    assert!(is(&error, PAError::InvalidTransactionData), "{error:?}");
}

#[test]
fn a_created_resource_naming_a_commitment_tree_root_has_no_instance() {
    let mut tx = typed_transaction(&minimal_instance());
    let created = &mut tx.actions[0].resources[1];
    assert!(
        !created.consumed,
        "the minimal instance's second resource is created"
    );
    created.commitment_tree_root = [7; 32];
    let error = error_of(tx.instance());
    println!("{error:?}");
    assert!(is(&error, PAError::InvalidTransactionData), "{error:?}");
}

#[test]
fn the_transaction_is_its_borsh_encoding() {
    let tx = typed_transaction(&minimal_instance());
    let bytes = borsh::to_vec(&tx).unwrap();
    assert_eq!(Transaction::try_from_slice(&bytes).unwrap(), tx);
}

/// An instance of one action whose delta is `key`'s public key.
fn instance_of(key: &SigningKey) -> AggregationInstance {
    let point = key.verifying_key().to_encoded_point(false);
    AggregationInstance {
        actions: vec![ActionAggregated {
            resource_instances: vec![consumed(1), created(2)],
            delta_x: words(point.x().unwrap()),
            delta_y: words(point.y().unwrap()),
            action_tree_root: Digest::from_bytes([5; 32]),
        }],
        ..minimal_instance()
    }
}

/// Big-endian coordinate bytes as the instance's words.
fn words(coordinate: &[u8]) -> [u32; 8] {
    core::array::from_fn(|i| u32::from_ne_bytes(coordinate[4 * i..4 * i + 4].try_into().unwrap()))
}

/// The low-s 65-byte `r ‖ s ‖ v` signature by `key` of `instance`'s
/// transaction id, as arm's prover makes the delta proof.
fn proof_by(key: &SigningKey, instance: &AggregationInstance) -> Vec<u8> {
    let id = arm_solana::delta::compute_delta_msg_hash(&arm_solana::delta::collect_roots(instance));
    let (signature, _) = key.sign_prehash_recoverable(&id).unwrap();
    let signature = signature.normalize_s().unwrap_or(signature);
    let recovery =
        RecoveryId::trial_recovery_from_prehash(key.verifying_key(), &id, &signature).unwrap();
    let mut proof = signature.to_bytes().to_vec();
    proof.push(recovery.to_byte() + 27);
    proof
}

/// An instance whose delta is a fixed key's, and that key's proof of it.
fn low_s_proof() -> (AggregationInstance, Vec<u8>) {
    let key = SigningKey::from_slice(&[0x42; 32]).unwrap();
    let instance = instance_of(&key);
    let proof = proof_by(&key, &instance);
    (instance, proof)
}

#[test]
fn the_signature_of_the_transaction_id_by_the_deltas_key_verifies() {
    let (instance, proof) = low_s_proof();
    let result = verify_delta_proof(&proof, &instance);
    println!("{result:?}");
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_proof_of_another_length_fails_invalid_signature_length() {
    let (instance, proof) = low_s_proof();
    for length in [0, 64, 66] {
        let mut wrong = proof.clone();
        wrong.resize(length, 27);
        let error = error_of(verify_delta_proof(&wrong, &instance));
        println!("{length} bytes: {error:?}");
        assert!(
            is(&error, PAError::ECDSAInvalidSignatureLength),
            "{length}: {error:?}"
        );
    }
}

#[test]
fn a_high_s_fails_invalid_signature_s_before_anything_else() {
    let (instance, mut proof) = low_s_proof();
    // s one above half the order, and v invalid: `ECDSA.recover` checks s first.
    let mut s = SECP256K1_HALF_ORDER;
    s[31] += 1;
    proof[32..64].copy_from_slice(&s);
    proof[64] = 0;
    let error = error_of(verify_delta_proof(&proof, &instance));
    println!("{error:?}");
    assert!(is(&error, PAError::ECDSAInvalidSignatureS), "{error:?}");
}

#[test]
fn a_signature_no_key_is_recovered_from_fails_invalid_signature() {
    let (instance, proof) = low_s_proof();
    let mut raw_v = proof.clone();
    // arm accepts the raw recovery id; `ecrecover` takes only 27 and 28.
    raw_v[64] -= 27;
    let mut zero_r = proof.clone();
    zero_r[..32].fill(0);
    let mut zero_s = proof.clone();
    zero_s[32..64].fill(0);
    for (what, wrong) in [
        ("v of 0 or 1", raw_v),
        ("r of 0", zero_r),
        ("s of 0", zero_s),
    ] {
        let error = error_of(verify_delta_proof(&wrong, &instance));
        println!("{what}: {error:?}");
        assert!(
            is(&error, PAError::ECDSAInvalidSignature),
            "{what}: {error:?}"
        );
    }
}

#[test]
fn another_keys_signature_fails_delta_mismatch() {
    let (instance, _) = low_s_proof();
    let proof = proof_by(&SigningKey::from_slice(&[0x43; 32]).unwrap(), &instance);
    let error = error_of(verify_delta_proof(&proof, &instance));
    println!("{error:?}");
    assert!(is(&error, PAError::DeltaMismatch), "{error:?}");
}

#[test]
fn deltas_that_cancel_fail_delta_mismatch() {
    // P + (-P) is the identity, which no signature's key is: pa-evm's
    // recovered address never equals the identity's.
    let (mut instance, proof) = low_s_proof();
    let mut negated = instance.actions[0].clone();
    let mut y = words_to_bytes(&negated.delta_y).to_vec();
    // -P = (x, p - y)
    let p: [u8; 32] =
        hex_literal::hex!("FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFFC2F");
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let d = p[i] as i16 - y[i] as i16 - borrow;
        borrow = (d < 0) as i16;
        y[i] = d.rem_euclid(256) as u8;
    }
    negated.delta_y = words(&y);
    negated.action_tree_root = Digest::from_bytes([6; 32]);
    instance.actions.push(negated);
    let error = error_of(verify_delta_proof(&proof, &instance));
    println!("{error:?}");
    assert!(is(&error, PAError::DeltaMismatch), "{error:?}");
}
