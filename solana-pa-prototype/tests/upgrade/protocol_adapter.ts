/**
 * The adapter upgraded in place, as pa-evm's UUPS proxy is upgraded to a new
 * implementation: its validator starts on the build deployed on devnet
 * (tests/fixtures/previous/protocol_adapter.so, state schema 5). That build
 * settles, denies logic refs, retunes its expiry bounds and pauses. The owner
 * upgrades it through its own `upgrade` to this build, which reads the same
 * layout: it runs on the state the previous build wrote, settling and
 * denying, and upgrades as before.
 */
import { BN, Idl, Program } from "@anchor-lang/core";
import { SystemProgram } from "@solana/web3.js";
import { assert } from "chai";
import { readFileSync } from "fs";
import { SCHEMA_VERSION } from "../../client/constants";
import {
  denyLogicRefs,
  initializeAdapter,
  pauseAdapter,
  setKindTreeRoot,
  unpauseAdapter,
  upgradeAdapter,
} from "../../client/instructions";
import { VERIFIER_ROUTER_ID, getRouterPda, getVerifierEntryPda } from "../../client/verifier";
import { createdCommitmentsOf, loadPreviousFixture, parseSelectorFromFixture } from "../utils/fixtures";
import { randomRef, sendSettlementV1, uploadTxData } from "../utils/helpers";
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
  let bytesBefore: Buffer;

  it("initializes the previous build", async () => {
    // The IDL derives the verifier entry from the release's selector; the
    // mock suite's previous build compiles in the mock verifier's instead.
    await initializeAdapter(previous as any, wallet, wallet)
      .accountsPartial({ verifierEntry: previousVerifierEntry })
      .rpc();
    const bytes = (await provider.connection.getAccountInfo(paState))!.data;
    assert.equal(bytes[8], SCHEMA_VERSION, "the previous build writes this build's schema version");
  });

  // The previous build settles, denies, retunes and pauses, so the state
  // carries a grown tree, both denylists and non-default bounds across the
  // upgrade. The transaction makes no external call.
  it("builds history through the previous build", async () => {
    const authority = await funder.fresh(2);
    const { uploadId, txData } = await uploadTxData(
      previous as any,
      paState,
      authority,
      Buffer.from(previousFixture.tx_b64, "base64"),
    );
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
      .accountsPartial({ txData, authority: authority.publicKey, refund: authority.publicKey })
      .signers([authority])
      .rpc();
    await denyLogicRefs(previous as any, wallet, [
      { logicRef: deniedConsumed, consumed: true },
      { logicRef: deniedCreated, consumed: false },
    ]).rpc();
    await previous.methods
      .updateExpiryConfig(new BN(150), new BN(200_000))
      .accountsPartial({ paState, authority: wallet })
      .rpc();
    await pauseAdapter(previous as any, wallet).rpc();
    stateBefore = await (previous.account as any).paStateAccount.fetch(paState);
    bytesBefore = (await provider.connection.getAccountInfo(paState))!.data;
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

  it("reads the state the previous build wrote, which the upgrade leaves as it was", async () => {
    const bytes = (await provider.connection.getAccountInfo(paState))!.data;
    assert.isTrue(bytes.equals(bytesBefore), "the upgrade leaves the state account's bytes as they were");
    const state: any = await program.account.paStateAccount.fetch(paState);
    assert.equal(JSON.stringify(state), JSON.stringify(stateBefore), "this build reads every field as written");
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
  });

  it("upgrades through the program from then on", async () => {
    await upgradeThroughProgram(program, ADAPTER_SO, "upgraded", (buffer, spill) =>
      upgradeAdapter(program, wallet, buffer, spill),
    );
    await setKindTreeRoot(program, wallet, Array.from(stateBefore.kindTreeRoot)).rpc();
  });
});
