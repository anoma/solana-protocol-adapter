/**
 * The adapter upgraded in place, as pa-evm's UUPS proxy is upgraded to a new
 * implementation: its validator starts on the build deployed on devnet
 * (tests/fixtures/previous/protocol_adapter.so, state schema 5). That build
 * settles, denies logic refs and pauses. The owner upgrades it through its own
 * `upgrade` to this build, which upgrades again before the migration. Then
 * `migrate_state` brings the state to schema 6, without the expiry bounds, and
 * this build runs on it, settling and denying.
 */
import { BN, Idl, Program } from "@anchor-lang/core";
import { SystemProgram } from "@solana/web3.js";
import { assert } from "chai";
import { readFileSync } from "fs";
import {
  denyLogicRefs,
  initializeAdapter,
  migrateState,
  pauseAdapter,
  setKindTreeRoot,
  unpauseAdapter,
  upgradeAdapter,
} from "../../client/instructions";
import { PREVIOUS_SCHEMA_VERSION, SCHEMA_VERSION } from "../../client/constants";
import { VERIFIER_ROUTER_ID, getRouterPda, getVerifierEntryPda } from "../../client/verifier";
import { createdCommitmentsOf, loadPreviousFixture, parseSelectorFromFixture } from "../utils/fixtures";
import { assertFails, freshUploadId, randomRef, sendSettlementV1, writeTxData } from "../utils/helpers";
import { predictRootMarkerPda } from "../utils/merkle";
import {
  deriveNullifierAccounts,
  paState,
  program,
  provider,
  upgradeThroughProgram,
  useAdapterSuite,
  verifierForSelector,
} from "../utils/adapterSuite";
import { ADAPTER_SO } from "../utils/constants";

/** The previous build, through the production IDL of the release it is. */
const previous: Program<any> = new Program(
  JSON.parse(readFileSync("tests/fixtures/previous/protocol_adapter.json", "utf8")) as Idl,
  provider,
);

/**
 * The fixture the previous build settles, and the verifier entry of the
 * selector that build compiles in, which the fixture is proven for.
 */
const previousFixture = loadPreviousFixture("batch_groth16_transfer_shape.json");
const previousSelector = parseSelectorFromFixture(previousFixture.selector);
const previousVerifierEntry = getVerifierEntryPda(previousSelector)[0];

describe("protocol-adapter (upgraded in place from the deployed build)", () => {
  const { funder, settleUnsettledFixture } = useAdapterSuite({ initialize: false });
  const wallet = provider.wallet.publicKey;
  const deniedConsumed = randomRef();
  const deniedCreated = randomRef();
  let stateBefore: any;

  it("initializes the previous build", async () => {
    // The IDL derives the verifier entry from the release's selector; the
    // mock suite's previous build compiles in the mock verifier's instead.
    await initializeAdapter(previous as any, wallet, wallet)
      .accountsPartial({ verifierEntry: previousVerifierEntry })
      .rpc();
    const bytes = (await provider.connection.getAccountInfo(paState))!.data;
    assert.equal(bytes[8], PREVIOUS_SCHEMA_VERSION, "the previous build writes the version migrate_state reads");
  });

  // The previous build settles, denies and pauses, so the state carries a
  // grown tree and both denylists across the upgrade. The transaction makes no external call.
  it("builds history through the previous build", async () => {
    const authority = await funder.fresh(2);
    const payload = Buffer.from(previousFixture.tx_b64, "base64");
    const upload = freshUploadId(previous.programId, authority.publicKey);
    const { uploadId, txData } = upload;
    // The previous build's uploads expire, within the bounds its state holds.
    const slot = await provider.connection.getSlot("confirmed");
    await previous.methods
      .txdataInit(uploadId, payload.length, new BN(slot + 10_000))
      .accountsPartial({ paState, txData, authority: authority.publicKey, systemProgram: SystemProgram.programId })
      .signers([authority])
      .rpc();
    await writeTxData(previous as any, authority, upload, payload);
    // The previous build's own settlement instruction; the v1 transaction's
    // header carries the compute budget and heap frame.
    const settle = await previous.methods
      .executeFromTxdata(uploadId)
      .accountsPartial({
        paState,
        txData,
        authority: authority.publicKey,
        systemProgram: SystemProgram.programId,
        newRootMarker: await predictRootMarkerPda(previous as any, paState, createdCommitmentsOf(previousFixture)),
        verifierRouterProgram: VERIFIER_ROUTER_ID,
        router: getRouterPda()[0],
        verifierEntry: previousVerifierEntry,
        verifierProgram: verifierForSelector(previousSelector).program,
      })
      .remainingAccounts(deriveNullifierAccounts(previousFixture.consumed_nullifiers_b64))
      .instruction();
    await sendSettlementV1(provider, [settle], [authority]);
    await previous.methods
      .txdataClose(uploadId)
      .accountsPartial({ txData, authority: authority.publicKey })
      .signers([authority])
      .rpc();
    await denyLogicRefs(previous as any, wallet, [
      { logicRef: deniedConsumed, consumed: true },
      { logicRef: deniedCreated, consumed: false },
    ]).rpc();
    await pauseAdapter(previous as any, wallet).rpc();
    const bytes = (await provider.connection.getAccountInfo(paState))!.data;
    stateBefore = previous.coder.accounts.decode("paStateAccount", bytes);
    assert.equal(
      stateBefore.nextIndex.toNumber(),
      createdCommitmentsOf(previousFixture).length,
      "the settlement appended",
    );
  });

  it("upgrades the program in place to this build through its own upgrade", () =>
    upgradeThroughProgram(previous, ADAPTER_SO, "upgraded", (buffer, spill) =>
      upgradeAdapter(previous as any, wallet, buffer, spill),
    ));

  // The way out of a migration that fails: a corrected build.
  it("upgrades again while the state is still in the previous layout", () =>
    upgradeThroughProgram(program, ADAPTER_SO, "upgraded", (buffer, spill) =>
      upgradeAdapter(program, wallet, buffer, spill),
    ));

  it("only the owner migrates the state", async () => {
    const intruder = await funder.fresh(1);
    await assertFails(migrateState(program, intruder.publicKey).signers([intruder]).rpc(), {
      program,
      error: "OwnableUnauthorizedAccount",
    });
  });

  it("migrates the state, which keeps every field but the expiry bounds", async () => {
    await migrateState(program, wallet).rpc();
    const { data } = (await provider.connection.getAccountInfo(paState))!;
    const state = program.coder.accounts.decode("paStateAccount", data);
    const { minExpirySlots: _min, maxExpirySlots: _max, ...kept } = stateBefore;
    assert.equal(JSON.stringify(state), JSON.stringify({ ...kept, schemaVersion: SCHEMA_VERSION }));
    await assertFails(migrateState(program, wallet).rpc(), { program, error: "UnsupportedStateSchema" });
  });

  it("runs under its owner: unpauses, settles and denies", async () => {
    await unpauseAdapter(program, wallet).rpc();
    await settleUnsettledFixture("batch_groth16_v2.json");
    const deprecated = randomRef();
    await denyLogicRefs(program, wallet, [{ logicRef: deprecated, consumed: false }]).rpc();
    const state = await program.account.paStateAccount.fetch(paState);
    assert.isFalse(state.paused);
    assert.deepEqual(
      state.deniedCreatedLogicRefs.map((r: number[]) => Array.from(r)),
      [deniedCreated, deprecated],
      "the denylist for created resources keeps the previous build's entry",
    );
    await setKindTreeRoot(program, wallet, Array.from(stateBefore.kindTreeRoot)).rpc();
  });
});
