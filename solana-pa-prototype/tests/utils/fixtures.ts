import { spawn } from "child_process";
import { existsSync, readFileSync } from "fs";
import path from "path";

// PA_TEST_MODE selects which fixture set the suite runs against:
// tests/fixtures/ (real Groth16 proofs, selector 0xe71e6620) or
// tests/fixtures/mock/ (mock seals, selector 0xffffffff, accepted only by
// the localnet mock verifier). The build compiles in its mode's selector
// (scripts/validator-deploy.sh's use_test_mode_selector); the fixture's
// selector picks the verifier-entry PDA and the verifier program.
// A cluster run (ops.sh anchor-test) proves its own set for the deployment into
// PA_FIXTURE_DIR, each fixture when a test first loads it, under the run's
// salt (PA_FIXTURE_SALT) and the deployment's kind tree (PA_KIND_TREE).
const MODE = process.env.PA_TEST_MODE ?? "real";
if (MODE !== "real" && MODE !== "mock") {
  throw new Error(`PA_TEST_MODE must be "real" or "mock", got "${MODE}"`);
}
const MODE_DIR = MODE === "mock" ? "mock" : "";
const FIXTURE_DIR = path.resolve(process.env.PA_FIXTURE_DIR || path.join("tests", "fixtures", MODE_DIR));

export type Fixture = {
  format: string;
  aggregation_strategy: string;
  aggregation_proof_type: string;
  selector: string; // "0xe71e6620" format
  tx_b64: string;
  tx_tampered_b64?: string;
  consumed_nullifiers_b64: string[];
  // Created commitments in instance order — the leaves settlement appends;
  // used to predict the produced-root marker. Absent on rejection fixtures.
  created_commitments_b64?: string[];
  historical_roots_b64?: string[];
};

function readJson<T>(filePath: string): T {
  return JSON.parse(readFileSync(filePath, "utf8")) as T;
}

/**
 * Load a fixture of the suite's set. In a cluster run, a fixture the run's
 * set does not hold yet is proven first: proving each fixture when a test
 * first needs it stops at the first failing test and proves nothing the run
 * does not use.
 */
export async function loadFixture<T = Fixture>(filename: string): Promise<T> {
  const file = path.join(FIXTURE_DIR, filename);
  if (!existsSync(file) && process.env.PA_FIXTURE_SALT) {
    if (!proving.has(filename)) proving.set(filename, proveForClusterRun(filename));
    await proving.get(filename);
  }
  return readJson<T>(file);
}

/**
 * Load a fixture proven for the previous build tests/upgrade/ starts from
 * (tests/fixtures/previous/, its mock/ in mock mode): that build accepts
 * only proofs for the verifier selector it was initialized with.
 */
export function loadPreviousFixture<T = Fixture>(filename: string): T {
  return readJson<T>(path.join("tests", "fixtures", "previous", MODE_DIR, filename));
}

// The proof of each fixture a cluster run has started: a second test that
// loads the fixture waits for it rather than proving it again alongside.
const proving = new Map<string, Promise<void>>();

/**
 * Prove `filename` into a cluster run's fixture set with the recipe
 * scripts/regen-fixtures.sh holds for it. The proof takes minutes, so it runs
 * without blocking the event loop: a process that blocks that long leaves
 * its pooled RPC connections stale, and its next request fails.
 */
function proveForClusterRun(filename: string): Promise<void> {
  const kindTree = process.env.PA_KIND_TREE;
  if (!kindTree) throw new Error("a cluster run (PA_FIXTURE_SALT set) needs PA_KIND_TREE to prove its fixtures");
  const args = ["real", "--out", FIXTURE_DIR, "--salt", process.env.PA_FIXTURE_SALT!, "--kind-tree", kindTree];
  return new Promise((resolve, reject) => {
    const prover = spawn("./scripts/regen-fixtures.sh", [...args, "--only", filename], { stdio: "inherit" });
    prover.on("error", reject);
    prover.on("exit", (code, signal) =>
      code === 0 ? resolve() : reject(new Error(`proving ${filename} failed (exit ${code}, signal ${signal})`)),
    );
  });
}

/**
 * Read a fixture that must already exist, for a file whose fixtures are all
 * committed, or before any test runs; fail naming the command that
 * regenerates the fixture set.
 */
export function requireFixture(filename: string): Fixture {
  const file = path.join(FIXTURE_DIR, filename);
  if (!existsSync(file)) {
    throw new Error(`${file} missing; generate with: ./scripts/dev.sh regen-fixtures ${MODE}`);
  }
  return readJson<Fixture>(file);
}

export function parseSelectorFromFixture(selectorHex: string): Buffer {
  const hex = selectorHex.replace(/^0x/, "");
  if (hex.length !== 8) {
    throw new Error(`Invalid selector format: ${selectorHex} (expected 8 hex chars)`);
  }
  return Buffer.from(hex, "hex");
}

/** The created commitments a successful settlement of `fixture` appends. */
export function createdCommitmentsOf(fixture: Fixture): Buffer[] {
  if (fixture.created_commitments_b64 === undefined) {
    throw new Error("fixture is missing created_commitments_b64 — regenerate it with ./scripts/dev.sh regen-fixtures");
  }
  return fixture.created_commitments_b64.map((b) => Buffer.from(b, "base64"));
}

/** The serialized tampered clone of `fixture`'s transaction. */
export function tamperedTxOf(fixture: Fixture): Buffer {
  if (!fixture.tx_tampered_b64) {
    throw new Error("fixture is missing tx_tampered_b64 — regenerate it with ./scripts/dev.sh regen-fixtures");
  }
  return Buffer.from(fixture.tx_tampered_b64, "base64");
}
