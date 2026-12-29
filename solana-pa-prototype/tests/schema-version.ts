/**
 * dev_set_schema_version and the schema-version guard that every
 * instruction that loads pa_state applies, except `upgrade`, which reads only
 * the owner.
 */
import * as anchor from "@anchor-lang/core";
import { AccountMeta, PublicKey, Keypair } from "@solana/web3.js";
import { assert } from "chai";
import { denyLogicRefs, migrateState, setKindTreeRoot, upgradeAdapter } from "../client/instructions";
import {
  localCloseMarkersBatch,
  localRenounceAdapterOwnership,
  localTransferAdapterOwnership,
} from "./utils/localOnly";
import { loadFixture } from "./utils/fixtures";
import { randomRef, assertFails } from "./utils/helpers";
import {
  provider,
  program,
  paState,
  DUMMY_ROOT_MARKER,
  deriveNullifierAccounts,
  buildSettleRemainingAccounts,
  EMPTY_TRANSACTION,
  settleBuilder,
  settleFromTxDataBuilder,
  pauseAsOwner,
  useAdapterSuite,
} from "./utils/adapterSuite";

describe("protocol-adapter (dev_set_schema_version tooling) @localnet", () => {
  const { funder, uploadTxData, keepTxData, closeTxData } = useAdapterSuite();

  const setSchemaVersion = (version: number) =>
    program.methods
      .devSetSchemaVersion(version)
      .accountsPartial({ paState, authority: provider.wallet.publicKey })
      .rpc();

  it("dev_set_schema_version rejects a non-authority signer", async () => {
    const intruder = await funder.fresh(1);
    const before = await program.account.paStateAccount.fetch(paState);
    await assertFails(
      program.methods
        .devSetSchemaVersion(before.schemaVersion + 1)
        .accountsPartial({ paState, authority: intruder.publicKey })
        .signers([intruder])
        .rpc(),
      { program, error: "OwnableUnauthorizedAccount" },
    );
    const after = await program.account.paStateAccount.fetch(paState);
    assert.equal(after.schemaVersion, before.schemaVersion, "a rejected call must not change the version");
  });

  it("dev_set_schema_version writes the byte and is reversible", async () => {
    const before = await program.account.paStateAccount.fetch(paState);
    const foreign = before.schemaVersion + 1;
    await setSchemaVersion(foreign);
    const info = await provider.connection.getAccountInfo(paState);
    assert.ok(info, "PAState account should exist");
    assert.equal(info!.data[8], foreign, "the schema version is byte 8 of the account data");

    // The instruction must accept an account of a foreign version, since that
    // is the state a migration instruction starts from.
    await setSchemaVersion(before.schemaVersion);
    const restored = await program.account.paStateAccount.fetch(paState);
    assert.equal(restored.schemaVersion, before.schemaVersion, "version restored");
  });

  describe("schema version guard", () => {
    let current: number;

    // The upload execute_from_txdata settles from; it stays open across the
    // cases, and after() closes it.
    let settleAuthority: Keypair;
    let settleUploadId: anchor.BN;
    let settleTxData: PublicKey;
    let keptUpload: ReturnType<typeof keepTxData>;
    let settleRemainingAccounts: AccountMeta[];

    before(async () => {
      current = (await program.account.paStateAccount.fetch(paState)).schemaVersion;

      settleAuthority = await funder.fresh(2);
      const settleFixture = await loadFixture("wrong_root.json");
      const settlePayload = Buffer.from(settleFixture.tx_b64, "base64");
      ({ uploadId: settleUploadId, txData: settleTxData } = await uploadTxData(settleAuthority, settlePayload));
      settleRemainingAccounts = buildSettleRemainingAccounts(
        deriveNullifierAccounts(settleFixture.consumed_nullifiers_b64),
      );

      keptUpload = keepTxData(settleTxData);

      await setSchemaVersion(current + 1);
    });

    // txdata_close does not load pa_state, so the upload closes under the
    // foreign version. dev_set_schema_version accepts a foreign version, so
    // the adapter returns to the version it had for every later file.
    after(async () => {
      await closeTxData(keptUpload);
      await setSchemaVersion(current);
    });

    // Each case is an instruction that loads pa_state; with a foreign version
    // byte every one must refuse before doing anything else. pause is
    // last: it would pause the PA for every case after it, and the
    // ownership cases come just before it, since one that went through would
    // take the ownership from every case after it.
    const cases: { name: string; run: () => Promise<unknown> }[] = [
      {
        name: "set_kind_tree_root",
        run: () => setKindTreeRoot(program, provider.wallet.publicKey, randomRef()).rpc(),
      },
      {
        name: "deny_logic_refs",
        run: () => denyLogicRefs(program, provider.wallet.publicKey, [{ logicRef: randomRef(), consumed: true }]).rpc(),
      },
      {
        name: "execute",
        run: async () => {
          // The transaction of nothing on purpose: the guard fires during
          // account validation, before the transaction is processed, and a
          // real fixture exceeds the transaction size limit when passed
          // inline.
          const payer = await funder.fresh(2);
          return settleBuilder(payer.publicKey, EMPTY_TRANSACTION).signers([payer]).rpc();
        },
      },
      {
        name: "execute_from_txdata",
        run: () =>
          settleFromTxDataBuilder(
            settleAuthority.publicKey,
            settleUploadId,
            settleTxData,
            DUMMY_ROOT_MARKER,
            settleRemainingAccounts,
          )
            .signers([settleAuthority])
            .rpc(),
      },
      {
        name: "close_markers_batch",
        run: () => localCloseMarkersBatch(program, provider.wallet.publicKey, []).rpc(),
      },
      {
        name: "transfer_ownership",
        run: () =>
          localTransferAdapterOwnership(program, provider.wallet.publicKey, Keypair.generate().publicKey).rpc(),
      },
      {
        name: "renounce_ownership",
        run: () => localRenounceAdapterOwnership(program, provider.wallet.publicKey).rpc(),
      },
      {
        name: "pause",
        run: pauseAsOwner,
      },
    ];

    for (const c of cases) {
      it(`${c.name} refuses a foreign schema version`, async () => {
        await assertFails(c.run(), { program, error: "UnsupportedStateSchema" });
      });
    }

    // The one owner instruction that reads any version, so that the owner can
    // replace a build that cannot read the state: past the owner check, it
    // refuses only the account given as the buffer, which is none.
    it("upgrade reads a foreign schema version, for the owner alone", async () => {
      const wallet = provider.wallet.publicKey;
      const stranger = await funder.fresh(1);
      await assertFails(upgradeAdapter(program, wallet, paState, wallet).rpc(), {
        program,
        error: "InvalidUpgradeBuffer",
      });
      await assertFails(
        upgradeAdapter(program, stranger.publicKey, paState, stranger.publicKey).signers([stranger]).rpc(),
        { program, error: "OwnableUnauthorizedAccount" },
      );
    });

    // migrate_state reads only the previous schema version's layout.
    it("migrate_state refuses a version other than the previous one", () =>
      assertFails(migrateState(program, provider.wallet.publicKey).rpc(), {
        program,
        error: "UnsupportedStateSchema",
      }));
  });
});
