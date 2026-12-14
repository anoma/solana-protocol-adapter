# Solana Protocol Adapter

Port of the [EVM Protocol Adapter V2](https://github.com/anoma/pa-evm/tree/next) to Solana, using the RISC0 proving backend.

## Repository Structure

```
solana-protocol-adapter/
├── crates/integration-test/ # the integration-test harness other repositories test against
└── solana-pa-prototype/     # Solana PA implementation
    ├── programs/            # the adapter, its example and test forwarders, and the mock verifier
    ├── client/              # instruction builders shared by the operator scripts and the tests
    ├── scripts/             # dev.sh, ops.sh and the operator scripts
    ├── tests/               # the integration suite (one validator)
    ├── tools/fixture-gen/   # proves the test fixtures
    └── docs/                # OPERATIONS.md (runbook), INTEGRATION.md (clients and indexers)
```

The RISC0 verifier programs are not built here: the test tooling copies the deployed verifier router, the Groth16 verifier and their state accounts from devnet.

## Local Development Setup

### Prerequisites

- Nix with flakes enabled (`nix --version`)
- Supported host platforms for the pinned Agave toolchain: `x86_64-linux`, `x86_64-darwin`, `aarch64-darwin`

### Quick Start

```bash
# Clone the repository
git clone https://github.com/anoma/solana-protocol-adapter
cd solana-protocol-adapter/solana-pa-prototype

# Build and run the integration suite (dev.sh enters the pinned Nix shell itself)
./scripts/dev.sh anchor-test
```

The script:
1. Builds the programs at the addresses in `env/localnet.env`.
2. Starts one validator with the programs, the devnet verifier stack and Program Metadata program (the committed copy in `devnet-programs/`) loaded at genesis, and runs every spec file under `tests/` against it, so the deployment builds up as much history as the suite makes: first `tests/fresh/` (initialization, which only works on a fresh deployment), then every other file, each building on whatever state it finds, then `tests/terminal/` in numbered order (denials, marker teardown, the renounced ownership: changes no later test could run after).

### Proof Modes

The integration suite runs in one of two proof modes:

- **real** (default): fixtures carry Groth16 aggregation proofs (selector
  `0x73c457ba`), verified on-chain by the devnet-copied RISC0 Groth16
  verifier. Regenerating them requires full proving (hours of CPU for the
  set, and a container runtime): `./scripts/dev.sh regen-fixtures real`.
- **mock** (`./scripts/dev.sh anchor-test --mode mock`, or
  `PA_TEST_MODE=mock`): fixtures carry mock seals (selector `0xffffffff`)
  accepted only by the localnet-only
  `mock-verifier` program, which the validator's synthetic `VerifierEntry`
  account registers in the RISC0 router at genesis. The transactions are
  byte-identical to the real fixtures except the seal; generation executes
  the circuits without proving and takes seconds:
  `./scripts/dev.sh regen-fixtures mock`.

The adapter program is identical in both modes: each deployment pins one
verifier selector at `initialize`, so a deployment pinned to the Groth16
selector never accepts mock seals. `regen-fixtures` regenerates the complete
set for one mode sequentially (`scripts/regen-fixtures.sh` is the single copy
of the recipe); `./scripts/dev.sh gen-fixtures <shape> [options] OUT` is the
entry point for one fixture.

### Available Commands

| Command | Description |
|---------|-------------|
| `./scripts/dev.sh anchor-test [--mode mock] [spec file...]` | Build the programs and run the integration suite on one validator; spec files restrict the run |
| `./scripts/dev.sh test` | Run the Rust unit tests |
| `./scripts/dev.sh fmt` / `clippy` | Format check / lints with CI's flags |
| `./scripts/dev.sh anchor-build` | Development build of the programs (dev-teardown enabled) |
| `./scripts/dev.sh release-build` | Production build (verifies dev-only instructions are absent) |
| `./scripts/dev.sh validator` | Start a local validator with the devnet programs (verifier stack, Program Metadata), without the workspace programs |
| `./scripts/dev.sh validator-deploy` | Build, start a validator with every program loaded at genesis, and keep it running for external clients |
| `./scripts/dev.sh gen-fixtures` / `regen-fixtures` | Fixture generation |
| `./scripts/dev.sh fixture-gen-lint` / `fixture-gen-test` | fixture-gen's format check and clippy / its tests with pa-testkit's mock prover (circuits checked natively, nothing is proven), as CI's Fixture Gen job runs them (`dev.sh clippy` runs `fixture-gen-lint` too) |
| `./scripts/dev.sh harness-lint` | The integration-test harness's format check and clippy, as CI's Harness job runs them (`dev.sh clippy` runs it too) |
| `./scripts/dev.sh harness-test [--e2e]` | The integration-test harness's tests on surfpool, and its e2e environment's unit tests; with `--e2e`, its e2e cases with real proofs, on surfpool (`E2E_RUNTIME=devnet` on a fork of devnet, `DEVNET_RPC_URL`), in release mode, proven by the queue (`QUEUE_BASE_URL`, `QUEUE_AUTH_TOKEN`) or with `E2E_PROVER=local` on this machine. The suite refuses `E2E_RUNTIME=cluster`, which runs only a consumer's explicit settlement e2e tests (the forwarder's wrap, transfer and unwrap) |
| `./scripts/dev.sh upgrade-check` | On a fresh local validator, initialize the PA and upgrade it through its own `upgrade`; require the result to be the deterministic build |
| `./scripts/dev.sh harness-programs [--check]` | Write the harness's program binaries (the deterministic builds); `--check` fails when the committed ones are not |
| `./scripts/dev.sh idl-write` / `idl-check` | Write the production IDLs: the adapter's to `solana-pa-prototype/idl/protocol_adapter.json` (the IDL every release tag holds) and the test forwarder's to `crates/integration-test/idls/test_forwarder.json` (the harness's bindings of it); `idl-check` fails when a committed file is not a fresh production build's IDL (CI runs it) |
| `./scripts/dev.sh ops-flags-test` | Check that `scripts/ops.sh` refuses every flag and argument a command does not take and accepts the ones it does (no build, no network; CI runs it) |
| `./scripts/dev.sh lock-check` / `lock-sync` | Check that each Cargo.lock is its manifests' resolution and the lockfiles agree on shared dependencies / re-lock them to the manifests |
| `./scripts/dev.sh lockfiles-test` | Check that the node modules install and the deterministic build refuse a `yarn.lock` or `Cargo.lock` their manifests disagree with, and leave it unchanged (no network; CI runs it) |
| `./scripts/dev.sh update-deps` | Regenerate `yarn.lock`, the only command that changes it (every other command installs it as committed and fails when it cannot) |
| `./scripts/dev.sh coverage` | Unit-test line coverage |
| `./scripts/dev.sh clean` | Remove local validator/test artifacts |
| `./scripts/dev.sh shell` / `run <cmd>` | Interactive Nix shell / one command in it |
| `./scripts/dev.sh <op> --cluster <c>` | Cluster operations (`deploy`, `upgrade`, `init`, `set-kind-tree-root`, `deny-logic-refs`, `pause`, `unpause`, `status`, `balance`, `idl-publish`, `verify-build`) against `localnet`/`devnet`/`mainnet`: see `scripts/ops.sh` for flags and `docs/OPERATIONS.md` for procedures |

### Rebuilding From Scratch

```bash
./scripts/dev.sh clean
./scripts/dev.sh anchor-test
```

### Updating Toolchain Inputs

To update pinned Nix dependencies:

```bash
nix --extra-experimental-features 'nix-command flakes' flake update
```

### Interactive Development

```bash
./scripts/dev.sh shell
```

Inside the shell, from `solana-pa-prototype/`:
```bash
# Build programs (SBPF v3 with the flake's platform-tools; see scripts/validator-deploy.sh)
./scripts/ops.sh anchor-build

# Run one spec file on a fresh validator (it initializes what it needs)
./scripts/ops.sh anchor-test tests/settle.ts
```

---

## Writing a Forwarder

A forwarder is a Solana program the adapter calls by CPI while it settles a transaction: for each resource, in pa-evm's order, the adapter makes the calls that resource's `app_data` carries, before it verifies the transaction's proof (a later verification failure reverts everything). Forwarders execute side effects (token transfers, state updates, etc.) and return output that the adapter compares with the output the proof commits to.

### Forwarder Interface

Your forwarder must implement a `forward_call` instruction:

```rust
use anchor_lang::prelude::*;

#[program]
pub mod my_forwarder {
    use super::*;

    pub fn forward_call(
        ctx: Context<ForwardCall>,
        logic_ref: [u8; 32],  // The calling resource's logic ref
        input: Vec<u8>,       // Arbitrary input from the RM transaction
    ) -> Result<Vec<u8>> {
        // Your logic here...

        // The output, possibly empty, which Anchor sets as return data
        let output: Vec<u8> = /* your output */;
        Ok(output)
    }
}

#[derive(Accounts)]
pub struct ForwardCall<'info> {
    // Your required accounts...
}
```

### Key Requirements

1. **Instruction discriminator**: The adapter calls using Anchor's discriminator: `sha256("global:forward_call")[..8]` = `0x9faae00afd696cde`

2. **Instruction data format**:
   ```
   [discriminator: 8 bytes]
   [logic_ref: 32 bytes]
   [input_len: 4 bytes, little-endian u32]
   [input: N bytes]
   ```

3. **Output as a returned `Vec<u8>`**, as pa-evm's forwarder call returns `bytes`: Anchor sets it as return data, Borsh-encoded (a 4-byte little-endian length, then the bytes), so an empty output is four bytes of return data and differs from none. The adapter reads it immediately after the CPI, decodes it, and requires it to equal the call's `expected_output`, which the resource's `app_data.external_payload` carries inside the transaction's proven `AggregationInstance`. Return data that is missing, set by another program, or not exactly one encoded `Vec<u8>` is a `ForwarderCallOutputMismatch`. Solana caps return data at 1024 bytes, so an output holds at most 1020: a forwarder that needs to surface more must commit a digest in its output and place the full payload elsewhere (e.g. an event or PDA).

---

## Tutorial: BlockTimeForwarder Walkthrough

This tutorial walks through the adapter's external call mechanism using the `block-time-forwarder` example program.

### What BlockTimeForwarder Does

The forwarder compares an expected timestamp (embedded in the RM transaction) against Solana's current clock time:

| Return Value | Meaning |
|--------------|---------|
| `0` | expected < current (LT) |
| `1` | expected == current (EQ) |
| `2` | expected > current (GT) |

The fixture uses timestamp `-1` (before Unix epoch), so against any current time it returns `0` (LT).

### Step 1: Run the Tests

```bash
cd solana-pa-prototype
./scripts/dev.sh anchor-test tests/settle.ts
```

The test **"accepts a valid Groth16 batch aggregation tx and creates root marker"** settles `batch_groth16.json`, whose one created resource carries a block-time-forwarder call. The forwarder logs nothing itself; the adapter emits `ForwarderCallExecuted { untrusted_forwarder, input, output }` for the call, with `output = [0]`, and fails the settlement with `ForwarderCallOutputMismatch` if the returned byte differs from the proof's (the test "reverts on unexpected forwarder call output" settles `batch_groth16_mismatch.json` to show it).

### Step 2: See Verification Fail

The test **"rejects a tampered tx (proof binding)"** settles the fixture with one byte of its transaction changed. The Groth16 proof commits to the journal of the transaction's `AggregationInstance`; changing the transaction changes that journal, so the verifier rejects the proof: the Groth16 verifier with `VerificationError` (6000), or, in mock mode, the mock verifier with `ClaimDigestMismatch` (6600).

### Step 3: Understand the Flow

A settlement (`execute`, or `execute_from_txdata` after a TxData upload) runs in pa-evm's order:

1. **Checks** — the transaction carries an aggregation and a delta proof, the compliance VK matches, and the kind tree is the stored or the empty one.
2. **Per action**, pa-evm's `_processAction`: each resource in the order of the action's `resource_instances` is checked against the denylist for its kind; a consumed one's root must be a known root and its nullifier's marker PDA is created, which refuses a spent nullifier; a created one's commitment is added to the tree; then the resource's forwarder calls run and its payload events are emitted. Then `ActionExecuted`.
3. **Proof verification**, as pa-evm's `_verifyGlobalProofs` — the delta proof; then the aggregation proof's selector is checked and the proof verified by a CPI to the RISC0 verifier router, which routes the seal to the verifier registered for its selector.
4. **Root** — if the transaction created commitments, the tree's root is computed, its marker PDA is recorded and `CommitmentTreeRootAdded` emitted.
5. `TransactionExecuted`.

### How the Forwarder Works

The forwarder implements a single instruction, `forward_call`:

```rust
pub fn forward_call(
    ctx: Context<ForwardCall>,
    _logic_ref: [u8; 32],  // The calling resource's logic ref (unused by this forwarder)
    input: Vec<u8>,        // 8 bytes: expected timestamp as i64 LE
) -> Result<Vec<u8>> {
    if input.len() != 8 {
        return Err(ErrorCode::InvalidInput.into());
    }
    let expected_time = i64::from_le_bytes(input.try_into().map_err(|_| ErrorCode::InvalidInput)?);
    let current_time = ctx.accounts.clock.unix_timestamp;

    let result = match expected_time.cmp(&current_time) {
        Ordering::Less => RESULT_LT,
        Ordering::Greater => RESULT_GT,
        Ordering::Equal => RESULT_EQ,
    };

    Ok(vec![result])
}
```

The adapter's CPI passes the resource's `logic_ref` and the call's `input`. After the call, it decodes the returned `Vec<u8>` from the return data and compares it with the call's `expected_output`.

### How External Calls Are Encoded

Each external call is one entry in a resource's `app_data.external_payload`, inside the transaction's `AggregationInstance`:

```rust
pub struct SolanaExternalCall {
    pub program_id: [u8; 32],       // Forwarder program ID
    pub instruction_data: Vec<u8>,  // Passed as `input` to forward_call
    pub expected_output: Vec<u8>,   // Must equal the returned Vec<u8>, empty included
    pub output_mode: OutputMode,    // ReturnData (only variant)
    pub num_accounts: u8,           // Accounts in this call's segment, including the forwarder
}
```

The fixture generator (`tools/fixture-gen`) encodes this structure with the forwarder's program ID, a timestamp, and the expected comparison result. The byte-level format is in `docs/INTEGRATION.md`, "External call encoding".

### Assumption Boundary (EVM Parity)

The Solana adapter mirrors pa-evm's trust model:

1. Aggregation proof verification is bound to the journal re-derived from the transaction's `AggregationInstance` via `AggregationInstance::to_journal()` (`anoma-rm-core`), matching pa-evm V2's `Aggregation.toJournal`.
2. External call execution and output checks read the same instance's per-resource `app_data.external_payload`.
3. Because (1) and (2) read the same instance, any change to a call flows into the aggregation journal and invalidates the proof: no duplicated wire field can diverge.

### How the Test Passes Accounts

The test provides the forwarder and its dependencies via `remaining_accounts`:

```typescript
const allRemainingAccounts = [
  ...nullifierPdas,  // Writable PDAs for nullifier marking
  { pubkey: blockTimeForwarderId, isWritable: false, isSigner: false },
  { pubkey: SYSVAR_CLOCK_PUBKEY, isWritable: false, isSigner: false },
];
```

After the nullifier markers, each external call takes the next `num_accounts` accounts, in the order the calls run.

### Create Your Own Forwarder

1. **Scaffold the program**: create `programs/my-forwarder/` (`anchor new my-forwarder` from `solana-pa-prototype/`).

2. **Implement `forward_call`** in `programs/my-forwarder/src/lib.rs`:
   ```rust
   use anchor_lang::prelude::*;

   // The address comes from env/<cluster>.env (env/README.md).
   declare_id!(Pubkey::from_str_const(env!("MY_FORWARDER_PROGRAM_ID")));

   #[program]
   pub mod my_forwarder {
       use super::*;

       pub fn forward_call(
           ctx: Context<ForwardCall>,
           logic_ref: [u8; 32],
           input: Vec<u8>,
       ) -> Result<Vec<u8>> {
           // Your logic here
           let output = vec![/* result bytes */];
           Ok(output)
       }
   }

   #[derive(Accounts)]
   pub struct ForwardCall<'info> {
       // Accounts your forwarder needs
   }
   ```

3. **Register and build**: add a row to `PROGRAM_TABLE` in `scripts/validator-deploy.sh` (every program under `programs/` needs one, or builds fail), give the program an address in `env/localnet.env` (`MY_FORWARDER_PROGRAM_ID=<any public key>`: the local validator loads it at genesis there, so no keypair is needed), then run `./scripts/dev.sh anchor-build`.

4. **Update `fixture-gen`** to encode a `SolanaExternalCall` with your forwarder's program ID, input, expected output and account count.

5. **Update tests** to include your forwarder's program and required accounts in `remaining_accounts`.

---

## Testing Against the Adapter From Another Repository

`crates/integration-test` (`anoma-pa-solana-integration-test`) implements [pa-testkit](https://github.com/anoma/pa-testkit)'s `Environment` and `ProtocolAdapter` for this adapter. A test proves actions with pa-testkit and settles them on a real adapter:

```toml
anoma-pa-solana-integration-test = { git = "https://github.com/anoma/solana-protocol-adapter", tag = "<tag>" }
```

```rust
use anoma_pa_solana_integration_test::envs::local::Environment;

let mut env = Environment::setup_bare().await?;
let tx = anoma_pa_testkit::prove_actions(&env, &actions).await?;
anoma_pa_testkit::execute_tx(&mut env, tx).await?;
```

- **`local`** (default feature): an offline [surfpool](https://github.com/txtx/surfpool) runtime with the verifier router and Program Metadata program copies, the mock verifier, and the adapter build the crate ships (`crates/integration-test/programs/`, the deterministic build of the tag, which CI checks), initialized with the mock selector; pa-testkit's local prover.
- **`e2e`**: by default (`E2E_RUNTIME=local`), the local environment's runtime with devnet's Groth16 verifier in place of the mock one: its copy and its router entry from `devnet-programs/`, the adapter initialized with the selector that entry names. With `E2E_RUNTIME=devnet`, a runtime forking devnet (`DEVNET_RPC_URL`), on the adapter devnet runs with the state it holds, except that the default signer takes its ownership (the fork's state rewritten) so the tests can make the owner's calls; the kind tree root recorded for devnet is checked against the one it stores. With `E2E_RUNTIME=cluster`, the cluster itself (`E2E_RPC_URL`): the tests' transactions go to it, signed and paid for by the keypair at `E2E_PAYER` (by default `solana-pa-prototype/scripts/devnet-wallet.json`), on the adapter at its `env/devnet.env` address with the state the cluster holds, and the same kind tree check. A live cluster is sent settlements and the payer's own setup only. Every instruction of every transaction the environment sends (the owner's calls, `env.send`, and each settlement's transactions with the instructions forwarders put before it) is checked against an allowlist before anything is sent: the adapter's settlement, upload and read instructions; any instruction of the system, compute-budget, ed25519, SPL Token, Token-2022 and associated-token programs; and the instructions a consumer registers for its own program with `env.protocol_adapter.allow_on_live_cluster(program, discriminator)`. Everything else, every upgradeable-loader instruction and every other adapter instruction among them, is refused ("refused on a live cluster: <program>/<instruction>"), the harness's own suite (`harness-test --e2e`) refuses the runtime, which runs only a consumer's explicit settlement e2e tests (the forwarder's wrap, transfer and unwrap), and a test cannot deploy programs or set accounts directly (`env.surfnet()` is an error). Neither devnet runtime takes a public RPC endpoint (`api.devnet.solana.com`, `api.testnet.solana.com`, `api.mainnet-beta.solana.com`, in any case, with any port, with or without a trailing dot). `E2eConfig` reads these settings and `Environment::setup` takes them, for a consumer that sets up its own programs per runtime. Either way, real proofs, from pa-testkit's queue prover (`QUEUE_BASE_URL`, `QUEUE_AUTH_TOKEN`) or, with `E2E_PROVER=local` (the default without `QUEUE_BASE_URL`), its risc0 prover on this machine, whose Groth16 step needs a container runtime (the Nix shell's podman).

`ProtocolAdapter::settle` settles the way every submitter does (the client crate's submission, `Submission::prepare` and `plan_settlement`: one v1 transaction carrying the input when it fits, otherwise the upload, `execute_from_txdata` and the upload's close) and returns pa-testkit's `Outcome`: the events the adapter emitted, read back, or the `Refusal` its error names (the first program to fail in the runtime's simulation and the Anchor error it returned; any error of the verifier refuses the proof). Any other failure is an error, with the runtime's log. The adapter's tree and latest root come from its state account. `env.protocol_adapter.commitment_tree` keeps the commitments the harness's settlements created and gives the path to each; the root each settlement emits must be the adapter's tree before it with the settlement's commitments added. A settlement another submitter makes in between (on a live cluster, anyone's) starts a new tree from the adapter's state, and a path to an earlier commitment leads to the root the adapter held then, one of its historical roots. The owner's calls (pause, unpause, the kind tree root, the logic-ref denylist) are signed by the default signer, which owns the adapter. A transaction whose proof calls a forwarder settles once the forwarder is registered: the proof commits each call but not its accounts, so `env.protocol_adapter.forwarders.register(program, forwarder)` names, for that program, a `Forwarder` (the client crate's `forwarders` module, which each forwarder's own client implements) that gives each call its CPI segment and any instructions that must precede the settlement (a wrap's ed25519 signature check). A call to an unregistered program fails before anything is sent. A consumer deploys its own program with `env.deploy_program` and sends its setup (a mint, a token account, an approval) with `env.send`, which the default signer pays for. `env.protocol_adapter.submit` settles as `settle` does and returns the settlement as `executed::Executed` (its log, the compute units it used, and the events each program emitted by self-invocation, which `events::<E>` decodes as one of the client's generated event types) or the refusal; `settled` requires the settlement. `env.protocol_adapter.prepare` gives a transaction's `Submission`, and `estimate` runs the client's `Submission::estimate` of it on the runtime's state. The local environment's `deploy_test_forwarder` deploys the adapter's test forwarder, whose log mode fills a transaction's log budget. The suite's block-time calls deploy the example block-time forwarder in either environment. `env.write_buffer` places a program in a loader buffer, the code an upgrade instruction installs, and `env.take_ownership` makes a key the adapter's owner.

A test reads the environment through its public fields and accessors (the runtime's RPC client, for reads, and the adapter's address are `env.protocol_adapter.rpc` and `.program`; the funded default signer's address is `.payer_pubkey()`, and its keypair `.payer()`, an error on a live cluster, where everything the payer signs goes through `env.send` and its allowlist), the adapter as the client crate's instance (`env.protocol_adapter.instance()`, its reads and instruction builders), and surfpool's runtime (`env.surfnet()`). `suite_tests!` emits pa-testkit's chain-agnostic tests for an environment: every one of them, in both environments.

## Building a Client

Clients submit RM transactions to the adapter for settlement. `docs/INTEGRATION.md` is the full contract; `client/` holds the builders the operator scripts and tests use.

### Transaction Flow

Settlements are v1 transactions (SIMD-0385: up to 4,096 bytes, no address lookup tables, the compute budget in the message header). The header carries a compute-unit limit, a 256 KiB heap frame and the loaded-account-data limit, which a v1 transaction must state. web3.js 1.x cannot build v1 messages: use `@solana/kit` (the suite's `sendSettlementV1` in `tests/utils/helpers.ts`), or the Rust client crate's `transaction_message`.

1. **Settle in one transaction** when it fits: the instructions that must precede the settlement (a forwarder's signature checks), then pa-evm's `execute` carrying the transaction (pa-evm's `Transaction` type, `docs/INTEGRATION.md`):
   ```typescript
   const execute = await program.methods.execute(transaction)
     .accounts({
       paState,
       payer,
       systemProgram,
       newRootMarker,       // the post-settlement root's marker PDA; null when the transaction creates nothing
       verifierRouterProgram,
       router: routerPda,
       verifierEntry: verifierEntryPda,
       verifierProgram: groth16VerifierId,
     })
     .remainingAccounts([
       // Nullifier marker PDAs (one per consumed resource)
       ...nullifierPdas.map(pubkey => ({ pubkey, isWritable: true, isSigner: false })),
       // External call segments (forwarder program + its required accounts)
       { pubkey: forwarderProgramId, isWritable: false, isSigner: false },
       { pubkey: forwarderAccount1, isWritable: false, isSigner: false },
       // ... more forwarder accounts
     ])
     .instruction();
   // Send [...preceding, execute] as one v1 transaction.
   ```

2. **Otherwise upload its Borsh encoding first**, then execute it from the upload with `execute_from_txdata`, which takes `execute`'s accounts plus the upload's:
   ```typescript
   await program.methods.txdataInit(uploadId, capacity, expiresSlot)
     .accounts({ txData, authority, systemProgram })
     .rpc();
   for (let offset = 0; offset < payload.length; offset += chunkSize) {
     await program.methods.txdataWrite(uploadId, offset, payload.subarray(offset, offset + chunkSize))
       .accounts({ txData, authority })
       .rpc();
   }
   // Send [...preceding, executeFromTxdata(uploadId)] as one v1 transaction, then txdataClose.
   ```

### Deriving PDAs

```typescript
const PA_STATE_SEED = Buffer.from("pa_state");
const NULLIFIER_SEED = Buffer.from("nullifier");
const TX_DATA_SEED = Buffer.from("tx_data");
const ROOT_MARKER_SEED = Buffer.from("root");

// PA state (singleton)
const [paState] = PublicKey.findProgramAddressSync([PA_STATE_SEED], programId);

// Nullifier marker (one per consumed nullifier)
const [nullifierPda] = PublicKey.findProgramAddressSync(
  [NULLIFIER_SEED, paState.toBuffer(), nullifierBytes],
  programId
);

// TxData account
const uploadIdLe = Buffer.alloc(8);
uploadIdLe.writeBigUInt64LE(BigInt(uploadId));
const [txData] = PublicKey.findProgramAddressSync(
  [TX_DATA_SEED, authority.toBuffer(), uploadIdLe],
  programId
);

// Root marker
const [rootMarker] = PublicKey.findProgramAddressSync(
  [ROOT_MARKER_SEED, paState.toBuffer(), rootBytes],
  programId
);
```

### remaining_accounts Layout

The adapter expects `remaining_accounts` in this order:

1. **Nullifier PDAs** (N accounts, writable) - One per consumed resource, in instance order
2. **External call segments** - One per call, in the order the calls run; each is the forwarder program account followed by the accounts that forwarder needs, `num_accounts` in all
3. **Historical root markers** (optional, read-only) - For transactions anchored to historical roots. Position-independent: validity is checked by scanning the whole list.

The **new root marker PDA** is not part of `remaining_accounts`: it is the
optional named `new_root_marker` account of `execute`/`execute_from_txdata`
(writable). A settlement that creates commitments must pass the marker PDA of
the post-settlement root; one that creates nothing produces no root and must
omit it. A marker missing where one is required fails with `RootMarkerMissing`,
one passed where none belongs with `RootMarkerUnexpected`, and one at another
address with `RootPdaMismatch`.

---

## Fixtures

Fixtures contain pre-generated RM transactions with valid proofs, committed because real proving takes hours of CPU for the full set. The suite runs on one deployment, so each fixture has one role: settled by exactly one test, settled by whichever test first needs a settled fixture to resubmit (`batch_groth16_resubmitted.json`), or never settled (`batch_groth16_rejected.json` and its error variants, the deliberate-failure forwarder fixtures). A spend through a Merkle path (the historical-root consumer) depends on the tree the deployment holds when the spent resource settles, so it is a fresh-phase test: `regen-fixtures.sh` proves it over the committer's own leaf, the first commitment `tests/fresh/` settles, and the test checks that its fixture's root is the one the deployment will hold before settling anything.

### Fixture Format

```json
{
  "name": "batch_groth16",
  "format": "solana-protocol-adapter:Transaction(borsh)",
  "aggregation_strategy": "batch",
  "aggregation_proof_type": "groth16",
  "selector": "0x73c457ba",
  "tx_b64": "<base64 of the Borsh-encoded adapter Transaction>",
  "tx_tampered_b64": "<base64 of a tampered clone's encoding>",
  "consumed_nullifiers_b64": ["<base64>", ...],
  "created_commitments_b64": ["<base64>", ...],
  "historical_roots_b64": ["<base64>", ...]
}
```

`name` is what the fixture's resource nonces derive from: its file stem, followed by `/<salt>` when generated with `--salt`. `historical_roots_b64` is present only for fixtures anchored to a historical root.

### Generating Fixtures

`./scripts/dev.sh regen-fixtures <real|mock> [--out DIR] [--salt SALT] [--kind-tree PATH]` regenerates the whole set (a salt sets every nonce apart from earlier runs, so the set settles on a deployment that already holds another run's); `./scripts/dev.sh gen-fixtures <shape> [options] OUT` generates one (`gen-fixtures --help` lists the shapes). Proving runs locally by default; its Groth16 step needs a container runtime (the Nix shell provides podman behind a `docker` wrapper). Setting `QUEUE_BASE_URL` and `QUEUE_AUTH_TOKEN`, or passing `--prover queue`, sends the proving jobs to the AnomaPay workers queue instead.

The fixtures' external calls ride on pa-testkit's pass-through logic (`anoma_pa_testkit::fixtures::passthrough`), whose guest pa-testkit ships prebuilt.

### Fixture Staleness

Fixtures embed program IDs (the block-time and test forwarders') and depend on the guest image IDs. If either changes, the fixtures must be regenerated; `anchor-test` checks that the primary fixture names the current block-time forwarder.

---

## Deployment

### Local Testing

The local validator and the tests never touch the network. `devnet-programs/` holds a committed copy of the RISC0 verifier router, the Groth16 verifier, their state accounts and the Program Metadata program as they are on devnet (`DEVNET_CLONE_PROGRAMS`, `DEVNET_CLONE_ACCOUNTS` in `scripts/validator-deploy.sh`), and `start_validator` loads them at genesis. `./scripts/dev.sh refresh-devnet-programs --url <devnet rpc>` replaces the copy with devnet's current state:

| Address | Account |
|---|---|
| `BetEAE4npinksQBxvqUN1KkCVjYFJywWao45MSWtp5yg` | Verifier router program |
| `2Yfa83Lzbn71ie3J1KQRiNQz1qHnvVm8gkBCpXZQ7ajD` | Groth16 verifier program |
| `9ZJmYSYaYq38GfwQMsEw5gkzfr94Vbzw6Nv53yQuCv2S` | Router PDA (initialized state) |
| `4ktbrXwBXZMoND5qb3J6abS1m8KqwUtCjjDBebJ4vqey` | Verifier entry PDA (Groth16 selector registered) |

### A Local Validator With the Programs

```bash
cd solana-pa-prototype
./scripts/dev.sh validator-deploy                       # every program loaded at genesis, kept running
# or, on a running local validator:
./scripts/dev.sh deploy all --cluster localnet           # deploys and initializes (see OPERATIONS.md for the PA_* variables)
```

### Deploy to a Real Cluster

Deployment, initialization, upgrades, pausing, and retirement procedures for
devnet/mainnet live in
[`solana-pa-prototype/docs/OPERATIONS.md`](solana-pa-prototype/docs/OPERATIONS.md).

---

## Troubleshooting

### `nix develop` Fails

Ensure flakes are enabled:
```bash
nix --extra-experimental-features 'nix-command flakes' develop
```

### Unsupported Host: `aarch64-linux`

The pinned Agave `v4.3.0` release does not publish `aarch64-unknown-linux-gnu` binaries.
Use an `x86_64-linux` host (or macOS) for this repo's pinned Nix workflow.

### Validator Won't Start / Connection Refused

The validator may have crashed or port 8899 is in use:
```bash
# Check if port is in use
lsof -i :8899

# Clean up and retry
./scripts/dev.sh clean
./scripts/dev.sh anchor-test
```

### DeclaredProgramIdMismatch (Error 4100)

A program runs at another address than the one compiled into it: its binary in `target/deploy/` was built from another cluster's `env/<cluster>.env`, or before an address there changed. Rebuild it:
```bash
./scripts/dev.sh anchor-build
```

### Fixture Generation Fails

`fixture-gen` needs a container runtime for local Groth16 proving. Check it is available and that `fixture-gen` builds and starts:
```bash
./scripts/dev.sh run docker --version
./scripts/dev.sh run cargo build --locked --manifest-path tools/fixture-gen/Cargo.toml
./scripts/dev.sh run tools/fixture-gen/target/debug/fixture-gen --help
```

### Slow First Build

The first build downloads and compiles many dependencies. Subsequent builds reuse the local Nix/cargo caches and are much faster.
