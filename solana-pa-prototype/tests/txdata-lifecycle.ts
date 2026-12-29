/**
 * TxData uploads: closing, and the authority and bounds constraints.
 */
import { assert } from "chai";
import { deriveTxDataPda } from "../client/pda";
import { assertFails } from "./utils/helpers";
import { provider, program, DUMMY_ROOT_MARKER, settleFromTxDataBuilder, useAdapterSuite } from "./utils/adapterSuite";

describe("TxData lifecycle", () => {
  const { funder, initTxData } = useAdapterSuite();

  describe("protocol-adapter (TxData closing)", () => {
    it("allows authority to close TxData anytime", async () => {
      const authority = await funder.fresh(2);

      const { uploadId, txData } = await initTxData(authority, 100);

      const before = await provider.connection.getAccountInfo(txData);
      assert.ok(before, "TxData should exist before close");

      const balanceBefore = await provider.connection.getBalance(authority.publicKey);

      await program.methods
        .txdataClose(uploadId)
        .accountsPartial({
          txData,
          authority: authority.publicKey,
        })
        .signers([authority])
        .rpc();

      const after = await provider.connection.getAccountInfo(txData);
      assert.ok(!after, "TxData should not exist after close");

      const balanceAfter = await provider.connection.getBalance(authority.publicKey);
      assert.ok(
        balanceAfter > balanceBefore,
        `Authority balance should increase after close (rent refund): ${balanceBefore} -> ${balanceAfter} lamports, TxData rent ${before.lamports}`,
      );
    });

    // Two-layer security model:
    // 1. PDA derivation includes authority's pubkey in seeds — attacker derives different PDA
    // 2. Anchor's seeds constraint verifies PDA matches signer — can't pass someone else's PDA

    it("rejects txdata_close for non-existent account (attacker's PDA doesn't exist)", async () => {
      // SCENARIO: Attacker derives their OWN PDA (using their pubkey in seeds).
      // Since they never created a TxData at that address, it doesn't exist.
      // This tests Anchor's account existence check.
      const [authority, attacker] = await Promise.all([funder.fresh(2), funder.fresh(1)]);

      const { uploadId, uploadIdLe } = await initTxData(authority, 100);

      // Attacker derives THEIR OWN PDA (different address because attacker.pubkey != authority.pubkey)
      const attackerTxData = deriveTxDataPda(program.programId, attacker.publicKey, uploadIdLe);

      // Attacker tries to close their own (non-existent) PDA
      await assertFails(
        program.methods
          .txdataClose(uploadId)
          .accountsPartial({
            txData: attackerTxData,
            authority: attacker.publicKey,
          })
          .signers([attacker])
          .rpc(),
        { program, error: "AccountNotInitialized" },
      );
    });

    it("rejects txdata_close when attacker passes authority's PDA directly (seed constraint)", async () => {
      // SCENARIO: Attacker KNOWS authority's TxData address and passes it directly.
      // But Anchor's seeds constraint computes [TX_DATA_SEED, signer.key(), upload_id].
      // Since signer is attacker, computed PDA != authority's PDA → ConstraintSeeds error.
      // This tests Anchor's PDA seed verification.
      const [authority, attacker] = await Promise.all([funder.fresh(2), funder.fresh(1)]);

      const { uploadId, txData: authorityTxData } = await initTxData(authority, 100);

      // Attacker tries to close AUTHORITY'S TxData by passing the address directly
      // Anchor will compute seeds with attacker.pubkey → different PDA → constraint fails
      await assertFails(
        program.methods
          .txdataClose(uploadId)
          .accountsPartial({
            txData: authorityTxData, // <-- Attacker passes authority's actual TxData
            authority: attacker.publicKey,
          })
          .signers([attacker])
          .rpc(),
        { program, error: "ConstraintSeeds" },
      );
    });
  });

  describe("protocol-adapter (TxData authority and bounds checks)", () => {
    it("rejects txdata_write that exceeds payload capacity", async () => {
      const authority = await funder.fresh(2);

      const { uploadId, txData } = await initTxData(authority, 100);

      await assertFails(
        program.methods
          .txdataWrite(uploadId, 0, Buffer.alloc(200))
          .accountsPartial({
            txData,
            authority: authority.publicKey,
          })
          .signers([authority])
          .rpc(),
        { program, error: "TxDataBoundsExceeded" },
      );
    });

    it("rejects txdata_write from wrong authority", async () => {
      const [authority, wrongAuthority] = await Promise.all([funder.fresh(2), funder.fresh(1)]);

      const { uploadId, txData } = await initTxData(authority, 100);

      // Try to write as wrongAuthority — seed derivation uses signer's key,
      // which produces a different PDA, causing ConstraintSeeds
      await assertFails(
        program.methods
          .txdataWrite(uploadId, 0, Buffer.alloc(10))
          .accountsPartial({
            txData,
            authority: wrongAuthority.publicKey,
          })
          .signers([wrongAuthority])
          .rpc(),
        { program, error: "ConstraintSeeds" },
      );
    });

    it("rejects settle_from_txdata from wrong authority", async () => {
      const [authority, wrongAuthority] = await Promise.all([funder.fresh(2), funder.fresh(2)]);

      const { uploadId, txData } = await initTxData(authority, 100);

      await program.methods
        .txdataWrite(uploadId, 0, Buffer.alloc(50))
        .accountsPartial({
          txData,
          authority: authority.publicKey,
        })
        .signers([authority])
        .rpc();

      await assertFails(
        settleFromTxDataBuilder(wrongAuthority.publicKey, uploadId, txData, DUMMY_ROOT_MARKER, [], false)
          .signers([wrongAuthority])
          .rpc(),
        { program, error: "ConstraintSeeds" },
      );
    });
  });
});
