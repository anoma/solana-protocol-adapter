/**
 * Settlement on an initialized adapter: the primary fixture's settlement,
 * the re-initialization guard, and the rejections that fire before any
 * nullifier is consumed.
 */
import { AccountMeta, PublicKey, Keypair, SYSVAR_CLOCK_PUBKEY } from "@solana/web3.js";
import { assert } from "chai";
import { SCHEMA_VERSION } from "../client/constants";
import { type Fixture, loadFixture, createdCommitmentsOf as commitmentsOf, tamperedTxOf } from "./utils/fixtures";
import { assertFails } from "./utils/helpers";
import { predictRootAfterAppend } from "./utils/merkle";
import {
  provider,
  program,
  paState,
  fixture,
  VERIFIER,
  blockTimeForwarderId,
  DUMMY_ROOT_MARKER,
  deriveNullifierAccounts,
  buildInitialize,
  assertFixtureUnsettled,
  buildSettleRemainingAccounts,
  EMPTY_TRANSACTION,
  settleBuilder,
  settleFromTxDataBuilder,
  useAdapterSuite,
} from "./utils/adapterSuite";

describe("settlement", () => {
  const { funder, uploadTxData, uploadAndSettle, settleFixtureViaTxData } = useAdapterSuite();

  describe("protocol-adapter (Groth16 batch aggregation E2E)", () => {
    const tx = Buffer.from(fixture.tx_b64, "base64");

    const remainingAccounts = deriveNullifierAccounts(fixture.consumed_nullifiers_b64);
    const nullifierPdas = remainingAccounts.map((a) => a.pubkey);

    // The rejections below fail at proof verification, which runs after the
    // nullifiers are recorded (as in pa-evm), so they need an unspent
    // nullifier: they use a fixture no test settles, and its error variants.
    let rejected: Fixture;
    let rejectedNullifierAccounts: AccountMeta[];
    before(async () => {
      rejected = await loadFixture("batch_groth16_rejected.json");
      rejectedNullifierAccounts = deriveNullifierAccounts(rejected.consumed_nullifiers_b64);
    });

    async function settleViaTxData(
      payload: Buffer,
      options?: {
        nullifierAccounts?: AccountMeta[];
        newRootMarker?: PublicKey;
        createdCommitments?: Buffer[];
      },
    ) {
      return uploadAndSettle(
        await funder.fresh(2),
        payload,
        buildSettleRemainingAccounts(options?.nullifierAccounts ?? remainingAccounts),
        options,
      );
    }

    it("holds a variable-depth tree whose frontier matches its depth", async () => {
      const state = await program.account.paStateAccount.fetch(paState);
      assert.equal(state.schemaVersion, SCHEMA_VERSION, "the adapter carries SCHEMA_VERSION");
      // The tree grows a level when a leaf fills it: its depth is the bit
      // length of its leaf count, 0 for the empty tree.
      assert.equal(
        state.currentDepth,
        state.nextIndex.bitLength(),
        `a tree of ${state.nextIndex} leaves has depth ${state.nextIndex.bitLength()}`,
      );
      assert.equal(state.frontier.length, state.currentDepth, "Frontier length should equal current depth");
    });

    it("account size matches expected size for current depth (no over-allocation)", async () => {
      // The account holds the current frontier and the denylist, and nothing
      // more.
      const state = await program.account.paStateAccount.fetch(paState);
      const accountInfo = await provider.connection.getAccountInfo(paState);

      assert.ok(accountInfo, "PAState account should exist");

      const expectedSize = (await program.coder.accounts.encode("paStateAccount", state)).length;
      assert.equal(
        accountInfo!.data.length,
        expectedSize,
        `Account size (${accountInfo!.data.length}) should match expected size for depth ${state.currentDepth} (${expectedSize})`,
      );
    });

    it("rejects the delta witness in place of the proof (balance conservation bypass attempt)", async () => {
      // The fixture's transaction with its delta proof replaced by the
      // 32-byte delta witness it was signed with (fixture-gen's
      // witness_delta.json error variant): no 65-byte signature, so pa-evm's
      // ECDSA.recover refuses it, ECDSAInvalidSignatureLength, before any
      // curve arithmetic. As in pa-evm, the delta proof is checked after the
      // actions, so the settlement gets the variant's nullifier markers.
      const fx = await loadFixture("witness_delta.json");
      const txWitness = Buffer.from(fx.tx_b64, "base64");

      await assertFails(
        settleViaTxData(txWitness, {
          nullifierAccounts: deriveNullifierAccounts(fx.consumed_nullifiers_b64),
          newRootMarker: DUMMY_ROOT_MARKER,
        }),
        {
          program,
          error: "ECDSAInvalidSignatureLength",
        },
      );
    });

    it("rejects a tampered tx (proof binding)", async () => {
      // The adapter calls the verifier router, which calls the verifier the
      // fixture's selector routes to: that verifier rejects the proof.
      await assertFails(
        settleViaTxData(tamperedTxOf(rejected), {
          nullifierAccounts: rejectedNullifierAccounts,
          newRootMarker: DUMMY_ROOT_MARKER,
        }),
        VERIFIER.rejection,
      );
    });

    it("rejects InvalidProof (garbage aggregation proof bytes)", async () => {
      const fx = await loadFixture("garbage_proof.json");
      await assertFails(
        settleViaTxData(Buffer.from(fx.tx_b64, "base64"), {
          nullifierAccounts: deriveNullifierAccounts(fx.consumed_nullifiers_b64),
          newRootMarker: DUMMY_ROOT_MARKER,
        }),
        { program, error: "InvalidProof" },
      );
    });

    it("rejects RiscZeroVerifierSelectorMismatch (a seal under another selector)", async () => {
      const fx = await loadFixture("wrong_selector.json");
      await assertFails(
        settleViaTxData(Buffer.from(fx.tx_b64, "base64"), {
          nullifierAccounts: deriveNullifierAccounts(fx.consumed_nullifiers_b64),
          newRootMarker: DUMMY_ROOT_MARKER,
        }),
        { program, error: "RiscZeroVerifierSelectorMismatch" },
      );
    });

    it("accepts a valid Groth16 batch aggregation tx and creates root marker", async () => {
      // Guardrail: fixture should actually include a block-time-forwarder external call.
      // If not present, this test can pass without exercising the external call path.
      assert.ok(
        tx.includes(Buffer.from(blockTimeForwarderId.toBytes())),
        "fixture tx must include block-time-forwarder program id bytes (external_payload injected)",
      );

      await assertFixtureUnsettled("batch_groth16.json");

      const nextIndexBefore = (await program.account.paStateAccount.fetch(paState)).nextIndex.toNumber();
      const expectedRoot = await predictRootAfterAppend(program, paState, commitmentsOf(fixture));

      await settleViaTxData(tx, { createdCommitments: commitmentsOf(fixture) });

      // Verify nullifier PDAs exist
      for (const pda of nullifierPdas) {
        const info = await provider.connection.getAccountInfo(pda);
        assert.ok(info, "nullifier marker PDA should exist");
        assert.ok(info!.owner.equals(program.programId), "nullifier marker PDA should be owned by PA program");
      }

      const stateAfter = await program.account.paStateAccount.fetch(paState);
      assert.equal(stateAfter.nextIndex.toNumber(), nextIndexBefore + 1, "one leaf appended");
      assert.deepEqual(
        Buffer.from(stateAfter.root as number[]),
        expectedRoot,
        "the root is the tree it found with the fixture's commitment appended",
      );
    });

    it("reverts on unexpected forwarder call output (ForwarderCallOutputMismatch)", async () => {
      // This test uses a fixture where:
      // - timestamp = -1 (past time, forwarder will return RESULT_LT = 0x00)
      // - expected_output = 0x02 (RESULT_GT - intentionally WRONG)
      // The PA should revert with ForwarderCallOutputMismatch when actual != expected.
      const mismatchFixture = await loadFixture("batch_groth16_mismatch.json");
      const mismatchTx = Buffer.from(mismatchFixture.tx_b64, "base64");

      const mismatchNullifierAccounts = deriveNullifierAccounts(mismatchFixture.consumed_nullifiers_b64);

      await assertFails(
        settleViaTxData(mismatchTx, {
          nullifierAccounts: mismatchNullifierAccounts,
          newRootMarker: DUMMY_ROOT_MARKER,
        }),
        { program, error: "ForwarderCallOutputMismatch" },
      );
    });
  });

  describe("protocol-adapter (Re-initialization guard)", () => {
    it("rejects re-initialization of PAState", async () => {
      // The suite initialized PAState before the file's tests. A second
      // initialize fails as OpenZeppelin's `initializer` refuses one on
      // pa-evm, whoever signs it.
      await assertFails(buildInitialize(provider.wallet.publicKey).rpc(), {
        program,
        error: "InvalidInitialization",
        account: "pa_state",
      });
    });
  });

  describe("protocol-adapter (Settle error paths)", () => {
    it("rejects wrong verifier_router_program address", async () => {
      const payer = await funder.fresh(2);

      const fakeRouter = Keypair.generate().publicKey;

      await assertFails(
        settleBuilder(payer.publicKey, EMPTY_TRANSACTION, [], false)
          .accountsPartial({ verifierRouterProgram: fakeRouter })
          .signers([payer])
          .rpc(),
        { program, error: "InvalidVerifierRouter" },
      );
    });

    it("rejects insufficient remaining_accounts for nullifiers", async () => {
      // Upload the fixture but pass zero nullifier accounts.
      // The program expects 1 nullifier PDA in remaining_accounts.
      const authority = await funder.fresh(2);

      const mismatchFixture = await loadFixture("batch_groth16_mismatch.json");
      const mismatchTx = Buffer.from(mismatchFixture.tx_b64, "base64");

      const { uploadId, txData } = await uploadTxData(authority, mismatchTx);

      // Pass no remaining accounts at all: the fixture's one nullifier has no
      // marker slot.
      const allRemainingAccounts: AccountMeta[] = [];

      await assertFails(
        settleFromTxDataBuilder(authority.publicKey, uploadId, txData, DUMMY_ROOT_MARKER, allRemainingAccounts)
          .signers([authority])
          .rpc(),
        { program, error: "InvalidTransactionData" },
      );
    });

    it("rejects a forwarder account that is not the program the external call names", async () => {
      // Pass correct nullifier PDAs but replace the forwarder program ID with
      // a random pubkey. The first account of the external call's segment
      // (after the nullifier slots) must be the program the call names, so
      // settlement fails with ForwarderProgramMismatch.
      const authority = await funder.fresh(2);

      const mismatchFixture = await loadFixture("batch_groth16_mismatch.json");
      const mismatchTx = Buffer.from(mismatchFixture.tx_b64, "base64");

      const { uploadId, txData } = await uploadTxData(authority, mismatchTx);

      const nullifierAccounts = deriveNullifierAccounts(mismatchFixture.consumed_nullifiers_b64);

      // Build remaining_accounts manually with a FAKE forwarder instead of
      // the real blockTimeForwarderId
      const fakeForwarder = Keypair.generate().publicKey;
      const remainingAccounts = [
        ...nullifierAccounts,
        { pubkey: fakeForwarder, isWritable: false, isSigner: false },
        { pubkey: SYSVAR_CLOCK_PUBKEY, isWritable: false, isSigner: false },
      ];

      await assertFails(
        settleFromTxDataBuilder(authority.publicKey, uploadId, txData, DUMMY_ROOT_MARKER, remainingAccounts)
          .signers([authority])
          .rpc(),
        { program, error: "ForwarderProgramMismatch" },
      );
    });
  });

  describe("protocol-adapter (Settlement error paths — fixture variants)", () => {
    async function expectSettleError(fixtureName: string, expectedError: string) {
      const fx = await loadFixture(fixtureName);
      const payload = Buffer.from(fx.tx_b64, "base64");
      const nullifierAccounts = deriveNullifierAccounts(fx.consumed_nullifiers_b64);
      const remainingAccounts = buildSettleRemainingAccounts(nullifierAccounts);

      await assertFails(settleFixtureViaTxData(payload, remainingAccounts, { newRootMarker: DUMMY_ROOT_MARKER }), {
        program,
        error: expectedError,
      });
    }

    it("rejects NonExistingRoot (wrong commitment tree root)", async () => {
      await expectSettleError("wrong_root.json", "NonExistingRoot");
    });

    it("rejects RiscZeroProofTooShort (an aggregation proof shorter than a selector)", async () => {
      await expectSettleError("short_proof.json", "RiscZeroProofTooShort");
    });
  });
});
