//! Merkle tree constants, hash function, and state operations for the commitment tree.
//!
//! The hash function and padding leaf must match arm-risc0's implementation exactly.

use anchor_lang::prelude::*;
use arm_core::Digest;
use solana_sha256_hasher::hashv;

use crate::error::PAError;
use crate::state::PAStateAccount;

/// Depth of the empty commitment tree (capacity 1), as pa-evm's
/// `MerkleTree.setup`; the tree grows by one level each time a leaf fills it.
pub const INITIAL_TREE_DEPTH: usize = 0;

/// The depth of the deepest commitment tree, the one holding
/// `MAX_LEAF_COUNT` leaves: the leaf that fills the depth-32 tree grows it,
/// as at every depth.
pub const MAX_TREE_DEPTH: usize = 33;

/// The most leaves the commitment tree holds, 2^32 = 4,294,967,296.
#[constant]
pub const MAX_LEAF_COUNT: u64 = 1u64 << (MAX_TREE_DEPTH - 1);

/// arm-risc0's `PADDING_LEAF`, `sha256("EMPTY")`: the root of a Merkle tree
/// without entries.
#[constant]
pub const PADDING_LEAF_BYTES: [u8; 32] =
    sha2_const_stable::Sha256::new().update(b"EMPTY").finalize();

/// The root of the empty subtree at each level of the deepest tree:
/// zeros[0] = PADDING_LEAF, zeros[i] = hash_two(zeros[i-1], zeros[i-1]).
/// Computed at compile time, so the program does no hashing for them.
pub const ZEROS: [Digest; MAX_TREE_DEPTH] = {
    let mut zeros = [Digest::ZERO; MAX_TREE_DEPTH];
    let mut node = PADDING_LEAF_BYTES;
    zeros[0] = Digest::from_bytes(node);
    let mut level = 1;
    while level < MAX_TREE_DEPTH {
        node = sha2_const_stable::Sha256::new()
            .update(&node)
            .update(&node)
            .finalize();
        zeros[level] = Digest::from_bytes(node);
        level += 1;
    }
    zeros
};

/// Root of the empty tree = ZEROS[0] = PADDING_LEAF, pa-evm's `SHA256.EMPTY_HASH`.
pub const EMPTY_TREE_ROOT_INITIAL: Digest = ZEROS[0];

/// Hash two digests together (SHA-256).
/// Must match arm-risc0's hash_two implementation.
/// Concatenates the byte representations and hashes with SHA-256.
/// Uses Solana's sol_sha256 syscall for efficiency (~100 CU vs ~6k CU for sha2 crate).
/// See test_sha256_syscall_matches_sha2_crate for equivalence verification.
pub fn hash_two(left: &Digest, right: &Digest) -> Digest {
    let result = hashv(&[left.as_bytes(), right.as_bytes()]);
    Digest::from_bytes(result.to_bytes())
}

/// Add a leaf to the commitment tree, as pa-evm V2's `MerkleTree.push`: one
/// left-sibling write, the root of the subtree the leaf completes, and no root
/// computation (`current_root` computes it). A leaf that fills the tree grows
/// it by one level, its completed root the left sibling there.
///
/// Refused once the tree holds `MAX_LEAF_COUNT` leaves, before any mutation.
pub fn push(state: &mut PAStateAccount, leaf: Digest) -> Result<()> {
    require!(
        state.next_index < MAX_LEAF_COUNT,
        PAError::TreeMaxDepthReached
    );

    let mut node_index = state.next_index;
    state.next_index += 1;

    // The loop ends at the root of the subtree that the leaf completes.
    let mut node = leaf;
    let mut level = 0;
    while node_index & 1 == 1 {
        node = hash_two(&state.get_frontier(level), &node);
        level += 1;
        node_index >>= 1;
    }

    if level == state.depth() {
        state.grow();
    }
    state.set_frontier(level, node);
    Ok(())
}

/// The root of the commitment tree, as pa-evm V2's `MerkleTree.currentRoot`.
///
/// A tree with exactly 2^d leaves has depth d+1, so its root includes one
/// level of padding, as pa-evm's.
pub fn current_root(state: &PAStateAccount) -> Digest {
    let mut node_index = state.next_index;
    let mut node = ZEROS[0];
    for (level, empty_subtree_root) in ZEROS.iter().enumerate().take(state.depth()) {
        node = if node_index & 1 == 1 {
            hash_two(&state.get_frontier(level), &node)
        } else {
            hash_two(&node, empty_subtree_root)
        };
        node_index >>= 1;
    }
    node
}

/// Required tree depth after `final_next_index` leaves have been appended.
///
/// Matches the EVM MerkleTree.sol expand-after-fill semantics: a tree with
/// exactly 2^d leaves has depth d+1 (the expansion happened when the last
/// slot was filled). For non-power-of-two counts, depth = ceil(log2(N)).
///
/// Equivalently: depth = bit-length of `final_next_index`.
pub fn required_depth_for_leaves(final_next_index: u64) -> usize {
    (u64::BITS - final_next_index.leading_zeros()) as usize
}
