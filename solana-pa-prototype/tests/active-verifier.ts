// The check an adapter upgrade makes before it writes the new code
// (client/verifier.ts requireActiveVerifier), on the router entries local
// validators load: devnet's Groth16 one and the mock verifier's two.
import { AccountInfo, PublicKey } from "@solana/web3.js";
import { assert } from "chai";
import { readFileSync } from "fs";
import {
  getVerifierEntryPda,
  MOCK_SELECTOR,
  PAUSED_MOCK_SELECTOR,
  requireActiveVerifier,
  VERIFIER_ROUTER_ID,
} from "../client/verifier";

const GROTH16_SELECTOR = Buffer.from([0xe7, 0x1e, 0x66, 0x20]);

function entryOf(selector: Buffer, dir: string, prefix = ""): AccountInfo<Buffer> {
  const [address] = getVerifierEntryPda(selector);
  const { account } = JSON.parse(readFileSync(`${dir}/${prefix}${address.toBase58()}.json`, "utf8"));
  return { ...account, owner: new PublicKey(account.owner), data: Buffer.from(account.data[0], "base64") };
}
const mockEntryOf = (selector: Buffer) => entryOf(selector, "tests/fixtures/verifier-entries", "verifier-entry-");
const check = (selector: Buffer, entry: AccountInfo<Buffer> | null) => () =>
  requireActiveVerifier(VERIFIER_ROUTER_ID, selector, entry);

describe("the verifier check of an upgrade (client/verifier.ts)", () => {
  it("accepts a verifier the router has not paused", () => {
    assert.doesNotThrow(check(GROTH16_SELECTOR, entryOf(GROTH16_SELECTOR, "devnet-programs")));
    assert.doesNotThrow(check(MOCK_SELECTOR, mockEntryOf(MOCK_SELECTOR)));
  });

  it("refuses a verifier the router has paused", () => {
    assert.throws(check(PAUSED_MOCK_SELECTOR, mockEntryOf(PAUSED_MOCK_SELECTOR)), "the router has paused the verifier");
  });

  it("refuses a selector the router has no verifier for", () => {
    assert.throws(check(MOCK_SELECTOR, null), "has no verifier");
  });

  it("refuses an account that is not the selector's entry of the router", () => {
    const entry = mockEntryOf(MOCK_SELECTOR);
    const notAnEntry = "is not its verifier entry";
    assert.throws(check(PAUSED_MOCK_SELECTOR, entry), notAnEntry);
    assert.throws(check(MOCK_SELECTOR, { ...entry, owner: PublicKey.default }), notAnEntry);
    assert.throws(check(MOCK_SELECTOR, { ...entry, data: entry.data.subarray(0, 44) }), notAnEntry);
    assert.throws(check(MOCK_SELECTOR, { ...entry, data: Buffer.alloc(45) }), notAnEntry);
  });
});
