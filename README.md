# Solana Protocol Adapter

This repository holds the Solana port of the [EVM Protocol Adapter V2](https://github.com/anoma/pa-evm/tree/next). It uses the RISC0 proving backend.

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

This repository does not build the RISC0 verifier programs. The test tooling copies them from devnet: the deployed verifier router, the Groth16 verifier and their state accounts.

## Local Development Setup

### Prerequisites

- Nix with flakes enabled (`nix --version`).
- A host platform that the pinned Agave toolchain supports: `x86_64-linux`, `x86_64-darwin` or `aarch64-darwin`.

### Run the Integration Suite

```bash
# Clone the repository
git clone https://github.com/anoma/solana-protocol-adapter
cd solana-protocol-adapter/solana-pa-prototype

# Build and run the integration suite (dev.sh enters the pinned Nix shell itself)
./scripts/dev.sh anchor-test
```

The script does these steps:

1. It builds the programs at the addresses in `env/localnet.env`.
2. It starts one validator. At genesis, the validator loads the programs, the devnet verifier stack and the Program Metadata program. The devnet programs come from the committed copy in `devnet-programs/`.
3. It runs the spec files under `tests/` (except `tests/utils/`) against that one validator. Thus the deployment collects all the history that the suite makes.
4. It runs `tests/fresh/` first. These files work only on a fresh deployment, for example the initialization tests.
5. It runs every other file next. Each file builds on the state that it finds.
6. It runs `tests/terminal/` last, in numbered order. These files make changes after which no later test can run: denials, marker teardown and the renounced ownership.
7. It runs each upgrade-path file (`tests/upgrade/<program>.ts`) on a validator of its own. That validator starts on the previous build of the program.

### Proof Modes

The integration suite runs in one of two proof modes:

- **real** (default): The fixtures carry Groth16 aggregation proofs (selector `0x2f34b762`, risc0 3.2.0). The RISC0 Groth16 verifier, copied from devnet, verifies them on chain. To regenerate them, you must do full proving, which needs hours of CPU for the set and a container runtime: `./scripts/dev.sh regen-fixtures real`.
- **mock** (`./scripts/dev.sh anchor-test --mode mock`, or `PA_TEST_MODE=mock`): The fixtures carry mock seals (selector `0xffffffff`). Only the `mock-verifier` program accepts them, and that program exists only on localnet. At genesis, a synthetic `VerifierEntry` account of the validator registers `mock-verifier` in the RISC0 router. The transactions are byte-identical to the real fixtures, except for the seal. Generation executes the circuits without proving and takes seconds: `./scripts/dev.sh regen-fixtures mock`.

The adapter program is identical in both modes. Each deployment pins one verifier selector at `initialize`. Thus a deployment that pins the Groth16 selector never accepts mock seals.

`regen-fixtures` regenerates the complete set of one mode, one fixture after the other. `scripts/regen-fixtures.sh` is the single copy of the recipe. To generate one fixture, use `./scripts/dev.sh gen-fixtures <shape> [options] OUT`.

### Available Commands

| Command | Description |
|---------|-------------|
| `./scripts/dev.sh anchor-test [--mode mock] [spec file...]` | Build the programs and run the integration suite on one validator. Spec files restrict the run to them |
| `./scripts/dev.sh test` | Run the Rust unit tests |
| `./scripts/dev.sh fmt` / `clippy` | Format check / lints with CI's flags |
| `./scripts/dev.sh anchor-build` | Development build of the programs (dev-teardown enabled) |
| `./scripts/dev.sh release-build` | Production build (verifies that dev-only instructions are absent) |
| `./scripts/dev.sh validator` | Start a local validator with the devnet programs (verifier stack, Program Metadata), without the workspace programs |
| `./scripts/dev.sh validator-deploy` | Build, start a validator with every program loaded at genesis, and keep it running for external clients |
| `./scripts/dev.sh gen-fixtures` / `regen-fixtures` | Generate one fixture / regenerate the complete set of one proof mode |
| `./scripts/dev.sh fixture-gen-lint` / `fixture-gen-test` | fixture-gen's format check and clippy / its tests with pa-testkit's mock prover (circuits checked natively, nothing is proven), as CI's Fixture Gen job runs them (`dev.sh clippy` runs `fixture-gen-lint` too) |
| `./scripts/dev.sh harness-lint` | The integration-test harness's format check and clippy, as CI's Harness job runs them (`dev.sh clippy` runs it too) |
| `./scripts/dev.sh harness-test [--e2e]` | The integration-test harness's tests on surfpool, and the unit tests of its e2e environment. With `--e2e`: its e2e cases with real proofs, on surfpool (`E2E_RUNTIME=devnet` on a fork of devnet, `DEVNET_RPC_URL`), in release mode. The queue proves them (`QUEUE_BASE_URL`, `QUEUE_AUTH_TOKEN`), or this machine proves them with `E2E_PROVER=local`. The suite refuses `E2E_RUNTIME=cluster`, which runs only the explicit settlement e2e tests of a consumer (the forwarder's wrap, transfer and unwrap) |
| `./scripts/dev.sh upgrade-check` | On a fresh local validator, initialize the PA and upgrade it through its own `upgrade`. Require the result to be the deterministic build |
| `./scripts/dev.sh harness-programs [--check]` | Write the harness's program binaries (the deterministic builds). `--check` fails when the committed binaries are not these builds |
| `./scripts/dev.sh idl-write` / `idl-check` | Write the production IDLs: the adapter's to `solana-pa-prototype/idl/protocol_adapter.json` (the IDL that every release tag holds), and the test forwarder's to `crates/integration-test/idls/test_forwarder.json` (the harness's bindings of it). `idl-check` fails when a committed file is not the IDL of a fresh production build (CI runs it) |
| `./scripts/dev.sh ops-flags-test` | Check that `scripts/ops.sh` refuses every flag and argument that a command does not take, and accepts the ones that it takes (no build, no network; CI runs it) |
| `./scripts/dev.sh lock-check` / `lock-sync` | Check that each Cargo.lock is the resolution of its manifests and that the lockfiles agree on shared dependencies / re-lock them to the manifests |
| `./scripts/dev.sh lockfiles-test` | Check that the node modules install and the deterministic build refuse a `yarn.lock` or `Cargo.lock` that their manifests disagree with, and leave it unchanged (no network; CI runs it) |
| `./scripts/dev.sh update-deps` | Regenerate `yarn.lock`. Only this command changes it. Every other command installs it as committed and fails when it cannot |
| `./scripts/dev.sh coverage` | Unit-test line coverage |
| `./scripts/dev.sh clean` | Remove local validator and test artifacts |
| `./scripts/dev.sh shell` / `run <cmd>` | Interactive Nix shell / one command in it |
| `./scripts/dev.sh <op> --cluster <c>` | Cluster operations (`deploy`, `upgrade`, `init`, `set-kind-tree-root`, `deny-logic-refs`, `close-uploads`, `migrate-state`, `pause`, `unpause`, `status`, `balance`, `idl-publish`, `verify-build`) against `localnet`/`devnet`/`mainnet`. See `scripts/ops.sh` for flags and `docs/OPERATIONS.md` for procedures |

### Rebuilding From Scratch

```bash
./scripts/dev.sh clean
./scripts/dev.sh anchor-test
```

### Updating Toolchain Inputs

To update the pinned Nix dependencies, run this command:

```bash
nix --extra-experimental-features 'nix-command flakes' flake update
```

### Work in the Nix Shell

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

A forwarder is a Solana program that the adapter calls by CPI while it settles a transaction. Forwarders execute side effects, for example token transfers and state updates. A forwarder returns an output, and the adapter compares that output with the output that the proof commits to.

The adapter makes the calls in pa-evm's order. For each resource, it makes the calls that the `app_data` of that resource carries. It makes all calls before it verifies the proof of the transaction. If the verification fails later, the whole transaction reverts.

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

### Accept Calls Only From the Adapter

If a direct call to your forwarder could do harm, for example move tokens, refuse every caller except the adapter. An EVM forwarder compares `msg.sender` with the address of the adapter. Solana has no `msg.sender`, so the `protocol-adapter` crate has the check:

```rust
require!(
    protocol_adapter::caller::is_called_by(&config.protocol_adapter, &ctx.accounts.ix_sysvar),
    ErrorCode::ProtocolAdapterMismatch
);
```

`ix_sysvar` is the instructions sysvar. The check also refuses a call that reaches the forwarder through another program.

### Call Format and Output Rules

1. **Instruction discriminator**: The adapter calls with Anchor's discriminator: `sha256("global:forward_call")[..8]` = `0x9faae00afd696cde`.

2. **Instruction data format**:
   ```
   [discriminator: 8 bytes]
   [logic_ref: 32 bytes]
   [input_len: 4 bytes, little-endian u32]
   [input: N bytes]
   ```

3. **Output as a returned `Vec<u8>`**: The forwarder returns a `Vec<u8>`, as pa-evm's forwarder call returns `bytes`.
   - Anchor sets it as return data in Borsh encoding: a 4-byte little-endian length, then the bytes.
   - Thus an empty output is four bytes of return data. This is different from no return data.
   - The adapter reads the return data immediately after the CPI and decodes it.
   - The output must equal the `expected_output` of the call. The `app_data.external_payload` of the resource carries `expected_output`, inside the proven `AggregationInstance` of the transaction.
   - The adapter fails with `ForwarderCallOutputMismatch` in these cases: the return data is missing, another program set it, or it is not exactly one encoded `Vec<u8>`.
   - Solana limits return data to 1024 bytes, so an output holds at most 1020 bytes.
   - If a forwarder must make more data available, put a digest in its output. Put the full payload in another place, for example an event or a PDA.

---

## Tutorial: BlockTimeForwarder Walkthrough

This tutorial uses the `block-time-forwarder` example program to show how the adapter makes external calls.

### What BlockTimeForwarder Does

The forwarder compares an expected timestamp with the current clock time of Solana. The RM transaction contains the expected timestamp.

| Return Value | Meaning |
|--------------|---------|
| `0` | expected < current (LT) |
| `1` | expected == current (EQ) |
| `2` | expected > current (GT) |

The fixture uses the timestamp `-1`, which is before the Unix epoch. Thus the forwarder returns `0` (LT) for all current times.

### Step 1: Run the Tests

```bash
cd solana-pa-prototype
./scripts/dev.sh anchor-test tests/settle.ts
```

The test **"accepts a valid Groth16 batch aggregation tx and creates root marker"** settles `batch_groth16.json`. The one created resource of that fixture carries a block-time-forwarder call.

The forwarder itself writes no log. For the call, the adapter emits `ForwarderCallExecuted { untrusted_forwarder, input, output }` with `output = [0]`. If the returned byte is different from the byte in the proof, the adapter fails the settlement with `ForwarderCallOutputMismatch`. The test "reverts on unexpected forwarder call output" shows this: it settles `batch_groth16_mismatch.json`.

### Step 2: See Verification Fail

The test **"rejects a tampered tx (proof binding)"** changes one byte of the transaction in the fixture and settles it. The verifier rejects the proof, for this reason:

1. The Groth16 proof commits to the journal of the `AggregationInstance` of the transaction.
2. A change to the transaction changes that journal.
3. Thus the proof does not match. The Groth16 verifier fails with `VerificationError` (6000). In mock mode, the mock verifier fails with `ClaimDigestMismatch` (6600).

### Step 3: Follow the Order of a Settlement

A settlement runs in pa-evm's order. A settlement is `execute`, or `execute_from_txdata` after a TxData upload.

1. **Checks**: The adapter checks these items:
   - The transaction carries an aggregation proof and a delta proof.
   - The compliance VK matches.
   - The kind tree is the stored one or the empty one.
2. **Per action**, as pa-evm's `_processAction`: The adapter processes each resource in the order of the `resource_instances` of the action.
   - It checks the resource against the denylist for its kind.
   - For a consumed resource, the root must be a known root. The adapter creates the marker PDA of its nullifier. This step refuses a nullifier that is already spent.
   - For a created resource, the adapter adds its commitment to the tree.
   - Then the forwarder calls of the resource run, and the adapter emits its payload events.
   - After all resources of the action, the adapter emits `ActionExecuted`.
3. **Proof verification**, as pa-evm's `_verifyGlobalProofs`:
   - The adapter verifies the delta proof.
   - It checks the selector of the aggregation proof.
   - It verifies the aggregation proof by a CPI to the RISC0 verifier router. The router sends the seal to the verifier that is registered for its selector.
4. **Root**: If the transaction created commitments, the adapter computes the root of the tree. It records the marker PDA of that root and emits `CommitmentTreeRootAdded`.
5. The adapter emits `TransactionExecuted`.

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

The CPI of the adapter passes the `logic_ref` of the resource and the `input` of the call. After the call, the adapter decodes the returned `Vec<u8>` from the return data. Then it compares the result with the `expected_output` of the call.

### How External Calls Are Encoded

Each external call is one entry in the `app_data.external_payload` of a resource, inside the `AggregationInstance` of the transaction:

```rust
pub struct SolanaExternalCall {
    pub program_id: [u8; 32],       // Forwarder program ID
    pub instruction_data: Vec<u8>,  // Passed as `input` to forward_call
    pub expected_output: Vec<u8>,   // Must equal the returned Vec<u8>, empty included
    pub output_mode: OutputMode,    // ReturnData (only variant)
    pub num_accounts: u8,           // Accounts in this call's segment, including the forwarder
}
```

The fixture generator (`tools/fixture-gen`) encodes this structure with these values: the program ID of the forwarder, a timestamp and the expected result of the comparison. The section "External call encoding" of `docs/INTEGRATION.md` gives the byte-level format.

### One Instance Binds the Calls to the Proof

The Solana adapter uses the same trust model as pa-evm:

1. The aggregation proof verification uses the journal that `AggregationInstance::to_journal()` (`anoma-rm-core`) derives again from the `AggregationInstance` of the transaction. This matches `Aggregation.toJournal` of pa-evm V2.
2. The external calls and their output checks read the `app_data.external_payload` of each resource in the same instance.
3. Items 1 and 2 read the same instance. Thus a change to a call changes the aggregation journal, and the proof becomes invalid. No field has a second copy on the wire that can be different from the proven one.

### How the Test Passes Accounts

The test gives the forwarder and its dependencies in `remaining_accounts`:

```typescript
const allRemainingAccounts = [
  ...nullifierPdas,  // Writable PDAs for nullifier marking
  { pubkey: blockTimeForwarderId, isWritable: false, isSigner: false },
  { pubkey: SYSVAR_CLOCK_PUBKEY, isWritable: false, isSigner: false },
];
```

After the nullifier markers, each external call takes the next `num_accounts` accounts, in the order that the calls run.

### Create Your Own Forwarder

1. **Make the program**: Create `programs/my-forwarder/` (`anchor new my-forwarder` from `solana-pa-prototype/`).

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

3. **Register the program**: Add a row to `PROGRAM_TABLE` in `scripts/validator-deploy.sh`. Every program under `programs/` needs a row, or the builds fail.

4. **Give the program an address**: Add `MY_FORWARDER_PROGRAM_ID=<any public key>` to `env/localnet.env`. The local validator loads the program at genesis at that address, so you do not need a keypair.

5. **Build**: Run `./scripts/dev.sh anchor-build`.

6. **Update `fixture-gen`**: Encode a `SolanaExternalCall` with the program ID, input, expected output and account count of your forwarder.

7. **Update the tests**: Include the program of your forwarder and its required accounts in `remaining_accounts`.

---

## Testing Against the Adapter From Another Repository

`crates/integration-test` (`anoma-pa-solana-integration-test`) implements the `Environment` and `ProtocolAdapter` of [pa-testkit](https://github.com/anoma/pa-testkit) for this adapter. A test proves actions with pa-testkit and settles them on a real adapter:

```toml
anoma-pa-solana-integration-test = { git = "https://github.com/anoma/solana-protocol-adapter", tag = "<tag>" }
```

```rust
use anoma_pa_solana_integration_test::envs::local::Environment;

let mut env = Environment::setup_bare().await?;
let tx = anoma_pa_testkit::prove_actions(&env, &actions).await?;
anoma_pa_testkit::execute_tx(&mut env, tx).await?;
```

### The `local` Environment

`local` is the default feature. It gives an offline [surfpool](https://github.com/txtx/surfpool) runtime and pa-testkit's local prover. The runtime contains these programs:

- Copies of the verifier router and the Program Metadata program.
- The mock verifier.
- The adapter build that the crate ships (`crates/integration-test/programs/`). This is the deterministic build of the tag, which CI checks. The adapter is initialized with the mock selector.

### The `e2e` Environment

The `e2e` feature selects its runtime with `E2E_RUNTIME`. `E2eConfig` reads these settings, and `Environment::setup` takes them. Thus a consumer can set up its own programs for each runtime.

- **`E2E_RUNTIME=local`** (default): The runtime of the local environment, with the Groth16 verifier of devnet in place of the mock verifier. The verifier copy and its router entry come from `devnet-programs/`. The adapter is initialized with the selector that this entry names.
- **`E2E_RUNTIME=devnet`**: A runtime that forks devnet (`DEVNET_RPC_URL`). The tests run on the adapter that devnet runs, with the state that it holds. One change applies: the harness rewrites the state of the fork so that the default signer owns the adapter. Thus the tests can make the calls of the owner. The harness checks the kind tree root that is recorded for devnet against the root that the adapter stores.
- **`E2E_RUNTIME=cluster`**: The cluster itself (`E2E_RPC_URL`). The transactions of the tests go to the cluster. The keypair at `E2E_PAYER` signs them and pays for them. By default, this keypair is `solana-pa-prototype/scripts/devnet-wallet.json`. The tests run on the adapter at its `env/devnet.env` address, with the state that the cluster holds. The harness does the same kind tree check.

Both devnet runtimes refuse a public RPC endpoint: `api.devnet.solana.com`, `api.testnet.solana.com` and `api.mainnet-beta.solana.com`. The check ignores case, ports and a trailing dot.

All e2e runtimes use real proofs. pa-testkit's queue prover makes them (`QUEUE_BASE_URL`, `QUEUE_AUTH_TOKEN`). With `E2E_PROVER=local`, pa-testkit's risc0 prover makes them on this machine. `E2E_PROVER=local` is the default when `QUEUE_BASE_URL` is not set. The Groth16 step of the local prover needs a container runtime (the podman of the Nix shell).

### Limits on a Live Cluster

The environment sends only settlements and the setup of the payer to a live cluster. Before it sends a transaction, it checks every instruction against an allowlist. The check covers the calls of the owner, `env.send`, and each settlement's transactions, including the instructions that forwarders put before the settlement. The allowlist contains these instructions:

- The settlement, upload and read instructions of the adapter.
- All instructions of these programs: system, compute-budget, ed25519, SPL Token, Token-2022 and associated-token.
- The instructions that a consumer registers for its own program with `env.protocol_adapter.allow_on_live_cluster(program, discriminator)`.

The environment refuses all other instructions with "refused on a live cluster: <program>/<instruction>". These include every upgradeable-loader instruction and every other adapter instruction. The suite of the harness (`harness-test --e2e`) refuses the cluster runtime. That runtime runs only the explicit settlement e2e tests of a consumer (the forwarder's wrap, transfer and unwrap). A test cannot deploy programs or set accounts directly: `env.surfnet()` returns an error.

### How the Harness Settles

`ProtocolAdapter::settle` settles as every submitter does. It uses the submission of the client crate: `Submission::prepare` and `plan_settlement`.

- If the input fits, it sends one v1 transaction that carries the input.
- If not, it sends the upload, then `execute_from_txdata`, then the close of the upload.

`settle` returns pa-testkit's `Outcome`. The `Outcome` holds the events that the adapter emitted, read back, or the `Refusal` that its error names. The `Refusal` names the first program that failed in the simulation of the runtime, and the Anchor error that it returned. Any error of the verifier refuses the proof. Any other failure is an error, with the log of the runtime.

`env.protocol_adapter.submit` settles as `settle` does. It returns the settlement as `executed::Executed`, or the refusal. `Executed` holds the log, the compute units that the settlement used, and the events that each program emitted by self-invocation. `events::<E>` decodes these events as one of the generated event types of the client. `settled` requires that the settlement succeeds.

`env.protocol_adapter.prepare` gives the `Submission` of a transaction. `estimate` runs the client's `Submission::estimate` of that submission on the state of the runtime.

### How the Harness Tracks the Commitment Tree

The harness reads the tree and the latest root of the adapter from its state account. `env.protocol_adapter.commitment_tree` keeps the commitments that the settlements of the harness created, and it gives the path to each. The root that each settlement emits must be the tree of the adapter before the settlement, plus the commitments of the settlement.

Another submitter can make a settlement in between. On a live cluster, this can be any person. In that case, the harness starts a new tree from the state of the adapter. A path to an earlier commitment then leads to the root that the adapter held at that time, which is one of its historical roots.

### How to Register a Forwarder

A transaction whose proof calls a forwarder settles only after you register the forwarder. The reason is that the proof commits each call but not its accounts.

`env.protocol_adapter.forwarders.register(program, forwarder)` names a `Forwarder` for that program. `Forwarder` is in the `forwarders` module of the client crate, and the client of each forwarder implements it. The `Forwarder` gives each call its CPI segment. It also gives the instructions that must come before the settlement, for example the ed25519 signature check of a wrap. A call to an unregistered program fails before the harness sends anything.

### Owner Calls, Setup and Test Programs

- The default signer owns the adapter, and it signs the calls of the owner: pause, unpause, the kind tree root and the logic-ref denylist.
- A consumer deploys its own program with `env.deploy_program`.
- A consumer sends its setup with `env.send`, for example a mint, a token account or an approval. The default signer pays for it.
- `deploy_test_forwarder` of the local environment deploys the test forwarder of the adapter. Its log mode fills the log budget of a transaction.
- The block-time calls of the suite deploy the example block-time forwarder in both environments.
- `env.write_buffer` puts a program in a loader buffer. An upgrade instruction installs the code of that buffer.
- `env.take_ownership` makes a key the owner of the adapter.

### What a Test Can Read

A test reads the environment through its public fields and accessors:

- `env.protocol_adapter.rpc` is the RPC client of the runtime, for reads. `env.protocol_adapter.program` is the address of the adapter.
- `.payer_pubkey()` is the address of the funded default signer. `.payer()` is its keypair. On a live cluster, `.payer()` returns an error, and everything that the payer signs goes through `env.send` and its allowlist.
- `env.protocol_adapter.instance()` is the adapter as an instance of the client crate, with its reads and instruction builders.
- `env.surfnet()` is the surfpool runtime.

`suite_tests!` emits all chain-agnostic tests of pa-testkit for an environment. It emits every one of them in both environments.

## Building a Client

Clients submit RM transactions to the adapter for settlement. `docs/INTEGRATION.md` is the full contract. `client/` holds the builders that the operator scripts and the tests use.

### Transaction Flow

Settlements are v1 transactions (SIMD-0385). A v1 transaction has these properties:

- It is at most 4,096 bytes.
- It has no address lookup tables.
- Its message header holds the compute budget. A v1 transaction must state a compute-unit limit, a heap frame and a loaded-account-data limit. The settlement uses a 256 KiB heap frame.

web3.js 1.x cannot build v1 messages. Use `@solana/kit` (the suite's `sendSettlementV1` in `tests/utils/helpers.ts`) or `transaction_message` of the Rust client crate.

1. **If the transaction fits, settle in one transaction**. First put the instructions that must come before the settlement, for example the signature checks of a forwarder. Then put pa-evm's `execute`. It carries the transaction as pa-evm's `Transaction` type (`docs/INTEGRATION.md`):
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

2. **If not, upload its Borsh encoding first**. Then execute it from the upload with `execute_from_txdata`. This instruction takes the accounts of `execute` and the accounts of the upload:
   ```typescript
   await program.methods.txdataInit(uploadId, capacity)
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

1. **Nullifier PDAs** (N accounts, writable): One for each consumed resource, in instance order.
2. **External call segments**: One for each call, in the order that the calls run. Each segment is the forwarder program account, then the accounts that the forwarder needs. A segment has `num_accounts` accounts in total.
3. **Historical root markers** (optional, read-only): For transactions that use historical roots. Their position does not matter, because the adapter scans the whole list to check them.

The **new root marker PDA** is not part of `remaining_accounts`. It is the optional named account `new_root_marker` of `execute` and `execute_from_txdata` (writable).

- A settlement that creates commitments must pass the marker PDA of the root after the settlement.
- A settlement that creates nothing makes no root, and it must not pass the marker.

The adapter fails in these cases:

- `RootMarkerMissing`: a required marker is missing.
- `RootMarkerUnexpected`: a marker is passed where none is allowed.
- `RootPdaMismatch`: the marker is at a different address.

---

## Fixtures

Fixtures contain pre-generated RM transactions with valid proofs. The repository commits them, because real proving of the full set takes hours of CPU.

The suite runs on one deployment, so each fixture has one role:

- Exactly one test settles it.
- The first test that needs a settled fixture to submit again settles it (`batch_groth16_resubmitted.json`).
- No test settles it: `batch_groth16_rejected.json` and its error variants, and the forwarder fixtures that must fail.

A spend through a Merkle path depends on the tree that the deployment holds when the spent resource settles. The historical-root consumer fixture is such a spend, so its test is in `tests/fresh/`. `regen-fixtures.sh` proves it over the leaf of the committer fixture. That leaf is the first commitment that `tests/fresh/` settles. Before the test settles anything, it checks that the root of its fixture is the root that the deployment will hold.

### Fixture Format

```json
{
  "name": "batch_groth16",
  "format": "solana-protocol-adapter:Transaction(borsh)",
  "aggregation_strategy": "batch",
  "aggregation_proof_type": "groth16",
  "selector": "0x2f34b762",
  "tx_b64": "<base64 of the Borsh-encoded adapter Transaction>",
  "tx_tampered_b64": "<base64 of a tampered clone's encoding>",
  "consumed_nullifiers_b64": ["<base64>", ...],
  "created_commitments_b64": ["<base64>", ...],
  "historical_roots_b64": ["<base64>", ...]
}
```

The resource nonces of the fixture derive from `name`. The value of `name` is the file stem, followed by `/<salt>` when you generate with `--salt`. Only fixtures that use a historical root have `historical_roots_b64`.

### Generating Fixtures

To regenerate the whole set, run `./scripts/dev.sh regen-fixtures <real|mock> [--out DIR] [--salt SALT] [--kind-tree PATH]`. A salt makes every nonce different from the nonces of earlier runs. Thus the set can settle on a deployment that already holds the set of another run.

To generate one fixture, run `./scripts/dev.sh gen-fixtures <shape> [options] OUT`. `gen-fixtures --help` lists the shapes.

By default, proving runs on this machine. Its Groth16 step needs a container runtime. The Nix shell gives podman behind a `docker` wrapper. To send the proving jobs to the AnomaPay workers queue, set `QUEUE_BASE_URL` and `QUEUE_AUTH_TOKEN`, or pass `--prover queue`.

The external calls of the fixtures use the pass-through logic of pa-testkit (`anoma_pa_testkit::fixtures::passthrough`). pa-testkit ships the guest of this logic prebuilt.

### Fixture Staleness

Fixtures contain program IDs (of the block-time forwarder and the test forwarder) and depend on the guest image IDs. If either changes, regenerate the fixtures. `anchor-test` checks that the primary fixture names the current block-time forwarder and carries the selector of its mode.

---

## Deployment

### Devnet Program Copies for Local Tests

The local validator and the tests never use the network. `devnet-programs/` holds a committed copy of these devnet accounts: the RISC0 verifier router, the Groth16 verifier of this build and the one of the previous build, their state accounts and the Program Metadata program. `DEVNET_CLONE_PROGRAMS` and `DEVNET_CLONE_ACCOUNTS` in `scripts/validator-deploy.sh` list them, and `start_validator` loads them at genesis. To replace the copy with the current state of devnet, run `./scripts/dev.sh refresh-devnet-programs --url <devnet rpc>`.

| Address | Account |
|---|---|
| `BetEAE4npinksQBxvqUN1KkCVjYFJywWao45MSWtp5yg` | Verifier router program |
| `GeVZgoBa62rQrSoXpG3WjM66xMLPt93ZsYvDtVdK3Zvr` | Groth16 verifier program (risc0 3.2.0) |
| `5RrWAZFxm9biQ1PxD6azhevG2popHEC3gDJnZ4YoK1Ba` | Groth16 verifier program of the previous build (risc0 3.1.0) |
| `9ZJmYSYaYq38GfwQMsEw5gkzfr94Vbzw6Nv53yQuCv2S` | Router PDA (initialized state) |
| `7EN7r4pPV9FnCtmur2pT9DUGdLUiaHgCEz9ZMG9VbEc7` | Verifier entry PDA (selector `0x2f34b762` registered) |
| `EJEySCEHPgGS1AEz54e2b3SqSzcDJtMuZAbvnSiPJRoS` | Verifier entry PDA of the previous build (selector `0xe71e6620` registered) |

### A Local Validator With the Programs

```bash
cd solana-pa-prototype
./scripts/dev.sh validator-deploy                       # every program loaded at genesis, kept running
# or, on a running local validator:
./scripts/dev.sh deploy all --cluster localnet           # deploys and initializes (see OPERATIONS.md for the PA_* variables)
```

### Deploy to a Real Cluster

[`solana-pa-prototype/docs/OPERATIONS.md`](solana-pa-prototype/docs/OPERATIONS.md) gives the procedures for devnet and mainnet: deployment, initialization, upgrades, pausing and retirement.

---

## Troubleshooting

### `nix develop` Fails

Make sure that flakes are enabled:
```bash
nix --extra-experimental-features 'nix-command flakes' develop
```

### Unsupported Host: `aarch64-linux`

The pinned Agave `v4.3.0` release does not publish `aarch64-unknown-linux-gnu` binaries. Use an `x86_64-linux` host or macOS for the pinned Nix workflow of this repository.

### Validator Does Not Start or Connection Is Refused

The validator possibly crashed, or another process uses port 8899:
```bash
# Check if port is in use
lsof -i :8899

# Clean up and retry
./scripts/dev.sh clean
./scripts/dev.sh anchor-test
```

### DeclaredProgramIdMismatch (Error 4100)

A program runs at an address that is different from the address compiled into it. There are two possible causes:

- Its binary in `target/deploy/` was built from the `env/<cluster>.env` of a different cluster.
- Its binary was built before an address in that file changed.

Rebuild it:
```bash
./scripts/dev.sh anchor-build
```

### Fixture Generation Fails

`fixture-gen` needs a container runtime for local Groth16 proving. Make sure that the runtime is available and that `fixture-gen` builds and starts:
```bash
./scripts/dev.sh run docker --version
./scripts/dev.sh run cargo build --locked --manifest-path tools/fixture-gen/Cargo.toml
./scripts/dev.sh run tools/fixture-gen/target/debug/fixture-gen --help
```

### Slow First Build

The first build downloads and compiles many dependencies. Later builds use the local Nix and cargo caches again, so they are faster.
