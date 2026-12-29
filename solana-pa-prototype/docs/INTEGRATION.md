# Protocol Adapter Integration Contract

This document is the contract for software that uses the Protocol Adapter (PA) on chain. This software includes services that build and submit transactions, indexers that reconstruct state from the PA's events, explorers and client bindings. The document covers four topics that the client walkthrough of the README does not cover:

- the exact wire format of a transaction;
- the behavior of the transaction-data upload account;
- the full set of events, with the rules for when the PA emits them;
- the model of root markers.

The section "Building a Client" of the repository README describes the call mechanics, and this document does not repeat them. The call mechanics are the sequences of instruction calls, the account lists, the PDA derivations and the `remaining_accounts` layout. The canonical TypeScript derivations are in `client/constants.ts` and `client/pda.ts`. The instruction builders that the operator scripts and the tests share are in `client/instructions.ts`. The source files that this document names are under `programs/solana-pa-prototype/src/`.

## Two submission paths

- **`execute(transaction: Transaction)`**: pa-evm's `execute`. One instruction carries the whole transaction, in one v1 Solana transaction (SIMD-0385, up to 4,096 bytes). AnomaPay's wraps and unwraps fit, and so do its transfers of up to four consumed and four created resources.
- **`txdata_init` → `txdata_write` (repeated) → `execute_from_txdata`**: for a transaction that is too large for one Solana transaction. Upload the Borsh-encoded transaction in chunks to a buffer account, then execute it from that account.

Both paths verify the same things and emit the same events. Both reject settlement while the deployment is paused.

## Estimating a settlement before it is proven

The adapter has no simulation entry point, and pa-evm `next` has none. pa-evm's integrators estimate `execute` with a state override that replaces the code of the verifier. On Solana, do the same off chain. Run the settlement's own transactions in a local SVM, loaded with the accounts of the cluster as of one read. Replace the verifier program with a program that accepts every proof. anoma-pa-solana-client's `Submission::estimate` does this.

## The transaction wire format

The argument of `execute` is pa-evm's `IProtocolAdapter.Transaction`. The IDL gives it as the types `Transaction`, `Action`, `ResourceInstance`, `Delta`, `AppData`, `ExpirableBlob` and `DeletionCriterion`. The argument is Borsh-encoded after Anchor's 8-byte instruction discriminator. An upload holds the same Borsh encoding.

The fields are the fields of pa-evm:

- the aggregated actions;
- for each resource: its tag, its logic ref, its commitment tree root and its app data. The tag is the nullifier of a consumed resource or the commitment of a created resource. The commitment tree root is zero for a created resource;
- the unit delta of each action as integers (the IDL's `u256`, 32 little-endian bytes);
- the delta proof (65 bytes, `r ‖ s ‖ v`, with `v` 27 or 28);
- the aggregation proof (the seal of the verifier router);
- the kind tree root.

anoma-pa-solana-client's `conversion` makes a transaction from a proven ARM transaction, as the `conversion` of pa-evm's bindings makes one for pa-evm.

The PA restates the transaction as the aggregation instance that its aggregation proof proves. It injects the verifying key of the compliance circuit, as pa-evm injects it into the journal. Then it verifies the proof against the journal of that instance. The PA refuses a field that the instance cannot carry with `InvalidTransactionData`. These fields are a nonzero commitment tree root of a created resource, and a blob whose length is not a multiple of 4 bytes. The instance holds blobs as 32-bit words.

Use the fixtures as working examples. The `tests/fixtures/batch_groth16*.json` fixtures other than `batch_groth16_mismatch.json` carry complete transactions that are ready to settle. Each one holds the base64 of its Borsh encoding in its `tx_b64` field. The other fixtures, `batch_groth16_mismatch.json` included, are variants that fail intentionally. They contain one of these defects:

- a proof shorter than a selector;
- a garbage proof;
- a seal under another selector;
- a wrong root;
- the delta witness in place of the proof;
- a forwarder output mismatch;
- forwarder failures.

Use them as negative examples, not as templates.

The 4-byte selector at the start of `aggregation_proof` must be equal to the verifier selector of the deployed build. See "Deployment parameters" below.

### External call encoding

External calls are part of the actions that the proofs cover. They are in the `app_data.external_payload` of each resource (`actions[i].resources[j]`). The calls of a resource run when the settlement reaches that resource, in the order of the action's `resource_instances`. So a client must supply the forwarder segments in that order. Each call is a `SolanaExternalCall` (defined in `types.rs`):

```rust
pub struct SolanaExternalCall {
    pub program_id: [u8; 32],       // Forwarder program ID
    pub instruction_data: Vec<u8>,  // Passed to the forwarder's forward_call
    pub expected_output: Vec<u8>,   // Must equal the Vec<u8> the forwarder's forward_call
                                    // returns, empty included
    pub output_mode: OutputMode,    // ReturnData: the returned Vec<u8>, Borsh-encoded in
                                    // the return data (get_return_data(), ≤1024 bytes)
    pub num_accounts: u8,           // Accounts in this call's remaining_accounts segment,
                                    // including the forwarder program account
}
```

The PA stores each call as an `ExpirableBlob` in the external payload. The call is bincode-serialized and zero-padded to a 4-byte boundary (the words of the instance, `bytes_to_words`). The PA decodes and executes **every** `external_payload` entry as a call. The decoder does not filter entries, so do not store anything else there. The canonical encoder (`external_calls::encode_external_call`) sets `deletion_criterion` to `0` (ephemeral). This also prevents the PA from emitting the calls again as payload events (see Events).

## Transaction-data upload accounts (TxData)

The chunked path creates one buffer account for each upload. An integrator must know these facts. The source is the `txdata_*` handlers in `lib.rs` and the account constraints below them.

- **Identity:** the account is a PDA of `["tx_data", authority, upload_id as u64 LE]`. The uploader chooses the `upload_id`. One authority can run parallel uploads under different IDs.
- **Roles:** the account records its `authority`, the signer that creates it and pays its rent. Only the authority can write chunks, extend the deadline, settle from the account, or close the account early. The rent always returns to the authority.
- **Expiry:** `txdata_init` takes an `expires_slot`. It must be between `min_expiry_slots` and `max_expiry_slots` from the current slot. The PA state account holds these bounds. The operator can change them within the fixed limits of the program (`MIN_ALLOWED_EXPIRY` to `MAX_ALLOWED_EXPIRY`, `state.rs`). Read the bounds from the chain. Do not assume the defaults.
- **Deadline:** after expiry, the PA rejects writes and settlement. `txdata_extend` can move the deadline later. The new deadline must be strictly later than the current one, and it must be within the same bounds.
- **Anyone can close an expired account:** after expiry, any signer can call `txdata_close_expired`. The rent still goes to the stored `authority`. So an abandoned upload does not lock its rent permanently.
- **Capacity:** `txdata_init` sets the capacity, and the account is allocated at that size immediately. Settlement deserializes only the bytes that were written (`payload[..written_len]`). So the capacity must be at least the length of the serialized transaction. The tests use exactly that size.

## Events

The PA emits all events as Anchor CPI events. To emit an event, the program calls itself with the event as instruction data. Its event authority PDA (`["__event_authority"]`) signs the call. The PA does not write events to the program log. So the runtime's log limit of 10 KB for each transaction cannot drop them. A settlement's events are complete exactly when the transaction succeeds.

To read the events of a settlement, take its inner instructions whose program is the adapter. Of these, take the instructions whose data starts with the fixed 8-byte tag `e4 45 a5 2e 51 cb 9a 1d`. The data of such an instruction is:

1. The tag: `anchor_lang::event::EVENT_IX_TAG_LE`, the little-endian encoding of the u64 `0x1d9acb512ea545e4`.
2. The 8-byte discriminator of the event, `sha256("event:" ++ signature)[..8]`. The signature is the name of the event, followed by the IDL types of its fields in order. The `discriminator` attribute of each event in `lib.rs` spells it, for example `Upgraded([u8;32])` or `ResourcePayload([u8;32],u256,bytes)`. So a change to the layout of an event changes its discriminator.
3. The Borsh-encoded body of the event.

Both settlement instructions take two additional accounts for the events. They come after `verifier_program` and before the remaining accounts:

- `event_authority`: the PDA above, read-only;
- `program`: the address of the adapter itself, read-only.

Anchor's TypeScript client adds both accounts automatically. Raw instruction builders must add them explicitly.

### Events of a settlement, in order

A settlement emits its events in this order:

1. For each action, in action order (pa-evm's order):
   1. For each resource, in the order of the action's `resource_instances`, after the PA records its nullifier or appends its commitment:
      - One `ForwarderCallExecuted { untrusted_forwarder: Pubkey, input: Vec<u8>, output: Vec<u8> }` for each external call of the resource, in the order of its app data. The PA emits each one directly after its call and before the next call runs. So the events of a forwarder come before the `ForwarderCallExecuted` of its call.
      - Then the **payload events** of the resource: one for each emitted payload entry. See the filtering rule below.
   2. Then the `ActionExecuted { action_tree_root: [u8;32], nullifiers: Vec<[u8;32]>, consumed_logic_refs: Vec<[u8;32]>, commitments: Vec<[u8;32]>, created_logic_refs: Vec<[u8;32]> }` of the action, as pa-evm emits it.

   So the events of action N+1 come after the `ActionExecuted` of action N.
2. Once, if the settlement appended commitments: `CommitmentTreeRootAdded { root: [u8;32] }`, with the root that the settlement produced.
3. Once: `TransactionExecuted { transaction_id: [u8;32] }`, as pa-evm emits it. The `transaction_id` is the Keccak-256 hash of one byte string: the action tree roots in action order, then the x and the y coordinate of the transaction delta (32 big-endian bytes each). The transaction delta is the sum of the unit deltas of the actions. The delta proof signs this hash.

A forwarder emits its own events in the same way, as inner instructions whose program is the forwarder. anoma/anomapay-spl-token-forwarder's `docs/INTEGRATION.md` documents the events of the SPL token forwarder.

The instruction trace of a settlement contains its outer instructions, the verifier calls and the forwarder calls. It also contains one instruction for each event above and for each forwarder event. The runtime limits the trace to 64 instructions (`max_instruction_trace_length`). If the trace is longer, the settlement fails. It never emits an incomplete set of events.

### Tags and logic refs in ActionExecuted

The source is `settle::process_action` and `execute_settlement` in `lib.rs`. The `nullifiers` of an action are the tags of its consumed resources, and its `commitments` are the tags of its created resources. Each list is in the order of the action's `resources`. `consumed_logic_refs` and `created_logic_refs` have the same indices as `nullifiers` and `commitments`. The PA appends the commitments to the commitment tree in exactly the order that the `ActionExecuted` events list them, action after action.

### Payload events

**Payload events** carry blobs of application data. There are four structs, one for each payload category: `ResourcePayload`, `DiscoveryPayload`, `ExternalPayload` and `ApplicationPayload`. All four have the same body `{ tag: [u8;32], index: u256, blob: Vec<u8> }`. The index is pa-evm's `uint256`, as 32 little-endian bytes. The structs are different so that each category gets its own discriminator. Indexers can then filter on the discriminator without decoding the bodies.

The rules (`emit_app_data_events` in `lib.rs`) are:

- The PA emits a payload entry **only if its deletion criterion says "store forever"** (`deletion_criterion == DELETION_CRITERION_NEVER`, defined in `state.rs`). Entries with any other criterion never appear in events. An indexer cannot reconstruct them, and must not expect them.
- `tag` is the tag of the resource that the payload belongs to. `index` is the position of the entry in the payload list of its own category for that resource. It is not a global index.
- `blob` is the `u32` word array of the payload, read as bytes in memory order (`words_to_bytes`, a plain cast, little-endian on Solana). It is the inverse of the zero-padded `bytes_to_words` packing.

### Events outside settlement

These instructions emit pa-evm's events in the same way. Read the events from the inner instructions of their own transaction. "Owner only" means that the PA accepts only the owner stored in the adapter's state as signer.

- `initialize` emits these events in this order:
  1. `OwnershipTransferred { previous_owner: Pubkey, new_owner: Pubkey }` from the zero key to the initial owner, as OpenZeppelin Ownable emits it.
  2. `CommitmentTreeRootAdded { root }` with the root of the empty tree.
  3. `KindTreeRootUpdated { kind_tree_root: [u8;32] }` with the root of the empty kind tree.
  4. `Initialized { version: u64 }` with the schema version of the state, as OpenZeppelin Initializable emits it.
- `transfer_ownership` and `renounce_ownership` (owner only): `OwnershipTransferred` from the owner to the new owner. When the owner renounces, the new owner is the zero key.
- `upgrade` (owner only): `Upgraded { implementation_hash: [u8;32] }`, as ERC1967 emits it. A Solana program keeps its address across upgrades, so the event identifies the new code by its executable hash. The hash is the sha256 of the code without trailing zero bytes, the value that `solana-verify get-program-hash` reports. The new code runs from the next slot.
- `set_kind_tree_root` (owner only): `KindTreeRootUpdated` with the new root, as pa-evm emits it. After this, the PA refuses transactions that are proven against the previous root.
- `deny_logic_refs` (owner only): one `LogicRefDenied { logic_ref: [u8;32], consumed: bool }` for each entry, in order, as pa-evm emits it. The event means that the logic ref went on the denylist for consumed resources (`consumed`) or on the denylist for created resources. After this, no settlement consumes (or creates) a resource with that logic ref. An entry cannot be removed.
- `pause` and `unpause` (owner only): `Paused { account: Pubkey }` and `Unpaused { account: Pubkey }`, as OpenZeppelin Pausable emits them. `account` is the signer. While the adapter is paused, both settlement instructions refuse every transaction.

## Roots and markers

A root is valid for settlement exactly when a marker account exists for it. The marker is a PDA of `["root", pa_state, root_bytes]`, owned by the PA (`root.rs`). The state account of the PA stores no list of historical roots.

Two roots are valid without a marker: the current tree root and the root of the empty tree. The tree fills unused positions with a fixed leaf value (`PADDING_LEAF` in `merkle.rs`). The root of an empty tree is made only from this value. So transactions built against a freshly initialized PA can settle without a genesis marker.

Transaction builders must follow these rules:

- A transaction can consume resources that are proven against an older root. It must then include the marker account of that root (read-only) in the `remaining_accounts` of the settlement. Put it after the nullifier-marker slots and the forwarder segments. The PA reads those first positions by position (see the layout in the README), but the root check scans the whole list. If the marker is missing, the settlement fails with `NonExistingRoot`.
- A settlement that creates commitments must pass the marker address of the **new** root as the optional `new_root_marker` account (writable) of `execute` or `execute_from_txdata`. This account is not part of `remaining_accounts`. To compute the new root, apply the commitments of the transaction to the current tree.
  - If the account is missing, the settlement fails with `RootMarkerMissing`.
  - If the address does not match the root after the settlement, the settlement fails with `RootPdaMismatch`.
  - A settlement that creates nothing produces no root, and must omit `new_root_marker`. If it passes one, it fails with `RootMarkerUnexpected`.
- The PA creates the marker at that address permanently. Every past root stays valid. So a builder can target a root while other settlements add to the tree.

Production binaries contain no instruction that deletes markers. Development builds have a teardown instruction, which production builds do not compile in. The build process enforces this, not the chain. `dev.sh release-build` verifies that the instruction is absent.

## Deployment parameters

The deployed build holds two values, as pa-evm's implementation holds them as immutables. So an upgrade can change them. Read each value by simulating a view instruction:

- `risc_zero_verifier_router` (pa-evm's `RISC_ZERO_VERIFIER_ROUTER()`): the RISC0 verifier router that the PA calls to verify proofs. A settlement must pass exactly this program in the accounts of the settlement instruction. It must also pass the router PDA, the verifier entry and the verifier program.
- `risc_zero_verifier_selector` (pa-evm's `RISC_ZERO_VERIFIER_SELECTOR()`): the 4-byte selector that the aggregation proof of every transaction must carry.

`docs/DEVNET_DEPLOYMENT.md` gives the program IDs, the router addresses of the current devnet deployment and the key custody. `docs/OPERATIONS.md` gives the operator procedures (deploy, pause, retirement). Integrators need one fact from it: a paused deployment rejects settlement (`EnforcedPause`) until its owner unpauses it. `PAStateAccount.paused` shows the pause.

The state account (`PAStateAccount`, PDA seed `pa_state`) holds its layout number at byte 8 of the account data, directly after the Anchor discriminator. A client can decode the account directly, not through the published IDL. Such a client must compare that byte with the layout that the client was written for before it reads other fields.

Every instruction that reads the account refuses a version other than the version of the program. The exception is the migration instruction of a release. It accepts only the previous version, and rewrites the account in the current layout. So a version mismatch that a client sees means a deployment during a migration, not corrupt data.
