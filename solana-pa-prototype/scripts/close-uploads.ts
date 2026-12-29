/**
 * Before the upgrade to a build whose upload accounts have another layout:
 * lower the deployed build's longest upload expiry to PA_MAX_UPLOAD_SLOTS,
 * close every expired upload, its rent going to its uploader, and list the
 * uploads still open. Run through ops.sh (`close-uploads`), which sets the
 * cluster and wallet; the wallet must be the adapter's owner.
 *
 * It calls the previous build, whose IDL is tests/fixtures/previous's: this
 * build has no expiry. Run it as often as needed.
 */
import { BN, Idl, Program } from "@anchor-lang/core";
import { PublicKey } from "@solana/web3.js";
import bs58 from "bs58";
import { readFileSync } from "fs";
import { PREVIOUS_SCHEMA_VERSION } from "../client/constants";
import { derivePaStatePda, deriveTxDataPda } from "../client/pda";
import { confirmedProvider } from "../client/provider";
import { isPastSlot, requireEnv, runScript } from "./cli-utils";

/** The previous build's `MIN_ALLOWED_EXPIRY`, the lowest minimum it takes; the maximum must lie above it. */
const MIN_EXPIRY_SLOTS = 10;

function requireMaxSlots(): number {
  const raw = requireEnv("PA_MAX_UPLOAD_SLOTS", "the longest time, in slots, from now on until an upload expires");
  const slots = Number(raw);
  if (!Number.isSafeInteger(slots) || slots <= MIN_EXPIRY_SLOTS) {
    throw new Error(`PA_MAX_UPLOAD_SLOTS must be a whole number above ${MIN_EXPIRY_SLOTS}, got "${raw}"`);
  }
  return slots;
}

const provider = confirmedProvider();
const { connection } = provider;
const program: Program<any> = new Program(
  JSON.parse(readFileSync("tests/fixtures/previous/protocol_adapter.json", "utf8")) as Idl,
  provider,
);

/**
 * The id of `authority`'s upload at `txData`, which the account does not
 * hold: every upload instruction carries it after its discriminator, and only
 * the right one derives the account's address.
 */
async function uploadIdOf(txData: PublicKey, authority: PublicKey): Promise<BN> {
  for (const { signature } of await connection.getSignaturesForAddress(txData)) {
    const tx = await connection.getTransaction(signature, { maxSupportedTransactionVersion: 1 });
    const inner = (tx?.meta?.innerInstructions ?? []).flatMap((group) => group.instructions);
    const data = [
      ...(tx?.transaction.message.compiledInstructions ?? []).map((ix) => Buffer.from(ix.data)),
      ...inner.map((ix) => Buffer.from(bs58.decode(ix.data))),
    ];
    const id = data
      .filter((bytes) => bytes.length >= 16)
      .map((bytes) => bytes.subarray(8, 16))
      .find((idLe) => deriveTxDataPda(program.programId, authority, idLe).equals(txData));
    if (id) return new BN(id, "le");
  }
  throw new Error(`no transaction of upload ${txData.toBase58()} carries its id`);
}

type Upload = { publicKey: PublicKey; account: { authority: PublicKey; expiresSlot: BN } };
const openUploads = (): Promise<Upload[]> => (program.account as any).txDataAccount.all();

async function main() {
  const maxSlots = requireMaxSlots();
  const authority = provider.wallet.publicKey;
  const [paState] = derivePaStatePda(program.programId);
  const info = await connection.getAccountInfo(paState);
  if (info?.data[8] !== PREVIOUS_SCHEMA_VERSION) {
    throw new Error(
      `the adapter's state is in schema version ${info?.data[8]}, not ${PREVIOUS_SCHEMA_VERSION}: only the build ` +
        "before this one has uploads that expire",
    );
  }
  await program.methods
    .updateExpiryConfig(new BN(MIN_EXPIRY_SLOTS), new BN(maxSlots))
    .accountsPartial({ paState, authority })
    .rpc();
  console.log(`✅ Uploads now expire within ${maxSlots} slots`);

  const slot = await connection.getSlot("confirmed");
  for (const { publicKey: txData, account } of await openUploads()) {
    if (!isPastSlot(slot, account.expiresSlot)) continue;
    // One upload that cannot be closed, or that its uploader closed first,
    // does not stop the others; the list below shows what is left.
    try {
      await program.methods
        .txdataCloseExpired(await uploadIdOf(txData, account.authority))
        .accountsPartial({ txData, payer: authority, authority: account.authority })
        .rpc();
      console.log(`✅ Closed ${txData.toBase58()} of ${account.authority.toBase58()}`);
    } catch (e) {
      console.error(`❌ Could not close ${txData.toBase58()}:`, e);
    }
  }

  const left = await openUploads();
  for (const { publicKey, account } of left) {
    console.log(
      `   ${publicKey.toBase58()} of ${account.authority.toBase58()} expires after slot ${account.expiresSlot}`,
    );
  }
  console.log(left.length === 0 ? "✅ No upload is open" : `⏳ ${left.length} uploads are open at slot ${slot}`);
  const expired = left.filter(({ account }) => isPastSlot(slot, account.expiresSlot)).length;
  if (expired > 0) throw new Error(`${expired} expired uploads could not be closed`);
}

runScript("Closing the uploads failed", main);
