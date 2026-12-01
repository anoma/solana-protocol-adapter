/**
 * `initialize`: only the program's upgrade authority may call it (AUTH-01);
 * it sets the owner and hands the upgrade authority to the program's PDA,
 * and starts every deployment on the empty kind tree, announcing the owner,
 * the kind tree and the initialized version as pa-evm's initializer does. Needs an adapter that was
 * never initialized: it runs first, on the fresh deployment the rest of the
 * suite builds on.
 */
import { PublicKey } from "@solana/web3.js";
import { assert } from "chai";
import { EMPTY_KIND_TREE_ROOT, SCHEMA_VERSION } from "../../client/constants";
import { initializeAdapter } from "../../client/instructions";
import { deriveUpgradeAuthorityPda } from "../../client/pda";
import { upgradeAuthority } from "../../client/upgrade";
import { PAUSED_MOCK_SELECTOR, VERIFIER_ROUTER_ID, getVerifierEntryPda } from "../../client/verifier";
import { EMPTY_TREE_ROOT_INITIAL } from "../utils/constants";
import { assertFails } from "../utils/helpers";
import {
  PROOF_SELECTOR,
  buildInitialize,
  cpiEventsOf,
  paState,
  paStateExists,
  program,
  provider,
  useAdapterSuite,
} from "../utils/adapterSuite";

describe("protocol-adapter (initialize)", () => {
  const { funder } = useAdapterSuite({ initialize: false });
  // `initialize` signed by the wallet, the upgrade authority, with the
  // suite's owner unless a test overrides it.
  const init = (owner = provider.wallet.publicKey) => initializeAdapter(program, provider.wallet.publicKey, owner);

  it("rejects initialization by a non-upgrade-authority signer", async () => {
    // Needs an adapter that was never initialized — otherwise the
    // constraint on `pa_state` would refuse it with InvalidInitialization
    // before the AUTH-01 constraint on `program_data` is ever reached,
    // which would prove nothing about this fix.
    assert.isFalse(
      await paStateExists(),
      "PAState is already initialized; the AUTH-01 rejection test needs a " +
        "validator on which the adapter was never initialized",
    );

    const stranger = await funder.fresh(2);

    // The error must be our Unauthorized code, raised by the adapter for the
    // `program_data` account's upgrade-authority constraint specifically —
    // not by account resolution, not by the `program` constraint, and not by
    // any earlier check. Anchor names the offending account in its log line,
    // which is what distinguishes "rejected for the right reason" from
    // "rejected before the constraint was ever evaluated".
    await assertFails(buildInitialize(stranger.publicKey).signers([stranger]).rpc(), {
      program,
      error: "Unauthorized",
      account: "program_data",
    });

    // The rejected transaction must not have left PAState initialized.
    assert.isFalse(await paStateExists(), "PAState must remain uninitialized after the rejected call");
  });

  // Mirrors OwnableUpgradeable's initializer: OwnableInvalidOwner(address(0)).
  it("rejects a zero owner", () =>
    assertFails(init(PublicKey.default).rpc(), { program, error: "OwnableInvalidOwner" }));

  it("rejects an account other than the router's verifier entry for the build's selector", () =>
    assertFails(
      init()
        .accountsPartial({ verifierEntry: getVerifierEntryPda(PAUSED_MOCK_SELECTOR)[0] })
        .rpc(),
      {
        program,
        error: "ConstraintSeeds",
        account: "verifier_entry",
      },
    ));

  it("stores the owner and the empty kind tree, hands the upgrade authority to the program, and announces the owner, the initial root and the kind tree, as pa-evm's initializer does", async () => {
    assert.isFalse(await paStateExists(), "this test initializes the adapter, so it must start uninitialized");

    const sig = await buildInitialize(provider.wallet.publicKey).rpc();

    const state = await program.account.paStateAccount.fetch(paState);
    assert.equal(state.owner.toBase58(), provider.wallet.publicKey.toBase58(), "the initial owner is stored");
    assert.equal(
      (await upgradeAuthority(provider.connection, program.programId))?.toBase58(),
      deriveUpgradeAuthorityPda(program.programId).toBase58(),
      "the program's upgrade authority is its PDA, so only `upgrade` upgrades it",
    );
    assert.deepEqual(
      Buffer.from(state.kindTreeRoot),
      EMPTY_KIND_TREE_ROOT,
      "initialize must store the empty kind tree's root",
    );
    assert.isFalse(state.paused, "the adapter starts unpaused");
    assert.equal(state.nextIndex.toNumber(), 0, "the tree starts empty");
    assert.equal(state.currentDepth, 0, "the tree starts at depth 0, as pa-evm's");
    assert.deepEqual(state.frontier, [], "the empty tree has no left siblings");
    assert.deepEqual(Buffer.from(state.root as number[]), EMPTY_TREE_ROOT_INITIAL, "the root is the empty tree's");
    // pa-evm's initializer sets the owner (OwnershipTransferred from the zero
    // address), adds the empty tree's root (CommitmentTreeRootAdded) and
    // installs the empty kind tree (KindTreeRootUpdated), in that
    // order; OpenZeppelin's `initializer` then announces the version
    // (Initialized), here the state's schema version.
    const { events } = await cpiEventsOf(sig);
    assert.deepEqual(
      events.map((e) => e.name),
      ["ownershipTransferred", "commitmentTreeRootAdded", "kindTreeRootUpdated", "initialized"],
      "initialize emits pa-evm's initializer events in order",
    );
    assert.equal(events[0].data.previousOwner.toBase58(), PublicKey.default.toBase58(), "from no owner");
    assert.equal(events[0].data.newOwner.toBase58(), provider.wallet.publicKey.toBase58(), "to the initial owner");
    assert.deepEqual(Buffer.from(events[1].data.root), EMPTY_TREE_ROOT_INITIAL, "the empty tree's root");
    assert.deepEqual(Buffer.from(events[2].data.kindTreeRoot), EMPTY_KIND_TREE_ROOT);
    assert.equal(events[3].data.version.toNumber(), SCHEMA_VERSION, "the state's schema version");
  });

  // pa-evm's RISC_ZERO_VERIFIER_ROUTER() and RISC_ZERO_VERIFIER_SELECTOR():
  // the build's, which the suite's fixtures are proven for.
  it("reports the build's verifier router and selector", async () => {
    assert.equal(
      (await program.methods.riscZeroVerifierRouter().view()).toBase58(),
      VERIFIER_ROUTER_ID.toBase58(),
      "the router the local validator loads",
    );
    assert.deepEqual(
      Buffer.from(await program.methods.riscZeroVerifierSelector().view()),
      PROOF_SELECTOR,
      "the selector the fixtures' seals carry",
    );
  });
});
