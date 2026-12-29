// The operator scripts' argument parsing (scripts/cli-utils.ts): every value
// an operator passes to a governance command reaches the program through
// these, so a value they misread would be sent to a live cluster.
import { spawnSync } from "child_process";
import { BN } from "@anchor-lang/core";
import { Keypair } from "@solana/web3.js";
import { assert } from "chai";
import { isPastSlot, parsePubkey, requireEnv, requireHexBytes, requirePubkey } from "../scripts/cli-utils";

const VAR = "CLI_UTILS_TEST_VALUE";

/** Run `parse` with VAR set to `value` (unset when undefined), restoring the environment after. */
function withEnv<T>(value: string | undefined, parse: () => T): T {
  const previous = process.env[VAR];
  if (value === undefined) delete process.env[VAR];
  else process.env[VAR] = value;
  try {
    return parse();
  } finally {
    if (previous === undefined) delete process.env[VAR];
    else process.env[VAR] = previous;
  }
}

describe("operator script arguments (scripts/cli-utils.ts)", () => {
  it("requireEnv rejects a missing or empty variable, naming it and what it is", () => {
    assert.throws(() => withEnv(undefined, () => requireEnv(VAR, "the thing")), `Missing ${VAR}: the thing`);
    assert.throws(() => withEnv("", () => requireEnv(VAR, "the thing")), `Missing ${VAR}: the thing`);
    assert.equal(
      withEnv("x", () => requireEnv(VAR, "the thing")),
      "x",
    );
  });

  // Above 2^26, bn.js's comparisons with a plain number are wrong; devnet's and mainnet's slots are.
  it("isPastSlot compares slots of a live cluster's size", () => {
    const slot = 538_400_000;
    assert.isTrue(isPastSlot(slot, new BN(slot - 1)), "the slot after");
    assert.isFalse(isPastSlot(slot, new BN(slot)), "the same slot");
    assert.isFalse(isPastSlot(slot, new BN(slot + 1)), "the slot before");
    assert.isTrue(isPastSlot(slot, new BN(1)), "a small slot");
  });

  it("requireHexBytes reads exactly the requested width, with or without 0x", () => {
    const bytes = Array.from({ length: 32 }, (_, i) => i);
    const hex = Buffer.from(bytes).toString("hex");
    assert.deepEqual(
      withEnv(hex, () => requireHexBytes(VAR, 32, "")),
      bytes,
    );
    assert.deepEqual(
      withEnv(`0x${hex.toUpperCase()}`, () => requireHexBytes(VAR, 32, "")),
      bytes,
    );
    assert.deepEqual(
      withEnv("0x73c457ba", () => requireHexBytes(VAR, 4, "")),
      [0x73, 0xc4, 0x57, 0xba],
    );
  });

  it("requireHexBytes rejects the wrong width and non-hex input instead of truncating or padding", () => {
    for (const bad of ["abcd", "00".repeat(31), "00".repeat(33), "0g".repeat(32), `${"00".repeat(31)}0`]) {
      assert.throws(() => withEnv(bad, () => requireHexBytes(VAR, 32, "")), `${VAR} must be 64 hex chars (32 bytes)`);
    }
  });

  it("requirePubkey reads a base58 pubkey and rejects anything else", () => {
    const key = Keypair.generate().publicKey;
    assert.ok(withEnv(key.toBase58(), () => requirePubkey(VAR, "")).equals(key));
    assert.throws(() => withEnv("not-a-key", () => requirePubkey(VAR, "")), `${VAR} is not a valid pubkey`);
  });

  it("parsePubkey reads one argument and names it when it is not a pubkey", () => {
    const key = Keypair.generate().publicKey;
    assert.ok(parsePubkey("ARG", key.toBase58()).equals(key));
    assert.throws(() => parsePubkey("ARG", "not-a-key"), `ARG is not a valid pubkey: "not-a-key"`);
  });
});

describe("operator script exit (scripts/cli-utils.ts runScript)", () => {
  // The child does no I/O, so it ends within ts-node's compile time; the bound
  // only turns a hung child into a failure instead of a hung suite.
  const run = (outcome: string) =>
    spawnSync(process.execPath, ["-r", "ts-node/register", "tests/utils/run-script-child.ts", outcome], {
      encoding: "utf8",
      timeout: 60_000,
    });

  it("exits 0 once main resolves, though a handle is still open", () => {
    const child = run("resolve");
    assert.equal(child.status, 0, `child did not exit 0 (signal ${child.signal}); stderr:\n${child.stderr}`);
    assert.equal(child.stdout, "done\n");
  });

  it("exits 1 with the failure and the error once main rejects, though a handle is still open", () => {
    const child = run("reject");
    assert.equal(child.status, 1, `child did not exit 1 (signal ${child.signal}); stderr:\n${child.stderr}`);
    assert.include(child.stderr, "❌ the child failed:");
    assert.include(child.stderr, "boom");
  });
});
