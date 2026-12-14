//! Error types for the Protocol Adapter.

use anchor_lang::prelude::*;

/// Protocol Adapter errors.
#[error_code]
pub enum PAError {
    // Nullifier errors
    #[msg("Duplicate nullifier detected")]
    PreExistingNullifier,
    #[msg("Nullifier PDA pubkey mismatch")]
    NullifierPdaMismatch,

    // Root marker errors
    #[msg("Commitment tree root does not exist in historical set")]
    NonExistingRoot,
    #[msg("Root marker account does not match the root this settlement produces")]
    RootPdaMismatch,
    #[msg("Settlement creates commitments but passes no root marker")]
    RootMarkerMissing,
    #[msg("Settlement creates no commitments but passes a root marker")]
    RootMarkerUnexpected,

    // TxData errors
    #[msg("TxData has expired")]
    TxDataExpired,
    #[msg("TxData write exceeds payload capacity")]
    TxDataBoundsExceeded,
    #[msg("TxData expires_slot is below minimum (too soon)")]
    TxDataExpiryTooSoon,
    #[msg("TxData expires_slot exceeds maximum (too far in future)")]
    TxDataExpiryTooLate,
    #[msg("TxData extension must increase expires_slot")]
    TxDataExtendMustIncrease,
    #[msg("TxData has not expired yet (permissionless close requires expiration)")]
    TxDataNotExpired,
    #[msg("Invalid expiry configuration (min must be < max, within reasonable bounds)")]
    InvalidExpiryConfig,

    // Data parsing errors
    #[msg("Invalid transaction data")]
    InvalidTransactionData,
    /// pa-evm's `EmptyTransactionNotAllowed`: an instance with no actions
    /// would settle without the delta and aggregation proofs proving anything.
    #[msg("The transaction has no actions")]
    EmptyTransactionNotAllowed,

    // Proof verification errors
    #[msg("Invalid proof")]
    InvalidProof,
    #[msg("Verifier router call failed (verifier may be estopped)")]
    VerifierRouterFailed,
    #[msg("Proof selector does not match expected selector")]
    RiscZeroVerifierSelectorMismatch,
    /// pa-evm's `RiscZeroProofTooShort`: the proof is shorter than the four
    /// bytes of a selector.
    #[msg("The aggregation proof is shorter than a RISC Zero verifier selector")]
    RiscZeroProofTooShort,

    // External call errors
    #[msg("Invalid external call blob encoding")]
    InvalidExternalCallBlob,
    #[msg("Forwarder account does not match the program the external call names")]
    ForwarderProgramMismatch,
    #[msg("External call output verification failed")]
    ForwarderCallOutputMismatch,

    // Delta proof errors: pa-evm's `DeltaProof`, and OpenZeppelin's
    // `ECDSA.recover` it calls.
    #[msg("Delta mismatch: transaction is not balanced")]
    DeltaMismatch,
    #[msg("Delta point not on secp256k1 curve")]
    PointNotOnCurve,
    /// No key is recovered from the delta proof.
    #[msg("The delta proof is no ECDSA signature a key is recovered from")]
    ECDSAInvalidSignature,
    /// The delta proof is not 65 bytes.
    #[msg("The delta proof is not a 65-byte ECDSA signature")]
    ECDSAInvalidSignatureLength,
    /// The delta proof's `s` is above half the group order: malleable.
    #[msg("The delta proof's s is above half the secp256k1 group order")]
    ECDSAInvalidSignatureS,
    /// pa-evm's `UnacceptedKindTreeRoot`.
    #[msg("The transaction's kind tree root is neither the stored one nor the empty kind tree's")]
    UnacceptedKindTreeRoot,
    #[msg("Zero kind tree root not allowed")]
    ZeroKindTreeRootNotAllowed,

    // Protocol state errors
    #[msg("Unauthorized: the signer does not hold the authority this instruction requires")]
    Unauthorized,
    /// OpenZeppelin Pausable's `EnforcedPause`: the adapter is paused.
    #[msg("The protocol adapter is paused")]
    EnforcedPause,
    /// OpenZeppelin Pausable's `ExpectedPause`: the adapter is not paused.
    #[msg("The protocol adapter is not paused")]
    ExpectedPause,
    /// pa-evm's `RiscZeroVerifierPaused`: the router has emergency-stopped the
    /// verifier registered for this deployment's selector.
    #[msg("The RISC Zero verifier for this deployment's selector is paused")]
    RiscZeroVerifierPaused,
    #[msg("Account is not the verifier router's entry for this deployment's selector")]
    InvalidVerifierEntry,
    #[msg("Account is not this build's RISC Zero verifier router program")]
    InvalidVerifierRouter,

    // Merkle tree errors
    #[msg("Commitment tree is full (2^32 leaves)")]
    TreeMaxDepthReached,

    // Close errors
    #[msg("Account is not owned by this program")]
    InvalidMarker,

    // Marker creation
    #[msg("Marker address is held by an unexpected owner")]
    MarkerUnexpectedOwner,
    #[msg("Marker address already contains data")]
    MarkerUnexpectedData,

    // Root retention
    /// pa-evm's `PreExistingRoot`.
    #[msg("The commitment tree root is already stored")]
    PreExistingRoot,

    // State layout
    #[msg("PAState schema version is not the one this program binary reads; migrate the account first")]
    UnsupportedStateSchema,

    // Logic-ref denylist
    #[msg("Zero logic ref not allowed")]
    ZeroLogicRefNotAllowed,
    #[msg("Logic ref is already on that denylist")]
    LogicRefAlreadyDenied,
    /// pa-evm's `ResourceWithDeniedLogicRef`.
    #[msg("A resource's logic ref is on the denylist for its side")]
    ResourceWithDeniedLogicRef,

    // Ownership, as OpenZeppelin's Ownable
    /// `OwnableUnauthorizedAccount`: the signer is not the owner.
    #[msg("The signer is not the adapter's owner")]
    OwnableUnauthorizedAccount,
    /// `OwnableInvalidOwner`: the zero key cannot be made the owner.
    #[msg("The zero key cannot be the owner")]
    OwnableInvalidOwner,

    // Upgrades
    #[msg("Buffer is not a loader buffer holding a program")]
    InvalidUpgradeBuffer,
    /// OpenZeppelin Initializable's `InvalidInitialization`: the adapter is
    /// already initialized.
    #[msg("The protocol adapter is already initialized")]
    InvalidInitialization,
}
