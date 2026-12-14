#!/usr/bin/env bash
# Shared program-address, build, and validator lifecycle functions.
# Source this file from other scripts; do not execute directly.
# Consumers: anchor-test.sh (local integration flow), ops.sh (cluster ops) and
# dev.sh (which loads the program addresses).
#
# Required variables (set by caller before sourcing):
#   PROJECT_DIR     - path to solana-pa-prototype
#
# Optional variables:
#   CLUSTER_URL          - RPC URL (default: http://127.0.0.1:8899)
#   VALIDATOR_LEDGER     - ledger directory (default: $PROJECT_DIR/.validator-ledger)
#   VALIDATOR_LOG        - log file (default: $PROJECT_DIR/.validator.log)
#   ANCHOR_WALLET_PATH   - wallet path (default: ~/.config/solana/id.json)
#
# Exported after load_program_ids:
#   <NAME>_PROGRAM_ID for every program (program_id_var)
#
# Exported after workspace_program_args:
#   WORKSPACE_PROGRAM_ARGS
#
# Exported after start_validator:
#   VALIDATOR_PID

: "${PROJECT_DIR:=$(pwd)}"

CLUSTER_URL="${CLUSTER_URL:-http://127.0.0.1:8899}"
VALIDATOR_LEDGER="${VALIDATOR_LEDGER:-${PROJECT_DIR}/.validator-ledger}"
VALIDATOR_LOG="${VALIDATOR_LOG:-${PROJECT_DIR}/.validator.log}"
ANCHOR_WALLET_PATH="${ANCHOR_WALLET:-$HOME/.config/solana/id.json}"

# Programs and PDAs copied from devnet into every local validator's genesis:
# the RISC0 verifier stack, and the Program Metadata program that holds the
# programs' canonical IDL accounts. The copies are committed in
# DEVNET_CLONE_DIR, so tests never touch the network; refresh_devnet_programs
# replaces them.
# The router is the one the adapter compiles in (RISC_ZERO_VERIFIER_ROUTER,
# env/localnet.env); its entry for RISC_ZERO_VERIFIER_SELECTOR names the
# risc0 3.1.0 verifier. The risc0 3.0.0 verifier and its entry stay for the
# previous adapter build, which tests/upgrade/ settles a proof for before
# upgrading it.
VERIFIER_ROUTER="$(sed -n 's/^RISC_ZERO_VERIFIER_ROUTER=//p' "${PROJECT_DIR}/env/localnet.env")"
if [[ -z "$VERIFIER_ROUTER" ]]; then
  echo "❌ ${PROJECT_DIR}/env/localnet.env names no RISC_ZERO_VERIFIER_ROUTER." >&2
  exit 1
fi
GROTH16_VERIFIER="5RrWAZFxm9biQ1PxD6azhevG2popHEC3gDJnZ4YoK1Ba"
GROTH16_VERIFIER_V3_0="2Yfa83Lzbn71ie3J1KQRiNQz1qHnvVm8gkBCpXZQ7ajD"
ROUTER_PDA="9ZJmYSYaYq38GfwQMsEw5gkzfr94Vbzw6Nv53yQuCv2S"
VERIFIER_ENTRY_PDA="EJEySCEHPgGS1AEz54e2b3SqSzcDJtMuZAbvnSiPJRoS"
VERIFIER_ENTRY_PDA_V3_0="4ktbrXwBXZMoND5qb3J6abS1m8KqwUtCjjDBebJ4vqey"
PROGRAM_METADATA="ProgM6JCCvbYkfKqJYHePx4xxSUSqJp7rh8Lyv7nk7S"
DEVNET_CLONE_PROGRAMS=("$VERIFIER_ROUTER" "$GROTH16_VERIFIER" "$GROTH16_VERIFIER_V3_0" "$PROGRAM_METADATA")
DEVNET_CLONE_ACCOUNTS=("$ROUTER_PDA" "$VERIFIER_ENTRY_PDA" "$VERIFIER_ENTRY_PDA_V3_0")
DEVNET_CLONE_DIR="${PROJECT_DIR}/devnet-programs"
# Selector the synthetic genesis VerifierEntry registers the localnet
# mock verifier under (risc0 fake-receipt convention); a mock-proof build
# compiles it in as RISC_ZERO_VERIFIER_SELECTOR (use_test_mode_selector).
MOCK_SELECTOR="0xffffffff"

VALIDATOR_PID=""

# The workspace programs (every package under programs/), one row each,
# keyed by the program's [lib] name: its Anchor program name, the basename of
# its binary in target/deploy/, and (upper-cased) the prefix of its address
# variable <NAME>_PROGRAM_ID. Every build, genesis load, deploy, lint, and
# cleanup iterates this table; load_workspace_programs fails if it and programs/
# disagree. Columns:
#   target        ops.sh deploy target; "-" marks a localnet-only program
#                 (integration-suite support, never deployed to a cluster)
#   sol           SOL a cluster deploy of it needs: rent for its binary
#                 (production builds measured at PA 532K ~3.7, BTF 73K ~0.5)
#                 plus fee headroom; "-" for localnet-only
#                 programs
#   dev_features  Cargo features of the development build ("-": none)
#   dev_only_ix   the instructions those features add, which the production
#                 build's IDL must lack (build_programs_release checks it)
PROGRAM_TABLE="
protocol_adapter      pa   5  dev-teardown  close_markers_batch,dev_set_schema_version
block_time_forwarder  btf  2  -             -
test_forwarder        -    -  -             -
mock_verifier         -    -  -             -
"

# Parsed from PROGRAM_TABLE: PROGRAM_NAMES and PROGRAM_TARGETS in table
# order; per name, PROGRAM_DEV_FEATURES and PROGRAM_DEV_ONLY_IX; per target,
# PROGRAM_BY_TARGET (its program name) and PROGRAM_DEPLOY_SOL.
PROGRAM_NAMES=()
PROGRAM_TARGETS=()
declare -A PROGRAM_DEV_FEATURES=() PROGRAM_DEV_ONLY_IX=() PROGRAM_BY_TARGET=() PROGRAM_DEPLOY_SOL=()

parse_program_table() {
  local name target sol features dev_ix
  while read -r name target sol features dev_ix; do
    [[ -n "$name" ]] || continue
    PROGRAM_NAMES+=("$name")
    PROGRAM_DEV_FEATURES[$name]="$features"
    PROGRAM_DEV_ONLY_IX[$name]="$dev_ix"
    if [[ "$target" != "-" ]]; then
      PROGRAM_TARGETS+=("$target")
      PROGRAM_BY_TARGET[$target]="$name"
      PROGRAM_DEPLOY_SOL[$target]="$sol"
    fi
  done <<<"$PROGRAM_TABLE"
}
parse_program_table
# The deploy targets as a usage alternation, e.g. "pa|btf".
DEPLOY_TARGETS="$(IFS='|'; echo "${PROGRAM_TARGETS[*]}")"

# Per program name, from cargo metadata: its Cargo package name and the path
# of its lib.rs (directory names do not track program names — the PA's is
# solana-pa-prototype). Filled by load_workspace_programs, which needs cargo,
# so sourcing this file stays safe outside the Nix shell.
declare -A PROGRAM_PACKAGE=() PROGRAM_SRC=()

load_workspace_programs() {
  if [[ ${#PROGRAM_SRC[@]} -gt 0 ]]; then
    return 0
  fi
  local metadata rows lib pkg src name
  metadata="$(cargo metadata --no-deps --format-version=1 --manifest-path "$PROJECT_DIR/Cargo.toml")"
  # Every workspace member is a program (members = programs/*).
  rows="$(node -e '
    const { packages } = JSON.parse(require("fs").readFileSync(0, "utf-8"));
    for (const p of packages) {
      const lib = p.targets.find((t) => t.kind.includes("lib"));
      if (!lib) {
        console.error(`workspace package ${p.name} has no lib target`);
        process.exit(1);
      }
      console.log(lib.name, p.name, lib.src_path);
    }
  ' <<<"$metadata")"
  while read -r lib pkg src; do
    if [[ -z "${PROGRAM_DEV_FEATURES[$lib]+set}" ]]; then
      echo "    ❌ Program '${lib}' (package ${pkg}) is not in PROGRAM_TABLE (scripts/validator-deploy.sh)." >&2
      echo "       Builds, genesis loads, and deploys iterate that table; add a row for it." >&2
      exit 1
    fi
    PROGRAM_PACKAGE[$lib]="$pkg"
    PROGRAM_SRC[$lib]="$src"
  done <<<"$rows"
  for name in "${PROGRAM_NAMES[@]}"; do
    if [[ -z "${PROGRAM_SRC[$name]+set}" ]]; then
      echo "    ❌ PROGRAM_TABLE lists '${name}', which is not a program under programs/." >&2
      exit 1
    fi
  done
}

# ── Helpers ────────────────────────────────────────────────────────────

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Missing required command: $1"
    echo "Run this inside the Nix dev shell: nix develop"
    exit 1
  fi
}

# Program addresses are configuration (env/<cluster>.env) and program
# keypairs are secrets (env/<cluster>.keys.env, never committed): fail if any
# tracked file is a keypair (a JSON array of 64 numbers, whatever its name) or
# any program declares its address as a literal.
# Requires load_workspace_programs.
check_program_ids_not_in_tree() {
  local file name literal failed=0
  while IFS= read -r -d '' file; do
    if jq -e 'type == "array" and length == 64 and all(.[]; type == "number")' "$file" >/dev/null; then
      echo "❌ ${file} is a keypair; keypairs belong outside the repository, named in env/<cluster>.keys.env." >&2
      failed=1
    fi
  done < <(git ls-files -z -- '*.json')
  for name in "${PROGRAM_NAMES[@]}"; do
    if literal="$(grep -n 'declare_id!("' "${PROGRAM_SRC[$name]}")"; then
      echo "❌ ${PROGRAM_SRC[$name]} declares its address as a literal; it comes from env/<cluster>.env:" >&2
      echo "$literal" >&2
      failed=1
    fi
  done
  return "$failed"
}

# The variable holding <name>'s address, which its declare_id! reads at
# compile time: protocol_adapter → PROTOCOL_ADAPTER_PROGRAM_ID.
program_id_var() {
  echo "${1^^}_PROGRAM_ID"
}

# The variable env/<cluster>.keys.env names <name>'s keypair path in:
# protocol_adapter → PROTOCOL_ADAPTER_PROGRAM_KEYPAIR.
program_keypair_var() {
  echo "${1^^}_PROGRAM_KEYPAIR"
}

# Export every program's address variable for <cluster>. env/localnet.env
# names every program. For another cluster, env/<cluster>.env then names
# every program deployed there; the localnet-only programs keep their
# env/localnet.env addresses, since a cluster run still builds every
# program's IDL.
load_program_ids() {
  local cluster="$1" file target name var
  local files=("${PROJECT_DIR}/env/localnet.env")
  if [[ "$cluster" != "localnet" ]]; then
    file="${PROJECT_DIR}/env/${cluster}.env"
    if [[ ! -f "$file" ]]; then
      echo "❌ ${file} does not exist: no cluster '${cluster}' is configured." >&2
      exit 1
    fi
    for target in "${PROGRAM_TARGETS[@]}"; do
      var="$(program_id_var "${PROGRAM_BY_TARGET[$target]}")"
      if ! grep -q "^${var}=" "$file"; then
        echo "❌ ${file} names no address for ${PROGRAM_BY_TARGET[$target]} (${var})." >&2
        exit 1
      fi
    done
    files+=("$file")
  fi
  for file in "${files[@]}"; do
    set -a
    source "$file"
    set +a
  done
  for name in "${PROGRAM_NAMES[@]}"; do
    var="$(program_id_var "$name")"
    if [[ -z "${!var:-}" ]]; then
      echo "❌ No address for ${name}: ${var} is unset after loading env/localnet.env." >&2
      exit 1
    fi
  done
}

# Compile in the selector of the verifier test mode $1 (real|mock) proves
# for: real keeps env/localnet.env's RISC_ZERO_VERIFIER_SELECTOR, verified by
# the devnet-cloned verifier; mock takes MOCK_SELECTOR, which the localnet
# router routes to the mock verifier. Requires load_program_ids localnet.
use_test_mode_selector() {
  if [[ "$1" == "mock" ]]; then
    export RISC_ZERO_VERIFIER_SELECTOR="$MOCK_SELECTOR"
  fi
}

# The address of <name>. Requires load_program_ids.
get_program_id() {
  local var
  var="$(program_id_var "$1")"
  echo "${!var}"
}

ensure_wallet() {
  mkdir -p "$(dirname "$ANCHOR_WALLET_PATH")"
  if [[ ! -f "$ANCHOR_WALLET_PATH" ]]; then
    echo "Generating Solana keypair..."
    solana-keygen new --no-bip39-passphrase -o "$ANCHOR_WALLET_PATH"
  fi
}

# The SBPF version every program build targets: local and CI builds here, and
# the solana-verify deterministic build (ops.sh verify-build), whose
# `cargo build-sbf` would otherwise default to v0.
SBPF_ARCH="v3"

anchor_build() {
  require_cmd anchor
  checked_sbf_build anchor build --arch "$SBPF_ARCH" "$@"
}

# Run an SBF build command and fail if it failed or reported a stack-frame
# overflow. The SBF backend reports a function whose frame exceeds the 4 KiB
# limit as an "Error: Function ... overflows the maximum allowed frame space"
# line yet still exits 0; such a function corrupts memory when it runs on
# chain.
checked_sbf_build() {
  local build_log build_status=0 grep_status=0
  build_log="$(mktemp)"
  "$@" 2>&1 | tee "$build_log" || build_status=$?
  grep -E "overflows the maximum allowed frame space|Stack offset of .* exceeded max offset" "$build_log" || grep_status=$?
  rm "$build_log"
  if ((build_status != 0)); then
    echo "❌ $* exited with status ${build_status}." >&2
    exit "$build_status"
  fi
  case "$grep_status" in
    0)
      echo "❌ The SBF build reported stack-frame overflows (above); a program would crash on chain." >&2
      exit 1
      ;;
    1) ;; # grep found no overflow report
    *)
      echo "❌ Could not scan the build log for stack-frame overflows (grep status ${grep_status})." >&2
      exit 1
      ;;
  esac
}

fixture_matches_program_id() {
  local fixture_path="$1"
  local program_id="$2"
  local expected_selector="${3:-}"

  node -e '
    const fs = require("fs");
    const bs58 = require("bs58").default || require("bs58");

    const fixturePath = process.argv[1];
    const programId = process.argv[2];
    const expectedSelector = process.argv[3];

    const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf-8"));
    if (!fixture.selector || !fixture.tx_b64) {
      process.exit(1);
    }
    if (expectedSelector && fixture.selector !== expectedSelector) {
      process.exit(1);
    }

    const txBytes = Buffer.from(fixture.tx_b64, "base64");
    const programIdBytes = Buffer.from(bs58.decode(programId));
    process.exit(txBytes.includes(programIdBytes) ? 0 : 1);
  ' "$fixture_path" "$program_id" "$expected_selector"
}

# The spec files that build on whatever state they find: every tests/**/*.ts
# outside tests/utils/ (the support modules), tests/fresh/ and
# tests/terminal/, sorted. A cluster run runs these.
history_spec_files() {
  find tests -name '*.ts' -not -path 'tests/utils/*' -not -path 'tests/fresh/*' -not -path 'tests/terminal/*' \
    -not -path 'tests/upgrade/*' |
    LC_ALL=C sort
}

# The upgrade-path spec files, sorted: tests/upgrade/<program>.ts starts on
# that program's previous build (tests/fixtures/previous/<program>.so),
# upgrades it in place and runs it, each on its own validator.
upgrade_spec_files() {
  find tests/upgrade -name '*.ts' | LC_ALL=C sort
}

# Every spec file in the order the local suite runs them against one
# validator: tests/fresh/ (they only work on a fresh deployment), then
# history_spec_files, then tests/terminal/ (they change the deployment for
# good), each group sorted.
suite_spec_files() {
  find tests/fresh -name '*.ts' | LC_ALL=C sort
  history_spec_files
  find tests/terminal -name '*.ts' | LC_ALL=C sort
}

# The two suite proof modes; each entry point validates its own input.
validate_test_mode() {
  if [[ "$1" != "real" && "$1" != "mock" ]]; then
    echo "❌ test mode must be 'real' or 'mock', got '$1'" >&2
    exit 1
  fi
}

# Poll the validator's health endpoint until it answers. A refused
# connection is the expected state while it boots, so the probe's own
# output is discarded; a validator that exits during boot fails at once.
wait_for_validator() {
  local url="$1"
  local attempts=60

  for _ in $(seq 1 "$attempts"); do
    if curl -fs -o /dev/null "${url}/health"; then
      return 0
    fi
    if ! kill -0 "$VALIDATOR_PID"; then
      echo "Validator process ${VALIDATOR_PID} exited during startup" >&2
      return 1
    fi
    sleep 1
  done

  echo "Validator did not become healthy within ${attempts}s" >&2
  return 1
}

# ── Main functions ─────────────────────────────────────────────────────

require_commands() {
  require_cmd solana
  require_cmd solana-test-validator
  require_cmd cargo
  require_cmd node
  require_cmd jq
  require_cmd yarn
  require_cmd curl
}

# Install exactly the committed yarn.lock. The commands that sign against a
# cluster run here, so a lockfile change is only ever deliberate: update-deps.
ensure_node_modules() {
  if ! yarn install --frozen-lockfile; then
    echo "❌ yarn install --frozen-lockfile failed; yarn's error is above." >&2
    echo "   yarn.lock is unchanged. If package.json changed, regenerate the" >&2
    echo "   lockfile deliberately with ./scripts/dev.sh update-deps and commit it." >&2
    return 1
  fi
}

# Packages whose locked version must match across every Cargo.lock that
# contains them: the version for a crates.io package, the commit for a git
# one. Skew silently produces proofs that don't verify on chain (arm-risc0) or
# compile errors that look like unrelated bugs (anoma-pa-solana-client).
LOCK_SYNC_PACKAGES=(anoma-rm-core anoma-pa-solana-client)

# Every Cargo.lock that participates in the build. New independent workspaces
# (a fresh tools/* crate, a separate guest, etc.) must be added here AND the
# consumers must keep working when one of these lockfiles is absent on a branch.
LOCK_FILES=(
  Cargo.lock
  tools/fixture-gen/Cargo.lock
  ../crates/integration-test/Cargo.lock
)

# Print the locked pin of <pkg> in <lockfile>: "<version>" for a crates.io
# package, "git <commit>" for a git one; nothing if the lockfile lacks it.
lock_pin_for() {
  local lockfile="$1"
  local pkg="$2"
  if [[ ! -f "$lockfile" ]]; then
    return 0
  fi
  # A lockfile without $pkg is a legitimate case: different lockfiles have
  # different dep sets.
  local block
  if ! block="$(grep -A2 "^name = \"${pkg}\"$" "$lockfile")"; then
    return 0
  fi
  if [[ "$block" =~ source\ =\ \"git\+[^\"#]*#([a-f0-9]+)\" ]]; then
    echo "git ${BASH_REMATCH[1]}"
  elif [[ "$block" =~ source\ =\ \"registry\+ && "$block" =~ version\ =\ \"([^\"]+)\" ]]; then
    echo "${BASH_REMATCH[1]}"
  else
    echo "❌ ${lockfile}: cannot read the locked version of ${pkg}:" >&2
    echo "$block" >&2
    return 1
  fi
}

# Verify every present lockfile is the resolution of its manifests
# (`cargo metadata --locked` fails when the lockfile would have to change,
# including when its manifests no longer resolve at all), and every package in
# LOCK_SYNC_PACKAGES resolves to the same pin across every present lockfile
# that contains it. Exits non-zero if either fails. Needs cargo: run it in the
# Nix shell.
ensure_lockfile_sync() {
  local pkg lockfile commit ref_commit ref_file mismatch=0 stale=0
  for lockfile in "${LOCK_FILES[@]}"; do
    [[ -f "$PROJECT_DIR/$lockfile" ]] || continue
    # stdout is the resolved graph as JSON; cargo's errors go to stderr.
    if ! cargo metadata --locked --format-version 1 \
      --manifest-path "$PROJECT_DIR/${lockfile%Cargo.lock}Cargo.toml" > /dev/null; then
      echo "❌ ${lockfile} is not the resolution of its manifests (cargo error above)." >&2
      stale=1
    fi
  done
  if [[ $stale -ne 0 ]]; then
    echo "Fix: ./scripts/dev.sh lock-sync" >&2
    return 1
  fi
  for pkg in "${LOCK_SYNC_PACKAGES[@]}"; do
    ref_commit=''
    ref_file=''
    for lockfile in "${LOCK_FILES[@]}"; do
      local full="$PROJECT_DIR/$lockfile"
      [[ -f "$full" ]] || continue
      commit="$(lock_pin_for "$full" "$pkg")" || return 1
      [[ -n "$commit" ]] || continue
      if [[ -z "$ref_commit" ]]; then
        ref_commit="$commit"
        ref_file="$lockfile"
      elif [[ "$commit" != "$ref_commit" ]]; then
        if [[ $mismatch -eq 0 ]]; then
          echo "❌ Cargo.lock skew detected:" >&2
        fi
        echo "  ${pkg}:" >&2
        echo "    ${ref_file}: ${ref_commit}" >&2
        echo "    ${lockfile}: ${commit}" >&2
        mismatch=1
        ref_commit="$commit"
        ref_file="$lockfile"
      fi
    done
  done
  if [[ $mismatch -ne 0 ]]; then
    echo "" >&2
    echo "Fix: ./scripts/dev.sh lock-sync" >&2
    return 1
  fi
}

# The Cargo arguments of <name>'s development build, into DEV_CARGO_ARGS.
dev_cargo_args() {
  DEV_CARGO_ARGS=()
  if [[ "${PROGRAM_DEV_FEATURES[$1]}" != "-" ]]; then
    DEV_CARGO_ARGS=(-- --features "${PROGRAM_DEV_FEATURES[$1]}")
  fi
}

build_programs_dev() {
  # $1 = "noidl" skips IDL generation — a separate host `cargo test` compile
  # pass per program that pure compile checks don't need. Anything that runs
  # the TS operator scripts or tests needs the IDLs (and target/types): they
  # resolve every program, and its ID, through the Anchor workspace.
  local idl_flag=() name
  if [[ "${1:-}" == "noidl" ]]; then
    idl_flag=(--no-idl)
  fi

  load_workspace_programs

  echo "    Building programs (development build)..."
  # One build per program: dev features are per-package Cargo features.
  for name in "${PROGRAM_NAMES[@]}"; do
    dev_cargo_args "$name"
    anchor_build -p "$name" "${idl_flag[@]}" "${DEV_CARGO_ARGS[@]}"
  done
}

# The development IDLs and TypeScript types alone, without the SBF compile:
# what the TS scripts and spec files compile against, for a run against
# programs that are already deployed. The specs reference dev-only
# instructions (in tests a cluster run skips), so the types must be the
# development build's, whichever build last wrote target/.
build_dev_idls() {
  local name
  load_workspace_programs
  require_cmd anchor
  echo "    Generating the development IDLs and types..."
  mkdir -p target/idl target/types
  for name in "${PROGRAM_NAMES[@]}"; do
    dev_cargo_args "$name"
    anchor idl build -p "$name" -o "target/idl/${name}.json" -t "target/types/${name}.ts" "${DEV_CARGO_ARGS[@]}"
  done
}

# The cluster programs' production IDLs and TypeScript types alone, without
# the SBF compile: what the operator scripts compile against. Leaves
# target/deploy untouched.
build_release_idls() {
  local target name
  load_workspace_programs
  require_cmd anchor
  echo "    Generating the production IDLs and types..."
  mkdir -p target/idl target/types
  for target in "${PROGRAM_TARGETS[@]}"; do
    name="${PROGRAM_BY_TARGET[$target]}"
    anchor idl build -p "$name" -o "target/idl/${name}.json" -t "target/types/${name}.ts"
  done
}

# The production build: plain `anchor build` of the cluster programs, none of
# their dev features. Each program with dev features gets its production IDL
# checked against its development IDL, so this stays a self-checking command
# rather than a convention nothing enforces.
build_programs_release() {
  load_workspace_programs

  local target name idl_path
  echo "    Building the cluster programs (production build)..."
  for target in "${PROGRAM_TARGETS[@]}"; do
    name="${PROGRAM_BY_TARGET[$target]}"
    idl_path="target/idl/${name}.json"
    rm -f "$idl_path"
    anchor_build -p "$name"
    if [[ ! -f "$idl_path" ]]; then
      echo "❌ release build: anchor build did not produce an IDL at ${idl_path}" >&2
      exit 1
    fi
    assert_release_idl_lacks_dev_only "$name"
  done
}

# <name>'s production IDL (target/idl) must be exactly its development IDL
# minus the dev-only instructions PROGRAM_TABLE declares, and each declared
# instruction must be in the development IDL. So the check fails when a
# dev-only instruction reaches the production build, and when the development
# build gains or loses anything the declaration does not account for. The
# development IDL comes from the IDL half of the development build (same
# features), without the SBF compile. A program without dev features has
# nothing to check.
assert_release_idl_lacks_dev_only() {
  local name="$1"
  local dev_idl
  [[ "${PROGRAM_DEV_FEATURES[$name]}" != "-" ]] || return 0
  require_cmd anchor
  dev_idl="$(mktemp --suffix .json)"
  dev_cargo_args "$name"
  anchor idl build -p "$name" -o "$dev_idl" "${DEV_CARGO_ARGS[@]}"
  if ! node -e '
    const fs = require("fs");
    const [name, devPath, releasePath, declaredList] = process.argv.slice(1);
    const dev = JSON.parse(fs.readFileSync(devPath, "utf-8"));
    const release = JSON.parse(fs.readFileSync(releasePath, "utf-8"));
    const declared = declaredList === "-" ? [] : declaredList.split(",");
    const devNames = dev.instructions.map((ix) => ix.name);
    const releaseNames = release.instructions.map((ix) => ix.name);
    const problems = [];
    const report = (what, names) => names.length && problems.push(`${what}: ${names.join(", ")}`);
    report("declared dev-only but absent from the development IDL", declared.filter((n) => !devNames.includes(n)));
    report("dev-only instruction present in the production IDL", declared.filter((n) => releaseNames.includes(n)));
    report(
      "only in the development IDL but not declared dev-only",
      devNames.filter((n) => !releaseNames.includes(n) && !declared.includes(n)),
    );
    report("only in the production IDL", releaseNames.filter((n) => !devNames.includes(n)));
    const expected = { ...dev, instructions: dev.instructions.filter((ix) => !declared.includes(ix.name)) };
    if (problems.length === 0 && JSON.stringify(expected) !== JSON.stringify(release)) {
      problems.push("the IDLs differ beyond the declared dev-only instructions (types, accounts, events, or instruction signatures)");
    }
    if (problems.length > 0) {
      console.error(`❌ release build: ${name} production IDL (${releasePath}) is not its development IDL minus the declared dev-only instructions (${declaredList}):`);
      problems.forEach((p) => console.error(`   - ${p}`));
      process.exit(1);
    }
    console.log(`    ✅ Production build: ${name} IDL is the development IDL minus its dev-only instructions (${declared.join(", ")}).`);
  ' "$name" "$dev_idl" "target/idl/${name}.json" "${PROGRAM_DEV_ONLY_IX[$name]}"; then
    rm -f "$dev_idl"
    exit 1
  fi
  rm -f "$dev_idl"
}

# The subdirectory of tests/fixtures/ (and of tests/fixtures/previous/) that
# holds test mode $1's files: mock/ for mock, the directory itself for real,
# as tests/utils/fixtures.ts's MODE_DIR.
test_mode_dir() {
  if [[ "$1" == "mock" ]]; then
    echo "mock/"
  fi
}

# Validate the required fixture for the given test mode ($1, real|mock):
# it must exist, contain the current BTF program ID, and carry the selector
# its mode compiles in (use_test_mode_selector) — a mock fixture in the real
# dir (or vice versa) would silently run the suite against the wrong verifier.
check_required_fixture() {
  local mode="$1"
  local required_fixture
  required_fixture="tests/fixtures/$(test_mode_dir "$mode")batch_groth16.json"
  if [[ ! -f "$required_fixture" ]] ||
    ! fixture_matches_program_id "$required_fixture" "$(get_program_id block_time_forwarder)" "$RISC_ZERO_VERIFIER_SELECTOR"; then
    echo "Required fixture is missing, stale, or carries the wrong selector"
    echo "for ${mode} mode (expected ${RISC_ZERO_VERIFIER_SELECTOR}): ${required_fixture}"
    echo "Regenerate with: ./scripts/dev.sh regen-fixtures ${mode}"
    exit 1
  fi
}

# Replace the committed copy of the devnet programs (the RISC0 verifier stack
# and the Program Metadata program) in DEVNET_CLONE_DIR with devnet's current
# state, read through the RPC endpoint
# $1: each program's binary and its devnet upgrade authority (the groth16
# verifier's authority is the router PDA, which the router relies on), and
# each PDA's account data.
refresh_devnet_programs() {
  local rpc="$1" id addr
  mkdir -p "$DEVNET_CLONE_DIR"
  echo "Copying the devnet programs into ${DEVNET_CLONE_DIR}"
  for id in "${DEVNET_CLONE_PROGRAMS[@]}"; do
    solana program dump --url "$rpc" "$id" "${DEVNET_CLONE_DIR}/${id}.so"
    solana program show --url "$rpc" "$id" --output json |
      jq -j --arg id "$id" '.authority // error("devnet program \($id) reports no upgrade authority")' \
        >"${DEVNET_CLONE_DIR}/${id}.authority"
  done
  for addr in "${DEVNET_CLONE_ACCOUNTS[@]}"; do
    solana account --url "$rpc" "$addr" --output json --output-file "${DEVNET_CLONE_DIR}/${addr}.json" >/dev/null
  done
}

# Set WORKSPACE_PROGRAM_ARGS to the solana-test-validator arguments that load
# every workspace program at genesis from target/deploy at its address,
# upgradeable, with the provider wallet as upgrade authority (what
# `anchor deploy` would set). Requires load_program_ids.
# $1, if given, names a program to load at its previous build instead, from
# tests/fixtures/previous/<name>.so (previous/mock/<name>.so in mock mode,
# the build with the mock verifier's selector compiled in): a cluster that
# has not been upgraded yet.
workspace_program_args() {
  local previous="${1:-}" name so
  WORKSPACE_PROGRAM_ARGS=()
  if [[ -n "$previous" && " ${PROGRAM_NAMES[*]} " != *" ${previous} "* ]]; then
    echo "❌ ${previous} is not a workspace program (PROGRAM_TABLE)." >&2
    exit 1
  fi
  for name in "${PROGRAM_NAMES[@]}"; do
    so="target/deploy/${name}.so"
    if [[ "$name" == "$previous" ]]; then
      so="tests/fixtures/previous/$(test_mode_dir "$PA_TEST_MODE")${name}.so"
    fi
    if [[ ! -f "$so" ]]; then
      echo "❌ ${so} is missing; build the programs first ('./scripts/anchor-test.sh build', or the default phase)." >&2
      exit 1
    fi
    WORKSPACE_PROGRAM_ARGS+=(--upgradeable-program "$(get_program_id "$name")" "$so" "$ANCHOR_WALLET_PATH")
  done
}

# The synthetic VerifierEntry accounts preloaded at genesis embed the mock
# verifier's address, so they are written from env/localnet.env's before the
# validator starts (deterministically: a current entry is rewritten as is).
# Requires load_program_ids.
regen_mock_verifier_entries() {
  ensure_node_modules
  npx ts-node -P tsconfig.json scripts/regen-mock-verifier-entry.ts "$(get_program_id mock_verifier)"
}

# Start a validator on a fresh ledger with the devnet programs (the
# committed copy in DEVNET_CLONE_DIR) and the genesis account fixtures preloaded. Extra
# arguments are passed to solana-test-validator (e.g. WORKSPACE_PROGRAM_ARGS).
start_validator() {
  local clone_args=() id addr file
  for id in "${DEVNET_CLONE_PROGRAMS[@]}"; do
    for file in "${DEVNET_CLONE_DIR}/${id}.so" "${DEVNET_CLONE_DIR}/${id}.authority"; do
      if [[ ! -s "$file" ]]; then
        echo "❌ ${file} is missing; restore it from git, or run ./scripts/dev.sh refresh-devnet-programs --url <devnet rpc>." >&2
        return 1
      fi
    done
    clone_args+=(--upgradeable-program "$id" "${DEVNET_CLONE_DIR}/${id}.so" "$(<"${DEVNET_CLONE_DIR}/${id}.authority")")
  done
  for addr in "${DEVNET_CLONE_ACCOUNTS[@]}"; do
    file="${DEVNET_CLONE_DIR}/${addr}.json"
    if [[ ! -s "$file" ]]; then
      echo "❌ ${file} is missing; restore it from git, or run ./scripts/dev.sh refresh-devnet-programs --url <devnet rpc>." >&2
      return 1
    fi
    clone_args+=(--account "$addr" "$file")
  done

  # A process on the RPC port would make the new validator fail to bind. It
  # is not this run's to stop: a validator another run is using, or one an
  # interrupted run left, which its owner stops. lsof exits 1 when nothing
  # listens.
  local holders
  if holders="$(lsof -ti :8899)"; then
    echo "❌ Port 8899 is in use:" >&2
    ps -o pid=,args= -p "${holders//$'\n'/,}" >&2
    echo "   Stop that process (kill <pid>), then run this again." >&2
    return 1
  fi

  mkdir -p "$VALIDATOR_LEDGER"

  # Genesis account fixtures named <prefix><address>.json, preloaded via
  # --account: AnomaPay root markers, and the synthetic VerifierEntry that
  # registers the mock verifier under selector 0xffffffff (loaded in both
  # modes — a PA instance only accepts seals with the selector it was
  # initialized with, so real-mode runs are unaffected).
  local account_args=()
  add_genesis_accounts() {
    local dir="$1" prefix="$2" file base addr
    for file in "$dir/$prefix"*.json; do
      [[ -e "$file" ]] || continue
      base="$(basename "$file")"
      addr="${base#"$prefix"}"
      addr="${addr%.json}"
      account_args+=(--account "$addr" "$file")
    done
  }
  regen_mock_verifier_entries
  add_genesis_accounts tests/fixtures/verifier-entries verifier-entry-

  solana-test-validator \
    --reset \
    --ledger "$VALIDATOR_LEDGER" \
    --rpc-port 8899 \
    --faucet-port 9900 \
    --bind-address 127.0.0.1 \
    "${clone_args[@]}" \
    "${account_args[@]}" \
    "$@" \
    --log \
    >"$VALIDATOR_LOG" 2>&1 &
  VALIDATOR_PID=$!

  if ! wait_for_validator "$CLUSTER_URL"; then
    echo "Validator failed to start. Last lines from ${VALIDATOR_LOG}:"
    tail -n 50 "$VALIDATOR_LOG"
    return 1
  fi
  echo "Validator ready (pid ${VALIDATOR_PID})"
}

# Stop the validator started by start_validator and reap it. It exits 143
# on the SIGTERM sent here; any other status means it had already died.
stop_validator() {
  if [[ -z "${VALIDATOR_PID:-}" ]]; then
    return 0
  fi
  local pid="$VALIDATOR_PID" status=0
  VALIDATOR_PID=""
  if ! kill "$pid"; then
    echo "Validator (pid ${pid}) had already exited" >&2
  fi
  wait "$pid" || status=$?
  if [[ $status -ne 0 && $status -ne 143 ]]; then
    echo "❌ Validator (pid ${pid}) exited with status ${status}; log: ${VALIDATOR_LOG}" >&2
    return 1
  fi
}
