// RISC0 verifier infrastructure deployed on devnet, copied into each local
// validator's genesis (the committed copy in devnet-programs/, loaded by validator-deploy.sh's start_validator).

import { createHash } from "crypto";
import { AccountInfo, Connection, PublicKey } from "@solana/web3.js";

export const VERIFIER_ROUTER_ID = new PublicKey("BetEAE4npinksQBxvqUN1KkCVjYFJywWao45MSWtp5yg");
/** The risc0 3.1.0 Groth16 verifier the router routes 0xe71e6620 to. */
export const GROTH16_VERIFIER_ID = new PublicKey("5RrWAZFxm9biQ1PxD6azhevG2popHEC3gDJnZ4YoK1Ba");

// Selector the synthetic VerifierEntry registers the mock verifier under
// (risc0 fake-receipt convention; risc0 3.1.0's Groth16 selector is 0xe71e6620).
export const MOCK_SELECTOR = Buffer.from([0xff, 0xff, 0xff, 0xff]);
/** Localnet only: a selector registered to the mock verifier with the router's estop set, a paused verifier. */
export const PAUSED_MOCK_SELECTOR = Buffer.from([0xff, 0xff, 0xff, 0xfe]);

export function getRouterPda(routerProgramId: PublicKey = VERIFIER_ROUTER_ID): [PublicKey, number] {
  return PublicKey.findProgramAddressSync([Buffer.from("router")], routerProgramId);
}

export function getVerifierEntryPda(
  selector: Buffer | Uint8Array,
  routerProgramId: PublicKey = VERIFIER_ROUTER_ID,
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync([Buffer.from("verifier"), selector], routerProgramId);
}

/**
 * The verifier program a router `VerifierEntry` account points at: Anchor
 * discriminator ‖ selector [u8; 4] ‖ verifier Pubkey ‖ estopped bool (the
 * layout `regen-mock-verifier-entry.ts` encodes).
 */
export function verifierOfEntry(data: Buffer): PublicKey {
  return new PublicKey(data.subarray(12, 44));
}

const VERIFIER_ENTRY_DISCRIMINATOR = createHash("sha256").update("account:VerifierEntry").digest().subarray(0, 8);
/** discriminator ‖ selector [u8; 4] ‖ verifier Pubkey ‖ estopped bool. */
const VERIFIER_ENTRY_LEN = 8 + 4 + 32 + 1;

/**
 * Throws unless `entry`, the account at `router`'s verifier entry address for
 * `selector`, routes the selector to a verifier the router has not paused, as
 * pa-evm's `requireActiveRiscZeroVerifier` reverts.
 */
export function requireActiveVerifier(
  router: PublicKey,
  selector: Buffer | Uint8Array,
  entry: AccountInfo<Buffer> | null,
): void {
  const name = `selector 0x${Buffer.from(selector).toString("hex")} of verifier router ${router.toBase58()}`;
  if (!entry) throw new Error(`${name} has no verifier`);
  if (
    !entry.owner.equals(router) ||
    entry.data.length < VERIFIER_ENTRY_LEN ||
    !entry.data.subarray(0, 8).equals(VERIFIER_ENTRY_DISCRIMINATOR) ||
    !entry.data.subarray(8, 12).equals(Buffer.from(selector))
  ) {
    throw new Error(`${name}: the account at its address is not its verifier entry`);
  }
  if (entry.data[44] !== 0) throw new Error(`${name}: the router has paused the verifier`);
}

/** Reads `router`'s entry for `selector` and requires an active verifier behind it. */
export async function checkActiveVerifier(
  connection: Connection,
  router: PublicKey,
  selector: Buffer | Uint8Array,
): Promise<void> {
  const [address] = getVerifierEntryPda(selector, router);
  requireActiveVerifier(router, selector, await connection.getAccountInfo(address, "confirmed"));
}
