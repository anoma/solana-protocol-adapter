// RISC0 verifier infrastructure deployed on devnet, copied into each local
// validator's genesis (the committed copy in devnet-programs/, loaded by validator-deploy.sh's start_validator).

import { BorshAccountsCoder, Idl } from "@anchor-lang/core";
import { AccountInfo, PublicKey } from "@solana/web3.js";
import routerIdl from "../idls/verifier_router.json";

export const VERIFIER_ROUTER_ID = new PublicKey("BetEAE4npinksQBxvqUN1KkCVjYFJywWao45MSWtp5yg");
/** risc0 3.2.0's Groth16 selector. */
export const GROTH16_SELECTOR = Buffer.from([0x2f, 0x34, 0xb7, 0x62]);
/** The verifier the router routes GROTH16_SELECTOR to. */
export const GROTH16_VERIFIER_ID = new PublicKey("GeVZgoBa62rQrSoXpG3WjM66xMLPt93ZsYvDtVdK3Zvr");
/** risc0 3.1.0's selector and verifier, which the deployed build that tests/upgrade/ starts from verifies with. */
export const PREVIOUS_GROTH16_SELECTOR = Buffer.from([0xe7, 0x1e, 0x66, 0x20]);
export const PREVIOUS_GROTH16_VERIFIER_ID = new PublicKey("5RrWAZFxm9biQ1PxD6azhevG2popHEC3gDJnZ4YoK1Ba");

// Selector the synthetic VerifierEntry registers the mock verifier under
// (risc0 fake-receipt convention).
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

const routerAccounts = new BorshAccountsCoder(routerIdl as Idl);

/**
 * Throws unless `entry`, the account at `router`'s verifier entry address for
 * `selector`, routes the selector to a verifier the router has not paused.
 */
export function requireActiveVerifier(router: PublicKey, selector: Buffer, entry: AccountInfo<Buffer> | null): void {
  const name = `selector 0x${selector.toString("hex")} of verifier router ${router.toBase58()}`;
  if (!entry) throw new Error(`${name} has no verifier`);
  if (!entry.owner.equals(router)) throw new Error(`${name}: the router does not own the account at its address`);
  if (routerAccounts.decode("VerifierEntry", entry.data).estopped) {
    throw new Error(`${name}: the router has paused the verifier`);
  }
}
