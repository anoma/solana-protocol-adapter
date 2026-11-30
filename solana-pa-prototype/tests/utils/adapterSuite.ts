/**
 * The protocol adapter as the spec files drive it: program handles, the
 * settlement builders, precondition helpers, and
 * `useAdapterSuite`, the hooks a spec file installs inside its own top-level
 * describe. Spec files import this module: it resolves the workspace
 * programs when loaded.
 */
import * as anchor from "@anchor-lang/core";
import { Program } from "@anchor-lang/core";
import {
  AccountMeta,
  ComputeBudgetProgram,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  SYSVAR_CLOCK_PUBKEY,
} from "@solana/web3.js";
import { assert } from "chai";
import { BlockTimeForwarder } from "../../target/types/block_time_forwarder";
import { ProtocolAdapter } from "../../target/types/protocol_adapter";
import { TestForwarder } from "../../target/types/test_forwarder";
import { MockVerifier } from "../../target/types/mock_verifier";
import { MAX_COMPUTE_UNIT_LIMIT, initializeAdapter, pauseAdapter } from "../../client/instructions";
import { parseCpiEvents } from "../../client/events";
import { confirmedProvider } from "../../client/provider";
import { deployedExecutableHash, executableHash, programDataCode } from "../../client/upgrade";
import { readFileSync } from "fs";
import {
  deriveNullifierAccounts as deriveNullifierAccountsFromB64,
  derivePaStatePda,
  deriveRootMarkerPda,
} from "../../client/pda";
import {
  getRouterPda,
  getVerifierEntryPda,
  GROTH16_VERIFIER_ID,
  GROTH16_VERIFIER_V3_0_ID,
  MOCK_SELECTOR,
  VERIFIER_ROUTER_ID,
} from "../../client/verifier";
import { EMPTY_TREE_ROOT_INITIAL } from "./constants";
import { createdCommitmentsOf, type Fixture, loadFixture, parseSelectorFromFixture, requireFixture } from "./fixtures";
import {
  confirmedTransaction,
  ExpectedFailure,
  initTxData as initTxDataOf,
  makeFunder,
  sendSettlementV1,
  SETTLE_HEAP_FRAME_BYTES,
  solanaCli,
  TxDataUpload,
  uploadTxData as uploadTxDataTo,
  waitForSlotPast,
  writeBuffer,
} from "./helpers";
import { predictRootMarkerPda as predictRootMarkerPdaOf } from "./merkle";

export const provider = confirmedProvider();
anchor.setProvider(provider);

export const program = anchor.workspace.ProtocolAdapter as Program<ProtocolAdapter>;
export const [paState] = derivePaStatePda(program.programId);

/**
 * The primary fixture: one ephemeral consumed resource, one created, a
 * block-time-forwarder call. Read when this module loads, for the proof
 * selector below; a cluster run proves it before the first spec file.
 */
export const fixture = requireFixture("batch_groth16.json");

// Verifiers by router selector. Fixtures carry their selector, so tests
// derive the verifier program and its failures from the fixture instead of
// hardcoding one. `rejection` rejects a well-formed proof that does not
// verify; `malformedProof` rejects proof bytes that are not valid curve
// points. Unknown selectors fail loudly rather than silently defaulting to
// some verifier.
type Verifier = { program: PublicKey; rejection: ExpectedFailure; malformedProof: ExpectedFailure };

function verifierOf(program: PublicKey, rejectionCode: number, malformedProofCode: number): Verifier {
  return {
    program,
    rejection: { program, code: rejectionCode },
    malformedProof: { program, code: malformedProofCode },
  };
}

export function verifierForSelector(selector: Buffer): Verifier {
  const hex = selector.toString("hex");
  switch (hex) {
    // groth_16_verifier (risc0 3.1.0): VerificationError, PairingError
    case "e71e6620":
      return verifierOf(GROTH16_VERIFIER_ID, 6000, 6003);
    // groth_16_verifier (risc0 3.0.0), which tests/upgrade/'s previous build
    // is initialized with
    case "73c457ba":
      return verifierOf(GROTH16_VERIFIER_V3_0_ID, 6000, 6003);
    // mock-verifier (programs/mock-verifier, localnet only): ClaimDigestMismatch
    // for both (it checks no curve points; offset 6600 keeps it disjoint)
    case MOCK_SELECTOR.toString("hex"):
      return verifierOf((anchor.workspace.MockVerifier as Program<MockVerifier>).programId, 6600, 6600);
    default:
      throw new Error(`no verifier registered for selector 0x${hex}`);
  }
}

export const PROOF_SELECTOR = parseSelectorFromFixture(fixture.selector);
export const VERIFIER = verifierForSelector(PROOF_SELECTOR);
export const [routerPda] = getRouterPda(VERIFIER_ROUTER_ID);
export const [verifierEntryPda] = getVerifierEntryPda(PROOF_SELECTOR, VERIFIER_ROUTER_ID);

export const blockTimeForwarderProgram = anchor.workspace.BlockTimeForwarder as Program<BlockTimeForwarder>;
export const testForwarderProgram = anchor.workspace.TestForwarder as Program<TestForwarder>;
export const blockTimeForwarderId = blockTimeForwarderProgram.programId;
export const testForwarderId = testForwarderProgram.programId;

export function deriveRootPda(root: Buffer): PublicKey {
  return deriveRootMarkerPda(paState, root, program.programId);
}

// Tests that expect settlement to fail before `newRootMarker` is read still
// pass a marker, as a settlement that creates resources must. `initialize`
// never creates a root marker for the empty-tree root — `is_root_valid`
// accepts it directly, without a marker — so this PDA never exists on-chain. It's used purely as a syntactically
// valid placeholder address; its value is irrelevant for those tests since
// the instruction fails earlier.
export const DUMMY_ROOT_MARKER = deriveRootPda(EMPTY_TREE_ROOT_INITIAL);

export function predictRootMarkerPda(createdCommitments: Buffer[]): Promise<PublicKey | null> {
  return predictRootMarkerPdaOf(program, paState, createdCommitments);
}

export function deriveNullifierAccounts(nullifierB64s: string[]): AccountMeta[] {
  return deriveNullifierAccountsFromB64(nullifierB64s, paState, program.programId);
}

/**
 * `initialize` signed by `payer`, making the provider wallet the owner.
 * Callers add `.signers()` when the payer is not the provider wallet.
 */
export const buildInitialize = (payer: PublicKey) => initializeAdapter(program, payer, provider.wallet.publicKey);

export async function paStateExists(): Promise<boolean> {
  return (await provider.connection.getAccountInfo(paState)) !== null;
}

/**
 * Initialize the adapter unless it already is: the suite's first file
 * initializes it, and every later file, or a cluster run, finds it
 * initialized and uses it as is.
 */
export async function ensureAdapterInitialized(): Promise<void> {
  if (!(await paStateExists())) {
    await buildInitialize(provider.wallet.publicKey).rpc();
  }
}

/** Pause the adapter as its owner, the provider wallet. */
export async function pauseAsOwner(): Promise<void> {
  await pauseAdapter(program, provider.wallet.publicKey).rpc();
}

/**
 * Pause the adapter unless it already is: the files that run last act on a
 * paused adapter, and the first of them pauses it for the rest.
 */
export async function ensurePaused(): Promise<void> {
  if (!(await program.account.paStateAccount.fetch(paState)).paused) await pauseAsOwner();
}

/** Set the TxData expiry bounds as the adapter authority. */
export async function setExpiryBounds(minSlots: number, maxSlots: number): Promise<void> {
  await program.methods
    .updateExpiryConfig(new anchor.BN(minSlots), new anchor.BN(maxSlots))
    .accountsPartial({ paState, authority: provider.wallet.publicKey })
    .rpc();
}

/**
 * Assert that `fixtureName` has not been settled on this deployment.
 *
 * A test that settles a fixture asserts the transition its settlement makes
 * on the state it finds, which needs the fixture's nullifiers unspent. Each
 * fixture is settled by exactly one test, and a cluster run proves a new set
 * under its own salt, so a settled fixture means the fixture set is reused
 * or two tests claim one fixture.
 */
export async function assertFixtureUnsettled(fixtureName: string): Promise<void> {
  assert.isFalse(
    await fixtureSettled(fixtureName),
    `${fixtureName} is already settled on this deployment (its first nullifier marker exists): ` +
      `either another test settles it too, or this fixture set was settled by an earlier run ` +
      `(a cluster run proves a new set under its own salt).`,
  );
}

/** Whether `fixtureName` is settled on this deployment: its first nullifier marker exists. */
export async function fixtureSettled(fixtureName: string): Promise<boolean> {
  const [first] = deriveNullifierAccounts((await loadFixture(fixtureName)).consumed_nullifiers_b64);
  return (await provider.connection.getAccountInfo(first.pubkey)) !== null;
}

/** The fixture's nullifier markers followed by the block-time forwarder's call segment. */
export function buildSettleRemainingAccounts(nullifierAccounts: AccountMeta[]): AccountMeta[] {
  return [
    ...nullifierAccounts,
    { pubkey: blockTimeForwarderId, isWritable: false, isSigner: false },
    { pubkey: SYSVAR_CLOCK_PUBKEY, isWritable: false, isSigner: false },
  ];
}

/** The CPI events `emitter` (by default the adapter) emitted in transaction `sig`, once it is confirmed. */
export async function cpiEventsOf(sig: string, emitter: anchor.Program<any> = program) {
  const tx = await confirmedTransaction(provider.connection, sig);
  return { tx, events: parseCpiEvents(tx, emitter) };
}

/**
 * The least the upgradeable loader extends a ProgramData account by, unless
 * the extension reaches the maximum size ("ExtendProgram requires a minimum
 * of 10240 additional bytes").
 */
const MIN_PROGRAM_DATA_EXTENSION = 10240;

/**
 * UUPS upgradeToAndCall: `upgrade` (the target's own instruction, by its
 * owner) replaces `target`'s code with the build at `so`, written into a
 * buffer by the wallet. A build larger than the ProgramData account first
 * extends it, by the shortfall raised to the loader's minimum, as ops.sh's
 * upgrade does. `event` (ERC1967's Upgraded) names the build by its
 * executable hash, the program runs it, and the loader closes the buffer
 * into `spill`. Returns once the new code runs, from the slot after.
 */
export async function upgradeThroughProgram(
  target: anchor.Program<any>,
  so: string,
  event: string,
  upgrade: (buffer: PublicKey, spill: PublicKey) => { rpc(): Promise<string> },
) {
  const code = readFileSync(so);
  const expected = executableHash(code);
  const shortfall = code.length - (await programDataCode(provider.connection, target.programId)).length;
  if (shortfall > 0) {
    solanaCli(
      provider,
      "program",
      "extend",
      target.programId.toBase58(),
      String(Math.max(shortfall, MIN_PROGRAM_DATA_EXTENSION)),
    );
  }
  const buffer = writeBuffer(provider, so);
  const spill = Keypair.generate().publicKey;
  const bufferRent = (await provider.connection.getAccountInfo(buffer))!.lamports;

  const { tx, events } = await cpiEventsOf(await upgrade(buffer, spill).rpc(), target);
  assert.deepEqual(
    events.map((e) => [e.name, Buffer.from(e.data.implementationHash).toString("hex")]),
    [[event, expected.toString("hex")]],
    "upgrade announces the buffer's executable hash",
  );
  assert.deepEqual(
    await deployedExecutableHash(provider.connection, target.programId),
    expected,
    "the program runs the buffer's code",
  );
  assert.isNull(await provider.connection.getAccountInfo(buffer), "the loader closes the buffer");
  assert.equal(await provider.connection.getBalance(spill), bufferRent, "the buffer's rent goes to spill");
  await waitForSlotPast(provider.connection, tx.slot);
}

/** The full CU budget and, unless `heapFrame` is false, the 256 KiB heap frame settlement needs. */
function settleBudget(heapFrame: boolean) {
  return [
    ComputeBudgetProgram.setComputeUnitLimit({ units: MAX_COMPUTE_UNIT_LIMIT }),
    ...(heapFrame ? [ComputeBudgetProgram.requestHeapFrame({ bytes: SETTLE_HEAP_FRAME_BYTES })] : []),
  ];
}

/** The adapter build a settlement goes through, and the verifier it routes to. */
type SettleTarget = { program: Program<any>; verifierEntry: PublicKey; verifierProgram: PublicKey };

/**
 * `execute_from_txdata` with the full CU budget and, unless `heapFrame` is
 * false, the 256 KiB heap frame settlement needs, through `target`: the
 * suite's build and verifier, unless a test settles through another build.
 */
export function settleFromTxDataBuilder(
  authority: PublicKey,
  uploadId: anchor.BN,
  txData: PublicKey,
  newRootMarker: PublicKey | null,
  remainingAccounts: AccountMeta[],
  heapFrame = true,
  target: SettleTarget = { program, verifierEntry: verifierEntryPda, verifierProgram: VERIFIER.program },
) {
  return target.program.methods
    .executeFromTxdata(uploadId)
    .accountsPartial({
      paState,
      txData,
      authority,
      systemProgram: SystemProgram.programId,
      newRootMarker,
      verifierRouterProgram: VERIFIER_ROUTER_ID,
      router: routerPda,
      verifierEntry: target.verifierEntry,
      verifierProgram: target.verifierProgram,
    })
    .remainingAccounts(remainingAccounts)
    .preInstructions(settleBudget(heapFrame));
}

/**
 * The Borsh encoding of the adapter's `Transaction` of nothing: no actions,
 * empty proofs, the zero kind tree root. The adapter refuses it, after the
 * checks of its accounts and its pause.
 */
export const EMPTY_TRANSACTION: Buffer = program.coder.types.encode("transaction", {
  actions: [],
  deltaProof: Buffer.alloc(0),
  aggregationProof: Buffer.alloc(0),
  kindTreeRoot: Array(32).fill(0),
});

/**
 * `execute` of the inline `payload`, the Borsh encoding of the adapter's
 * `Transaction`, paid by `payer`, with the full CU budget and, unless
 * `heapFrame` is false, the 256 KiB heap frame. Its produced-root marker is
 * the dummy one: every inline settlement the suite sends is one expected to
 * be rejected.
 */
export function settleBuilder(
  payer: PublicKey,
  payload: Buffer,
  remainingAccounts: AccountMeta[] = [],
  heapFrame = true,
) {
  return program.methods
    .execute(program.coder.types.decode("transaction", payload))
    .accountsPartial({
      paState,
      payer,
      systemProgram: SystemProgram.programId,
      newRootMarker: DUMMY_ROOT_MARKER,
      verifierRouterProgram: VERIFIER_ROUTER_ID,
      router: routerPda,
      verifierEntry: verifierEntryPda,
      verifierProgram: VERIFIER.program,
    })
    .remainingAccounts(remainingAccounts)
    .preInstructions(settleBudget(heapFrame));
}

/**
 * Send `execute` whose argument is `payload` as it is, bytes that need not
 * encode a `Transaction`, paid and signed by `payer`, with the full CU budget
 * and the 256 KiB heap frame: what a client that sends malformed calldata
 * sends.
 */
export async function sendRawExecute(
  payer: Keypair,
  payload: Buffer,
  remainingAccounts: AccountMeta[] = [],
): Promise<string> {
  const ix = await settleBuilder(payer.publicKey, EMPTY_TRANSACTION, remainingAccounts).instruction();
  ix.data = Buffer.concat([ix.data.subarray(0, 8), payload]);
  return provider.sendAndConfirm(new anchor.web3.Transaction().add(...settleBudget(true), ix), [payer]);
}

type TxDataEntry = { uploadId: anchor.BN; txData: PublicKey; authority: Keypair };

/**
 * Install the adapter suite's hooks in the calling describe block and return
 * the file's handles. Call it once, first thing inside a spec file's
 * top-level describe. Before the file's tests it initializes the adapter
 * unless `initialize` is false (for a file that needs it uninitialized).
 * After each test it closes the TxData uploads the test opened (recovering
 * their rent) and drains the keypairs it funded back to the provider wallet,
 * so the same SOL circulates across a cluster run.
 */
export function useAdapterSuite(options: { initialize?: boolean } = {}) {
  const funder = makeFunder(provider);
  // TxData accounts this file's tests opened, closed after each test.
  const openTxData: TxDataEntry[] = [];
  let suiteStartBalance = 0;
  let testStartBalance = 0;

  async function uploadTxData(
    authority: Keypair,
    payload: Buffer,
    expiresSlotOverride?: anchor.BN,
  ): Promise<TxDataUpload> {
    const upload = await uploadTxDataTo(program, paState, authority, payload, expiresSlotOverride);
    openTxData.push({ uploadId: upload.uploadId, txData: upload.txData, authority });
    return upload;
  }

  async function initTxData(
    authority: Keypair,
    payloadSize: number,
    expiresSlotOverride?: anchor.BN,
  ): Promise<TxDataUpload> {
    const init = await initTxDataOf(program, paState, authority, payloadSize, expiresSlotOverride);
    openTxData.push({ uploadId: init.uploadId, txData: init.txData, authority });
    return init;
  }

  /**
   * Close `entry`'s TxData, refunding its authority. A successful settlement
   * or the test itself may already have closed it; that is checked, not
   * assumed, and any other failure to close fails the test.
   */
  async function closeTxData(entry: TxDataEntry): Promise<void> {
    if (!(await provider.connection.getAccountInfo(entry.txData))) return;
    await program.methods
      .txdataClose(entry.uploadId)
      .accountsPartial({
        txData: entry.txData,
        authority: entry.authority.publicKey,
        refund: entry.authority.publicKey,
      })
      .signers([entry.authority])
      .rpc();
  }

  /** Stop closing `txData` after each test: the caller keeps it open across tests and closes it itself. */
  function keepTxData(txData: PublicKey): TxDataEntry {
    const i = openTxData.findIndex((e) => e.txData.equals(txData));
    assert.notEqual(i, -1, `TxData ${txData.toBase58()} was not opened through this suite`);
    return openTxData.splice(i, 1)[0];
  }

  /**
   * Upload `payload` under `authority` and settle it from the upload in one
   * v1 transaction, the shape a submitter sends a settlement too large for
   * one transaction in. The produced-root marker is `newRootMarker`, or
   * predicted from `createdCommitments`.
   */
  async function uploadAndSettle(
    authority: Keypair,
    payload: Buffer,
    remainingAccounts: AccountMeta[],
    options?: { newRootMarker?: PublicKey | null; createdCommitments?: Buffer[] },
  ): Promise<string> {
    const { uploadId, txData } = await uploadTxData(authority, payload);
    // A settlement expected to succeed must predict its produced-root marker
    // from the transaction's created commitments; one expected to fail passes
    // an explicit (dummy) marker instead.
    let newRootMarker = options?.newRootMarker;
    if (newRootMarker === undefined) {
      assert.ok(
        options?.createdCommitments,
        "settlement without an explicit newRootMarker needs createdCommitments to predict it",
      );
      newRootMarker = await predictRootMarkerPda(options.createdCommitments);
    }
    // The v1 transaction's header carries the compute budget and heap frame
    // the builder's pre-instructions would.
    const settle = await settleFromTxDataBuilder(
      authority.publicKey,
      uploadId,
      txData,
      newRootMarker,
      remainingAccounts,
    ).instruction();
    return sendSettlementV1(provider, [settle], [authority]);
  }

  async function settleFixtureViaTxData(
    payload: Buffer,
    remainingAccounts: AccountMeta[],
    options?: { newRootMarker?: PublicKey | null; createdCommitments?: Buffer[] },
  ): Promise<string> {
    return uploadAndSettle(await funder.fresh(2), payload, remainingAccounts, options);
  }

  /**
   * Settle the fixture `fixtureName`, whose one external call is the
   * block-time forwarder's, asserting first that it is unsettled. Returns the
   * settlement's signature.
   */
  async function settleUnsettledFixture(fixtureName: string): Promise<string> {
    await assertFixtureUnsettled(fixtureName);
    const f = await loadFixture(fixtureName);
    return settleFixtureViaTxData(
      Buffer.from(f.tx_b64, "base64"),
      buildSettleRemainingAccounts(deriveNullifierAccounts(f.consumed_nullifiers_b64)),
      { createdCommitments: createdCommitmentsOf(f) },
    );
  }

  /**
   * Settle the fixture `fixtureName` unless it is already settled, for a
   * test that needs it settled and asserts nothing about its settlement:
   * other tests on the deployment may have settled it already.
   */
  async function settleFixture(fixtureName: string): Promise<void> {
    if (!(await fixtureSettled(fixtureName))) await settleUnsettledFixture(fixtureName);
  }

  before(async () => {
    suiteStartBalance = await provider.connection.getBalance(provider.wallet.publicKey);
    console.log(`  [sol] suite start: wallet ${(suiteStartBalance / LAMPORTS_PER_SOL).toFixed(4)} SOL`);
  });

  if (options.initialize !== false) before(ensureAdapterInitialized);

  beforeEach(async () => {
    testStartBalance = await provider.connection.getBalance(provider.wallet.publicKey);
  });

  afterEach(async () => {
    for (const entry of openTxData.splice(0)) {
      await closeTxData(entry);
    }
    const { recovered, drained } = await funder.drainAll();

    const balance = await provider.connection.getBalance(provider.wallet.publicKey);
    console.log(
      `    [sol] spent ${((testStartBalance - balance) / LAMPORTS_PER_SOL).toFixed(4)}, ` +
        `recovered ${(recovered / LAMPORTS_PER_SOL).toFixed(4)} ` +
        `(${drained} keypairs), ` +
        `wallet ${(balance / LAMPORTS_PER_SOL).toFixed(4)} SOL`,
    );
  });

  // End-of-file audit: exact breakdown of where SOL went.
  after(async () => {
    const suiteEndBalance = await provider.connection.getBalance(provider.wallet.publicKey);
    const totalSpent = suiteStartBalance - suiteEndBalance;

    // The adapter owns PAState, 0-byte nullifier and root markers, and
    // TxData uploads (every other account with data).
    const allAccounts = await provider.connection.getProgramAccounts(program.programId);
    let paStateRent = 0;
    let markerCount = 0;
    let markerRent = 0;
    let txdataCount = 0;
    let txdataRent = 0;
    for (const { pubkey, account } of allAccounts) {
      if (pubkey.equals(paState)) {
        paStateRent += account.lamports;
      } else if (account.data.length === 0) {
        markerCount++;
        markerRent += account.lamports;
      } else {
        txdataCount++;
        txdataRent += account.lamports;
      }
    }
    const accountRent = paStateRent + markerRent + txdataRent;
    const txFees = totalSpent - accountRent;
    const sol = (lamports: number) => (lamports / LAMPORTS_PER_SOL).toFixed(6);
    const markerLamports = markerCount > 0 ? allAccounts.find((a) => a.account.data.length === 0)!.account.lamports : 0;

    console.log(`\n  [sol] ═══ Suite SOL Audit ═══`);
    console.log(`  [sol]   start balance:     ${sol(suiteStartBalance)} SOL`);
    console.log(`  [sol]   end balance:       ${sol(suiteEndBalance)} SOL`);
    console.log(`  [sol]   total spent:       ${sol(totalSpent)} SOL`);
    console.log(`  [sol]   breakdown:`);
    console.log(`  [sol]     PAState rent:    ${sol(paStateRent)} SOL`);
    console.log(
      `  [sol]     marker rent:     ${sol(markerRent)} SOL (${markerCount} nullifier/root markers × ${markerLamports} lamports each)`,
    );
    console.log(`  [sol]     unclosed TxData: ${sol(txdataRent)} SOL (${txdataCount} accounts)`);
    console.log(`  [sol]     tx fees + dust:  ${sol(txFees)} SOL`);
  });

  return {
    funder,
    uploadTxData,
    initTxData,
    closeTxData,
    keepTxData,
    uploadAndSettle,
    settleFixtureViaTxData,
    settleUnsettledFixture,
    settleFixture,
  };
}
