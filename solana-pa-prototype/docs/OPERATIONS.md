# Operating a Protocol Adapter Deployment

**The owner can upgrade the adapter, so the chain does not enforce a permanent pause. Only the custody of the ownership makes a pause permanent.** This document gives the operator's procedures for a Protocol Adapter (PA) deployment. They deploy and initialize it, upgrade it, run it, pause it, and retire it permanently. The last step of Sunsetting renounces the ownership, and this makes a pause permanent.

pa-evm V2 has the same model. It is a UUPS proxy that its owner upgrades in place (`upgradeToAndCall`), pauses (`pause()`) and unpauses (`unpause()`). The Solana adapter has the same owner-only instructions `upgrade`, `pause` and `unpause`.

## Commands and clusters

Run the commands through `./scripts/dev.sh` from `solana-pa-prototype/`. The script enters the Nix shell automatically. Cluster operations take `--cluster <localnet|devnet|mainnet>`. `scripts/ops.sh` lists all flags.

Operations on devnet and mainnet use the operator's RPC provider. Pass `--url <rpc>`, or set `DEVNET_RPC_URL` or `MAINNET_RPC_URL`. There is no default public endpoint. Run the commands shown as `solana`, `npx` or `solana-verify` directly.

## Cluster test runs

`dev.sh anchor-test --cluster <devnet|mainnet>` runs the tests of the local suite against the live deployment. The tests start from the history that the deployment holds. The run includes every spec file outside `tests/fresh/` and `tests/terminal/`. It excludes the tests tagged `@localnet`. Those tests need the owner, change a deployment setting, or call a program that is deployed only on a local validator.

The run first proves its own fixture set for the deployment:

- It proves under a salt that no earlier run used.
- It proves against the kind tree whose root the deployment stores. Set `PA_KIND_TREE` to the JSON file of that tree, in the format that fixture-gen reads.
- It proves locally, unless `QUEUE_BASE_URL` is set. Then it sends the proving jobs to the workers queue.

Use a separate funded test wallet (`--wallet`). The wallet must own nothing under test. The run refuses a wallet that holds an owner's role:

- the adapter's stored owner;
- the upgrade authority of a program, while that authority is not the program's own PDA.

## The owner

The adapter has one owner, as pa-evm's adapter has (OpenZeppelin's OwnableUpgradeable). `initialize` sets the owner, and the state account stores it (`PAStateAccount.owner`). The owner signs every owner-only instruction: `upgrade`, `pause`, `unpause`, `set_kind_tree_root`, `deny_logic_refs`, `transfer_ownership` and `renounce_ownership`. Any other signer gets `OwnableUnauthorizedAccount`.

`initialize` moves the program's upgrade authority from the deployer to the program's own PDA (seed `upgrade_authority`). After that, the loader accepts an upgrade only through the program's `upgrade` instruction, signed by the owner. A UUPS implementation also authorizes its own upgrades. `initialize` announces the owner with `OwnershipTransferred` from the zero key, as OpenZeppelin's Ownable does.

`transfer_ownership(new_owner)` moves the ownership immediately. It refuses the zero key with `OwnableInvalidOwner`. `renounce_ownership` gives up the ownership permanently: the owner becomes the zero key, and no owner-only instruction can run again, `upgrade` included. Both instructions emit `OwnershipTransferred`.

The owner makes these two calls by hand. No repository command or script changes an authority or closes protocol accounts on a live cluster. The only code in the repository that builds those instructions (`tests/utils/localOnly.ts`) refuses every endpoint except a local validator. The owner builds and signs the instruction from the IDL.

The owner can replace the program binary, so the owner can deploy code that reverses a stop. A stop is only as permanent as the custody of the ownership. The deployment record of each cluster gives its current key custody (`docs/DEVNET_DEPLOYMENT.md` for devnet). Update the record after every operation.

## Deploy and initialize

Prepare these items before you deploy:

1. A funded wallet for the target cluster. The usage of `scripts/ops.sh` gives the default wallet of each cluster and the `--wallet` flag. Before it builds, `deploy` compares the balance with a fixed estimate. Each program has an estimate, based on the rent for its binary. If the balance is too low, `deploy` stops and shows the amount that it needs.
2. The owner, exported as `PA_OWNER` (`export PA_OWNER=<the owner's pubkey>`). `initialize` makes this key the owner. There is no safe default.
3. The RISC Zero verifier router, and the selector of the verifier whose proofs the adapter accepts. Set them as `RISC_ZERO_VERIFIER_ROUTER` and `RISC_ZERO_VERIFIER_SELECTOR` in `env/<cluster>.env`. The build compiles both values in, as pa-evm's implementation takes them at construction. So an upgrade to a build with another selector moves the deployment to that verifier. The router must route the selector to a verifier that the router has not paused. Otherwise, `initialize` refuses it.
4. The address of each program in `env/<cluster>.env`. If a program is not yet deployed to the cluster, also its keypair path. Put it in the uncommitted file `env/<cluster>.keys.env` (`env/README.md`). A deploy refuses a keypair whose address is not the address that `env/<cluster>.env` gives the program. A new address is a new line in `env/<cluster>.env`. Commit it with the deployment record.

Then do the procedure:

```sh
./scripts/dev.sh deploy pa --cluster devnet        # or: deploy all; publishes the IDL, stops before init
# by hand: write the security metadata (below)
./scripts/dev.sh init --cluster devnet             # hands the upgrade authority to the program
./scripts/dev.sh status --cluster devnet           # verify: deployed + PAState initialized
```

On devnet and mainnet, `deploy pa` publishes the IDL and stops before `initialize`. Only the program's upgrade authority can write the program's canonical metadata accounts (Program Metadata program: `idl`, and `security` below). `initialize` gives the upgrade authority to the program. So these accounts keep the data that the deployer writes before `init`.

On localnet, `deploy pa` publishes no IDL and initializes immediately.

### What deploy and upgrade ship

`deploy` and `upgrade` ship the deterministic `solana-verify` build of each target (see Verified builds, below). They make the build immediately before they ship it, at the addresses and build configuration of the cluster (`env/<cluster>.env`). They also check that `close_markers_batch` is not in the production IDL. `close_markers_batch` is a development-only instruction that deletes nullifier markers, that is, the replay protection. They never ship a binary that another build left in `target/deploy`.

`--dev-teardown` selects the development build, which contains `close_markers_batch`. Every cluster except localnet refuses this flag. So a live deployment never has an instruction that deletes the replay protection.

### Publish the IDL

`idl-publish` stores the production IDL of each program on chain, in the program's canonical Program Metadata IDL account. Run `idl-publish pa` or `idl-publish btf`; with no target, it publishes both. Explorers and generic Anchor clients then decode the instructions and events of the deployment without files from another source.

The command does these steps:

1. It rebuilds the production IDL. The build checks that no development-only instruction is in it.
2. It writes the IDL through the `@solana-program/program-metadata` library (`client/programMetadata.ts`).
3. It verifies that the cluster serves exactly the published file.

The signer must be the program's upgrade authority, so the command runs only before `initialize`. `deploy` runs it. If that step fails, run `idl-publish` again.

### Write the security metadata

`docs/program-metadata.json` holds the display metadata of the program: name, icon, description, project links and the security contact. The security contact is `security@anoma.foundation`, the same as the `@custom:security-contact` of the EVM PA. Publish the file to the program-metadata PDA that Solana Explorer reads:

```sh
npx @solana-program/program-metadata@latest write security <PROGRAM_ID> \
  docs/program-metadata.json --rpc <rpc-url> --keypair scripts/devnet-wallet.json
```

The program's upgrade authority signs the write, before `initialize`. The logo URL is the avatar of the public Anoma GitHub organization. Use a URL that is served publicly. This repository is private, so explorers cannot fetch the files in it (`docs/assets/anoma-logo.jpeg`).

After a first deployment, update `docs/DEVNET_DEPLOYMENT.md`, or the equivalent record for the cluster. Record the program IDs, the wallet, the router, the selector and the date.

### Upgrade an existing deployment

To ship new code to an existing deployment, run `./scripts/dev.sh upgrade --cluster <c>` with the owner's wallet. The command does these steps:

1. It checks that the verifier router routes the new build's selector to a verifier, and that the router has not paused this verifier. If not, the command stops before it writes anything. pa-evm's upgrade scripts do the same check with `requireActiveRiscZeroVerifier`.
2. It writes the new binary to a loader buffer that the owner holds.
3. It calls the program's `upgrade` with the buffer. `upgrade` gives the buffer to the program's PDA and upgrades the program through the loader.
4. `upgrade` announces `Upgraded` with the executable hash of the new code. The hash is the sha256 of the code without trailing zero bytes, the value that `solana-verify get-program-hash` reports.
5. The command checks that the program then runs that code.

While the wallet still holds the upgrade authority (before `initialize`), the command upgrades through the loader directly. An upgrade replaces the binary in place. It does not change PAState, the markers or the initialization parameters. The new code runs from the next slot.

### Upgrades that change the state layout

`upgrade` replaces only the code. The state account (`PAStateAccount`, PDA seed `pa_state`) keeps the bytes that it had. A binary whose account layout is different from the deployed layout cannot read it. The adapter makes this failure explicit, so that nothing misreads old bytes:

- Byte 8 of the account data is the **schema version**. It is the first byte after Anchor's discriminator. `initialize` writes it from `SCHEMA_VERSION` (programs/solana-pa-prototype/src/state.rs, exported in the IDL). It is a layout number, and it changes only when the layout changes.
- Every instruction that reads the state account refuses it when byte 8 is not the binary's own version. There are two exceptions. The migration accepts only the previous version, and `upgrade` reads only the owner. The upload instructions (`txdata_init`, `txdata_write` and `txdata_close`) never load `PAStateAccount`. They continue to work against a different version, whatever the migration status. An upgrade to a binary that changes the layout therefore stops the rest of the adapter until the account is migrated.
- The refusal shows one of two errors, which depend on the bytes of the account. If the old account still deserializes under the layout of the new binary, only the version byte is wrong, and the error is `UnsupportedStateSchema`. If it does not deserialize, Anchor's `AccountDidNotDeserialize` comes first, because account deserialization runs before the constraints. For example, a re-serialization shorter than an earlier one leaves stale bytes past its end. A newer layout reads its appended fields from these bytes. In both cases, the instruction is refused before it runs.

A release that changes the layout ships its migration with it. The migration is the counterpart of the call that pa-evm's owner passes to `upgradeToAndCall`. It is an instruction that runs once, directly after the in-place upgrade of the program and before any other instruction. The account that held the ownership in the previous build signs it. The migration does these steps:

1. It declares the state account unchecked, because the typed layout cannot read it.
2. It requires this program as the owner of the account, and the previous version at byte 8.
3. It parses the previous layout. It never reinterprets the bytes, because a shorter re-serialization leaves stale bytes past its end.
4. It reallocates the account. If the account grows, the signer pays the difference in rent.
5. It writes the new layout with the new version.
6. It announces the new schema version with `Initialized`, as OpenZeppelin's `reinitializer(n)` does.

The version (byte 8), the bump (byte 9) and the owner (bytes 10 to 41) have fixed offsets. A new layout can add, remove or reorder the other fields, so the migration must parse the previous layout.

The migration of this build is `migrate_state`, from schema version 5, which stored the bounds of an upload's expiry, to 6, which has none. The owner signs it. The account shrinks by 16 bytes and keeps its rent. Run it directly after the upgrade:

```sh
./scripts/dev.sh upgrade pa --cluster <c>          # owner wallet
./scripts/dev.sh migrate-state --cluster <c>       # owner wallet
```

The layout of the upload accounts (`TxDataAccount`) also changes: the expiry slot is removed. This build cannot read an upload that the previous build created, and its authority could not close it to get the rent back. So make sure that no upload is open before the upgrade:

1. At least a day before the upgrade, lower the longest expiry. New uploads then expire in a few minutes, and a settlement still has enough time. Uploads that are already open keep their expiry, which the previous limit bounds (24 hours by default):

   ```sh
   PA_MAX_UPLOAD_SLOTS=1000 ./scripts/dev.sh close-uploads --cluster <c>   # owner wallet
   ```

2. For the upgrade, pause from a checkout of the release that the deployment runs. A pause does not stop uploads. So lower the limit to 11 slots. After that, almost no new upload can start, and an extension gains almost no time:

   ```sh
   PA_MAX_UPLOAD_SLOTS=11 ./scripts/dev.sh close-uploads --cluster <c>     # owner wallet
   ```

3. The command also closes every expired upload and lists the open ones. The rent goes to the uploader. Repeat it until no upload is open, and then upgrade immediately.

The upgrade first builds the program and writes it to a buffer, so an upload that starts in that time can still stay open. Its uploader then loses only its rent. If you do not upgrade after all, set the limit of the previous build again with `PA_MAX_UPLOAD_SLOTS=216000`. Under a limit of 11 slots, a settlement that needs an upload fails.

Do not skip the migration. If it fails, upgrade to a corrected build. `upgrade` reads only the owner from the state account, in any schema version, so it continues to work when the build cannot read the rest. Do not return to 2.0.0-rc.17 or an earlier build after the migration: the `upgrade` of those builds refuses another schema version, so the adapter could not be upgraded again.

Tests check the upgrade path from the build that was deployed before this build: `tests/upgrade/<program>.ts`. Each test runs on its own validator, which loads the build in `tests/fixtures/previous/` (its `mock/` directory for the mock suite).

If a release must ship together with new builds of the deployment's forwarders, keep settlement paused (`pause`) from the first upgrade to the last. Pause from a checkout of the release that the deployment runs. The scripts of a release that changes the layout read the state account in the layout that its migration writes.

These rules cover only the state account. Two kinds of change make the existing tree and marker addresses invalid:

- a change to the commitment tree itself (hash, arity, leaf encoding);
- a change to the seeds of the marker PDAs. No in-place migration can recover from this. It needs a fresh deployment and a bulk copy of the roots and nullifiers.

The development build's `dev_set_schema_version` instruction exists only to test the refusal. The release build checks that this instruction is absent, together with `close_markers_batch`.

### Verified (reproducible) builds

`deploy` and `upgrade` ship only the deterministic `solana-verify` Docker build of each program. So anyone can check the on-chain bytes against this repository:

```sh
./scripts/dev.sh verify-build --cluster devnet      # build + compare against deployed
./scripts/dev.sh upgrade pa --cluster devnet        # build again + ship that build
```

The deterministic build needs solana-verify 0.5.2 (`cargo install solana-verify --version 0.5.2 --locked`). It uses the pinned image, which `[workspace.metadata.cli]` in `Cargo.toml` selects. Keep the image the same as the one in `flake.nix`. The build targets SBPF v3, the architecture of every build of these programs.

`verify-build` builds only the PA. If the deployed program does not match, it fails with an error. It reads the deployed program at confirmed commitment, so you can run it directly after an upgrade.

CI runs `upgrade-check`. This command uses the harness's deterministic build of the PA, which `harness-programs --check` keeps equal to the source. It initializes that build on a fresh local validator, and upgrades it through its own `upgrade`, as on a live cluster. Then it requires the result to be that build. The upgrade script requires the program to run the code of the buffer after the upgrade. So CI fails if an upgrade ships a binary that is not the deterministic build.

To test the build on a local validator before you ship it, export the `PA_*` initialization variables. Then run these commands:

1. `dev.sh validator`, in the background.
2. `dev.sh deploy --cluster localnet`.
3. `dev.sh anchor-test --cluster localnet`, which runs against the validator that is already running.

The integration-test harness ships the deterministic builds of the four programs that it loads, at the local addresses (`crates/integration-test/programs/`). The programs are the PA, the mock verifier, the test forwarder and the block-time forwarder (`HARNESS_PROGRAMS` in `scripts/ops.sh`). So a repository that pins the harness runs exactly the programs of the tag that it pins. A change to the source of any of these programs changes its build. Write the copies again in the same change with `./scripts/dev.sh harness-programs`. CI's Harness Programs job checks them (`harness-programs --check`).

Then reproduce and check the deployment with this command:

```sh
solana-verify verify-from-repo -u <rpc> --program-id <PROGRAM_ID> \
  https://github.com/anoma/solana-protocol-adapter --mount-path solana-pa-prototype \
  --library-name protocol_adapter --arch v3
```

**Who can run the check depends on the visibility of the repository.** This repository is private. So only people with read access can run the check, because their git credentials let them clone it. The on-chain verification PDA points at a repository that other people cannot fetch.

The "Verified" badge of the explorer has two more requirements. The OtterSec remote API serves only mainnet. Its worker must also be able to clone the repository, so the source must be public, at least at the recorded commit. So a mainnet deployment can get the badge only if the source is open. This is a product decision, not an operational step.

## The logic-ref denylists

The owner adds logic refs to two denylists, as pa-evm's owner does with `denyLogicRefs`. One denylist is for consumed resources, and one is for created resources. From that slot on, a settlement fails with `ResourceWithDeniedLogicRef` if it consumes a resource whose logic ref is on the first list. It also fails if it creates a resource whose logic ref is on the second list.

A logic ref on the created list only is deprecated. Transactions still consume its resources, so their holders can move their value out of it, but no transaction creates new resources with it. Deprecate a logic ref only when no application creates its resources any more. A logic ref on both lists is denied. This stops a compromised resource logic without a stop of the whole adapter.

```sh
PA_DENIED_LOGIC_REFS=<hex, 32 bytes>:created ./scripts/dev.sh deny-logic-refs --cluster <c>                       # deprecate (owner wallet)
PA_DENIED_LOGIC_REFS=<hex, 32 bytes>:consumed,<hex, 32 bytes>:created ./scripts/dev.sh deny-logic-refs --cluster <c>   # deny
```

Each comma-separated entry names a logic ref and its denylist, as pa-evm's `(logicRef, consumed)` pairs do. The instruction rejects the zero ref and a ref that is already on its denylist. In that case, it adds no entry of that call. You cannot remove an entry. Each entry emits `LogicRefDenied`.

The denylists are part of the state account (`denied_consumed_logic_refs`, `denied_created_logic_refs`). The account grows by 32 bytes for each entry, and the owner pays for it.

## The kind tree

The PA stores the Merkle root of a kind tree. It settles a transaction that is proven against that tree or against the empty tree, as pa-evm's `_isKindTreeRootAccepted` does. The empty tree merges no kinds, so a transaction that balances under it balances under any tree. The PA refuses a transaction that is proven against any other tree (`UnacceptedKindTreeRoot`), before it verifies the proofs.

`initialize` installs the root of the empty tree (`cc1d2f83…`, the padding leaf of the tree). fixture-gen's committed `kind_tree.json` is that tree. `initialize` emits `KindTreeRootUpdated` with this root, as pa-evm's initializer does. The owner replaces the root in place, as the EVM adapter's owner does with `setKindTreeRoot`:

```sh
PA_KIND_TREE_ROOT=<hex, 32 bytes> ./scripts/dev.sh set-kind-tree-root --cluster <c>   # owner wallet
```

The instruction rejects a zero root. It emits `KindTreeRootUpdated` with the new value, as pa-evm's `setKindTreeRoot` does. From that slot on, the PA refuses transactions that are proven against the previous tree (`UnacceptedKindTreeRoot`), unless the previous tree is the empty tree. So provers must load the new tree before the owner installs it.

The generated Solana trees and their roots come from anoma/risc0-kind-trees (`crates/kind-trees/data/generated/<environment>/roots.json`, keyed `solana:<genesis hash prefix>`; anoma/dos-pm#61).

## Pausing

A pause stops settlement, as pa-evm's owner does with `pause()`. Pause for a suspected vulnerability, or while you prepare an upgrade that fixes one. `unpause` starts settlement again, as pa-evm's `unpause()` does.

```sh
./scripts/dev.sh pause --cluster devnet     # owner wallet
./scripts/dev.sh unpause --cluster devnet   # owner wallet
```

Both instructions are owner-only. `pause` is refused while the adapter is already paused (`EnforcedPause`). `unpause` is refused while it is not paused (`ExpectedPause`). OpenZeppelin's Pausable refuses them in the same way. Each emits `Paused` or `Unpaused` with the signer, as `Paused(account)` and `Unpaused(account)` do. The commands are idempotent: they do nothing when the adapter is already in the requested state.

A pause stops two instructions: `execute` and `execute_from_txdata` reject every transaction with `EnforcedPause`. They are the only instructions that check the flag, as `execute` is the only `whenNotPaused` function of pa-evm.

Everything else continues to work:

- All accounts (PAState, the commitment tree, the nullifier and root markers) stay on chain and readable.
- The authority of a transaction-data upload account can still close it and get its rent back.
- The kind tree root, the denylist, upgrades and transfers of the ownership continue to work.

The owner can unpause, so a pause is only as permanent as the custody of the ownership. To make it permanent, complete the Sunsetting steps below.

### The verifier router's emergency stop

Settlement also depends on the RISC0 verifier router (the build's `RISC_ZERO_VERIFIER_ROUTER`). The router has its own emergency stop for each verifier. The router checks it inside the verification call. The PA does not check it, and it cannot. A failed cross-program invocation stops the whole transaction, so the PA never gets the error to translate it.

As in pa-evm V2, the adapter reports the two stops separately:

- `PAStateAccount.paused` is the adapter's own pause.
- The `risc_zero_verifier_paused` view reads the router's verifier entry for the deployment's selector. Read it by simulation, as pa-evm's `riscZeroVerifierPaused()`.

`initialize` refuses a verifier that the router has already paused (`RiscZeroVerifierPaused`), as pa-evm's initializer does.

To find which stop failed a transaction, read its logs. A stop in the router shows the router program's own `SelectorDeactivated` error in the logs of the failed transaction. A proof failure shows a different error. Whether people outside this project can activate the router's stop depends on who owns the router deployment. The deployment record of the cluster gives the current owner.

## Recovery

Recover from a pause in place. Fix the code if necessary (`upgrade`, then any migration), then run `unpause`. pa-evm's owner does the same with `upgradeToAndCall` and `unpause()`. The tree, the markers and every resource stay valid.

If you cannot trust the deployment itself any more, recover by migration to a new deployment:

1. Deploy a fresh PA under a new program ID (new keypair).
2. Initialize it.
3. Each application then makes its state again against the empty commitment tree of the new deployment.

The tree, markers and history of the old deployment stay on chain and readable, so the old state stays available as evidence. But resources that are committed to the old tree cannot settle in the new tree. Each application must recover the value of those resources itself. It proves what it owned in the old tree and issues it again in the new tree, under the policy that its owners decide.

The PAState account can never be initialized again. This is intentional. The account address comes from a fixed seed, so a second initialization would make the old nullifier-marker addresses valid again. Then previously spent notes could be spent again.

## Sunsetting

To retire the adapter permanently, as pa-evm's owner retires its adapter, do these steps in order:

1. **Pause settlement.** Run `./scripts/dev.sh pause --cluster <c>`.
2. **Leave the marker rent.** Nullifier and root markers are replay protection. No build deployed to a live cluster has an instruction that deletes them, so their rent stays locked. This is intentional.
3. **Renounce the ownership, by hand** (see The owner). After this, no one can unpause, upgrade or reconfigure the adapter. The paused program stays on chain, and its state stays readable at its original addresses. Its upgrade authority stays the program's PDA, which only `upgrade` could use. So nobody can close the program either.
