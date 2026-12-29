//! pa-evm's transaction as `execute` takes it: the aggregation instance it
//! restates for the proof, and the delta checked in the order and under the
//! names of pa-evm's (`EllipticCurve.isOnCurve`, then `DeltaProof.verify`,
//! OpenZeppelin's `ECDSA.recover`).

use crate::tests::utils::{
    assert_anchor_err, consumed, created, minimal_instance, typed_transaction,
};
use crate::transaction::{
    require_delta_on_curve, verify_delta_proof, DeletionCriterion, ExpirableBlob,
};
use crate::U256;
use arm_core::aggregation_instance::{ActionAggregated, AggregationInstance};
use arm_core::delta_proof::SECP256K1_HALF_ORDER;
use arm_core::utils::{bytes_to_words, words_to_bytes};
use arm_core::Digest;
use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use solana_secp256k1::Secp256k1;

/// Big-endian coordinate bytes as the instance's words.
fn words(coordinate: &[u8]) -> [u32; 8] {
    bytes_to_words(coordinate).try_into().unwrap()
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
    assert_anchor_err!(tx.instance(), InvalidTransactionData);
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
    assert_anchor_err!(tx.instance(), InvalidTransactionData);
}

/// An instance of one action whose delta is `key`.
fn instance_of(key: &VerifyingKey) -> AggregationInstance {
    let point = key.to_encoded_point(false);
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

/// The low-s 65-byte `r ‖ s ‖ v` of `signature`, from which `key` must be
/// recovered over `hash`.
fn encode_proof(key: &VerifyingKey, hash: &[u8; 32], signature: Signature) -> Vec<u8> {
    let signature = signature.normalize_s().unwrap_or(signature);
    let recovery = RecoveryId::trial_recovery_from_prehash(key, hash, &signature)
        .expect("the signature recovers to the key");
    let mut proof = signature.to_bytes().to_vec();
    proof.push(recovery.to_byte() + 27);
    proof
}

/// The signature by `key` of `instance`'s transaction id, as arm's prover
/// makes the delta proof.
fn proof_by(key: &SigningKey, instance: &AggregationInstance) -> Vec<u8> {
    let delta = arm_solana::delta::accumulate_deltas(instance)
        .unwrap()
        .unwrap();
    let id = arm_solana::delta::compute_signed_hash(
        &arm_solana::delta::collect_roots(instance),
        &delta.0,
    );
    let (signature, _) = key.sign_prehash_recoverable(&id).unwrap();
    encode_proof(key.verifying_key(), &id, signature)
}

/// An instance whose delta is a fixed key's, and that key's proof of it.
fn low_s_proof() -> (AggregationInstance, Vec<u8>) {
    let key = SigningKey::from_slice(&[0x42; 32]).unwrap();
    let instance = instance_of(key.verifying_key());
    let proof = proof_by(&key, &instance);
    (instance, proof)
}

#[test]
fn the_signature_of_the_transaction_id_by_the_deltas_key_verifies_and_gives_the_id() {
    let (instance, proof) = low_s_proof();
    let id = verify_delta_proof(&proof, &instance).unwrap();
    // pa-evm's `computeMessageHash`: keccak256 of the action tree roots, here
    // the one action's, then the transaction delta, here its unit delta.
    let ActionAggregated {
        delta_x, delta_y, ..
    } = &instance.actions[0];
    assert_eq!(
        id,
        solana_keccak_hasher::hashv(&[&[5; 32], words_to_bytes(delta_x), words_to_bytes(delta_y)])
            .to_bytes(),
        "the transaction id is the keccak of the action tree roots and the transaction delta"
    );
}

#[test]
fn a_proof_of_another_length_fails_invalid_signature_length() {
    let (instance, proof) = low_s_proof();
    for length in [0, 64, 66] {
        let mut wrong = proof.clone();
        wrong.resize(length, 27);
        println!("{length} bytes");
        assert_anchor_err!(
            verify_delta_proof(&wrong, &instance),
            ECDSAInvalidSignatureLength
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
    assert_anchor_err!(
        verify_delta_proof(&proof, &instance),
        ECDSAInvalidSignatureS
    );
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
        println!("{what}");
        assert_anchor_err!(verify_delta_proof(&wrong, &instance), ECDSAInvalidSignature);
    }
}

#[test]
fn another_keys_signature_fails_delta_mismatch() {
    let (instance, _) = low_s_proof();
    let proof = proof_by(&SigningKey::from_slice(&[0x43; 32]).unwrap(), &instance);
    assert_anchor_err!(verify_delta_proof(&proof, &instance), DeltaMismatch);
}

/// The forgery the action tree roots' hash alone allowed: `V + rcv * G`, of an
/// imbalance `V` whose discrete logarithm the forger does not know, is the
/// key a chosen signature recovers to for the right `rcv`. The forger fixes
/// the hash before `rcv`, which the transaction id, holding the delta, rules
/// out.
#[test]
fn a_delta_fitted_to_a_signature_fails_delta_mismatch() {
    use k256::elliptic_curve::ops::Reduce;
    use k256::elliptic_curve::point::AffineCoordinates;
    use k256::{ProjectivePoint, Scalar, U256};

    let g = ProjectivePoint::GENERATOR;
    let scalar = |bytes: [u8; 32]| <Scalar as Reduce<U256>>::reduce_bytes(&bytes.into());
    // Used below only as a point, as a forger knows it.
    let imbalance = g * scalar([0x17; 32]);
    let roots_hash = solana_keccak_hasher::hash(&[5; 32]).to_bytes();

    // R = a * V + b * G and s = r / a recover to V + (b / a - e / r) * G.
    let (a, b) = (scalar([0x23; 32]), scalar([0x31; 32]));
    let r = scalar((imbalance * a + g * b).to_affine().x().into());
    let a_inverse = a.invert().unwrap();
    let rcv = b * a_inverse - scalar(roots_hash) * r.invert().unwrap();
    let delta = VerifyingKey::from_affine((imbalance + g * rcv).to_affine()).unwrap();
    let signature = Signature::from_scalars(r, r * a_inverse).unwrap();

    // Encoding it recovers `delta` from it: over the roots alone, it verifies.
    let proof = encode_proof(&delta, &roots_hash, signature);
    assert_anchor_err!(
        verify_delta_proof(&proof, &instance_of(&delta)),
        DeltaMismatch
    );
}

#[test]
fn deltas_that_cancel_fail_delta_mismatch() {
    // P + (-P) is the identity, which no signature's key is: pa-evm's
    // recovered address never equals the identity's.
    let (mut instance, proof) = low_s_proof();
    let mut negated = instance.actions[0].clone();
    let y: [u8; 32] = words_to_bytes(&negated.delta_y).try_into().unwrap();
    negated.delta_y = words(&Secp256k1::negate_p(&y));
    negated.action_tree_root = Digest::from_bytes([6; 32]);
    require_delta_on_curve(&negated).expect("-P is on the curve");
    instance.actions.push(negated);
    assert_anchor_err!(verify_delta_proof(&proof, &instance), DeltaMismatch);
}

#[test]
fn a_delta_off_the_curve_fails_point_not_on_curve() {
    let (instance, _) = low_s_proof();
    require_delta_on_curve(&instance.actions[0]).expect("a public key is on the curve");
    let mut off = instance.actions[0].clone();
    off.delta_y = words(&[1; 32]);
    assert_anchor_err!(require_delta_on_curve(&off), PointNotOnCurve);
}

#[test]
fn a_delta_coordinate_of_zero_or_the_field_order_is_off_the_curve() {
    // pa-evm's `isOnCurve` refuses a coordinate of 0 or of p and above.
    let (instance, _) = low_s_proof();
    let mut zero_x = instance.actions[0].clone();
    zero_x.delta_x = words(&[0; 32]);
    assert_anchor_err!(require_delta_on_curve(&zero_x), PointNotOnCurve);
    let mut y_of_p = instance.actions[0].clone();
    y_of_p.delta_y = words(&Secp256k1::P);
    assert_anchor_err!(require_delta_on_curve(&y_of_p), PointNotOnCurve);
}
