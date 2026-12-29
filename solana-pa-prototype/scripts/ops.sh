#!/usr/bin/env bash
# Cluster operations for the PA programs: build, deploy, initialize, status,
# pause/unpause. One code path for every cluster — the target
# cluster is a flag, never baked into a script. All per-cluster differences
# (RPC URL, explorer links, wallet default, dev-teardown policy) are data set
# in resolve_cluster.
#
# Run through ./scripts/dev.sh, which enters the Nix shell:
#   ./scripts/dev.sh deploy pa --cluster devnet
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

# shellcheck source=validator-deploy.sh
source "${SCRIPT_DIR}/validator-deploy.sh"

usage() {
  cat <<USAGE
Usage: ops.sh <command> [target] --cluster <localnet|devnet|mainnet> [flags]

Commands:
  deploy [${DEPLOY_TARGETS}|all]
                         First-time deploy (default target: all). Deploys the
                         production build; on localnet the PA is initialized
                         at once, while on devnet/mainnet each program's IDL
                         is published and init is left for after the
                         adapter's security metadata is written.
  upgrade [${DEPLOY_TARGETS}|all]
                         Rebuild + upgrade existing programs in place: through
                         their own upgrade (owner wallet) once their upgrade
                         authority is their PDA, else through the loader
  init                   Initialize PA state (idempotent)
  set-kind-tree-root     Replace the PA's kind tree root with
                         PA_KIND_TREE_ROOT (owner wallet).
  deny-logic-refs        Add each PA_DENIED_LOGIC_REFS entry
                         (<hex>:<consumed|created>, comma-separated) to the
                         denylist for consumed or for created resources;
                         created alone deprecates, both deny. Cannot be
                         undone (owner wallet).
  close-uploads          Before the upgrade: lower the deployed build's longest
                         upload expiry to PA_MAX_UPLOAD_SLOTS, close the
                         expired uploads, list the open ones (owner wallet).
  migrate-state          Bring PAState from the previous schema version to
                         this build's, once, right after the upgrade (owner
                         wallet).
  pause                  Pause settlement (owner-only; pa-evm's pause())
  unpause                Resume settlement (owner-only; pa-evm's unpause())
  status                 Show deployment status + wallet balance
  balance                Show wallet address and balance
  idl-publish [${DEPLOY_TARGETS}|all]
                         Publish each program's production IDL on chain (the
                         program's canonical Program Metadata IDL account;
                         signer must be the upgrade authority, so only
                         before init)
  anchor-test [--cluster <c>] [--mode <m>] [spec file...]
                         No cluster: full deterministic local integration
                         flow, every spec file on one validator it starts.
                         With a cluster (localnet: the validator already
                         running): proves a real fixture set for the
                         deployment (new salt, PA_KIND_TREE; through the
                         workers queue when QUEUE_BASE_URL is set, else
                         locally), then runs the
                         spec files that build on any state, without the
                         tests tagged @localnet, against the programs
                         deployed there; on devnet/mainnet, refused when the
                         wallet holds an owner's role (a stored owner, or an
                         upgrade authority that is not the program's PDA).
                         Spec files (paths under tests/) restrict the run to
                         them.
  anchor-build           Build all programs (dev-teardown enabled, no IDL),
                         no deploy: a compile check
  release-build          Build the production binaries, no deploy (verifies
                         each production IDL is its development IDL minus
                         the declared dev-only instructions)
  idl-write              Write the committed IDLs: the PA's production IDL to
                         idl/protocol_adapter.json, the IDL every release tag
                         holds, and the test forwarder's to the harness's
                         idls/test_forwarder.json
  idl-check              Fail when a committed IDL is not the IDL a fresh
                         production build produces
  fmt                    Format check: cargo fmt for the workspace, prettier
                         for the TypeScript (installs the locked packages)
  clippy                 Lint every program, and each one with dev features
                         again with them enabled
  test                   The Rust unit tests (cargo test --workspace) at the
                         local addresses, then the adapter's event signature
                         and IDL seed tests, which need its idl-build feature
  verify-build [--cluster <c>]
                         Deterministic solana-verify Docker build of the PA;
                         with a cluster, compares against the deployed hash
  upgrade-check [--wallet <path>]
                         On a fresh local validator, initialize and upgrade the
                         PA; require the result to be the deterministic build
  harness-programs [--check]
                         Deterministic builds of the four programs the
                         integration-test harness loads (the PA, the mock
                         verifier, the test forwarder and the block-time
                         forwarder) at the local addresses, written to its
                         programs/; with --check, fails when a committed
                         binary is not the fresh build
  harness-lint           The integration-test harness's format check, and
                         clippy with its e2e feature, warnings denied
  harness-test [--e2e]   The integration-test harness's tests on its local
                         runtime, and its e2e environment's unit tests; with
                         --e2e, its e2e cases with real proofs, on its local
                         runtime (E2E_RUNTIME=devnet: on a fork of devnet,
                         DEVNET_RPC_URL), proven by the queue
                         (QUEUE_BASE_URL, QUEUE_AUTH_TOKEN) or locally
                         (E2E_PROVER=local). The suite refuses
                         E2E_RUNTIME=cluster, which runs only a consumer's
                         explicit settlement e2e tests (the forwarder's
                         wrap/transfer/unwrap)
  fixture-gen-lint       fixture-gen's format check, and clippy, warnings
                         denied
  fixture-gen-test       fixture-gen's tests (mock proving: circuits
                         constrained natively, nothing is proven)
  validator              Start the local test validator (RISC0 verifier stack
                         and Program Metadata program copied from devnet,
                         marker fixtures preloaded)
  refresh-devnet-programs --url <rpc>
                         Replace the committed copy of the devnet programs
                         (devnet-programs/) with devnet's current state
  validator-deploy [--mode <m>]
                         Build, start the validator with all programs
                         loaded at genesis, and keep it running
  lock-check             Fail when a Cargo.lock is not the resolution of its
                         manifests, or the lockfiles pin a shared package
                         differently

Flags:
Each command takes only the flags and arguments shown for it, and refuses
any other.

  --cluster <c>    Target cluster: required by the cluster operations,
                   optional for anchor-test and verify-build. Program addresses
                   come from env/localnet.env and, for another cluster,
                   env/<cluster>.env on top; a
                   first deploy reads each program's keypair path from the
                   uncommitted env/<cluster>.keys.env
                   (<NAME>_PROGRAM_KEYPAIR=<path>).
  --wallet <path>  Wallet keypair. Defaults: devnet → scripts/devnet-wallet.json,
                   localnet → ~/.config/solana/id.json, mainnet → none (required).
                   The wallet must exist; nothing is auto-generated.
                   With --cluster, and for upgrade-check (its validator's
                   payer and the PA's owner).
  --url <rpc>      The cluster's RPC endpoint. devnet and mainnet have no
                   default: pass --url or set DEVNET_RPC_URL / MAINNET_RPC_URL
                   (the operator's RPC provider, never the public endpoint).
                   With --cluster, and for refresh-devnet-programs.
  --dev-teardown   deploy/upgrade: build with the dev-teardown feature
                   (close_markers_batch enabled). Localnet only.
  --mode <m>       anchor-test: real runs the suite against Groth16 fixtures and
                   the devnet-cloned verifier; mock runs it against mock
                   fixtures and the localnet mock verifier, and is refused
                   with --cluster. validator-deploy: builds the PA with
                   that mode's verifier selector.
                   Default: PA_TEST_MODE, else real.

Initialization parameters (required by deploy/init when the PA is a target):
  PA_OWNER             The adapter's initial owner (base58), who alone pauses,
                       upgrades and configures it, as pa-evm's initialOwner.

The PA verifies through the RISC Zero verifier router and selector its build
compiles in (RISC_ZERO_VERIFIER_ROUTER, RISC_ZERO_VERIFIER_SELECTOR in
env/<cluster>.env), as pa-evm's implementation holds them as immutables. It
starts on the empty kind tree; set-kind-tree-root installs another.
USAGE
  exit 1
}

# ---------- argument parsing ----------

COMMAND=""
TARGET=""
CLUSTER=""
WALLET_OVERRIDE=""
RPC_OVERRIDE=""
DEV_TEARDOWN=false
CHECK=false
E2E=false
TEST_MODE="${PA_TEST_MODE:-real}"
SPEC_FILES=()
GIVEN_FLAGS=()

# What each command takes: its flags, and "target" for the [target] argument
# (anchor-test takes spec files in its place). Anything else given to it is
# refused.
CLUSTER_FLAGS="--cluster --wallet --url"
declare -A COMMAND_FLAGS=(
  [deploy]="target ${CLUSTER_FLAGS} --dev-teardown"
  [upgrade]="target ${CLUSTER_FLAGS} --dev-teardown"
  [idl-publish]="target ${CLUSTER_FLAGS}"
  [init]="$CLUSTER_FLAGS"
  [set-kind-tree-root]="$CLUSTER_FLAGS"
  [deny-logic-refs]="$CLUSTER_FLAGS"
  [close-uploads]="$CLUSTER_FLAGS"
  [migrate-state]="$CLUSTER_FLAGS"
  [pause]="$CLUSTER_FLAGS"
  [unpause]="$CLUSTER_FLAGS"
  [status]="$CLUSTER_FLAGS"
  [balance]="$CLUSTER_FLAGS"
  [anchor-test]="${CLUSTER_FLAGS} --mode"
  [verify-build]="$CLUSTER_FLAGS"
  [anchor-build]=""
  [release-build]=""
  [idl-write]=""
  [idl-check]=""
  [fmt]=""
  [clippy]=""
  [test]=""
  [upgrade-check]="--wallet"
  [harness-programs]="--check"
  [harness-lint]=""
  [harness-test]="--e2e"
  [fixture-gen-lint]=""
  [fixture-gen-test]=""
  [validator]=""
  [refresh-devnet-programs]="--url"
  [validator-deploy]="--mode"
  [lock-check]=""
)

# True when COMMAND takes <flag> (or "target").
takes() {
  [[ " ${COMMAND_FLAGS[$COMMAND]} " == *" $1 "* ]]
}

while [[ $# -gt 0 ]]; do
  [[ "$1" != --* ]] || GIVEN_FLAGS+=("$1")
  case "$1" in
    --cluster)
      [[ $# -ge 2 ]] || { echo "❌ --cluster requires a value" >&2; exit 1; }
      CLUSTER="$2"
      shift 2
      ;;
    --wallet)
      [[ $# -ge 2 ]] || { echo "❌ --wallet requires a value" >&2; exit 1; }
      WALLET_OVERRIDE="$2"
      shift 2
      ;;
    --url)
      [[ $# -ge 2 ]] || { echo "❌ --url requires a value" >&2; exit 1; }
      RPC_OVERRIDE="$2"
      shift 2
      ;;
    --dev-teardown)
      DEV_TEARDOWN=true
      shift
      ;;
    --check)
      CHECK=true
      shift
      ;;
    --e2e)
      E2E=true
      shift
      ;;
    --mode)
      [[ $# -ge 2 ]] || { echo "❌ --mode requires a value" >&2; exit 1; }
      TEST_MODE="$2"
      shift 2
      ;;
    --*)
      echo "❌ Unknown flag: $1" >&2
      usage
      ;;
    *)
      if [[ -z "$COMMAND" ]]; then
        COMMAND="$1"
      elif [[ "$COMMAND" == "anchor-test" ]]; then
        SPEC_FILES+=("$1")
      elif [[ -z "$TARGET" ]]; then
        TARGET="$1"
      else
        echo "❌ Unexpected argument: $1" >&2
        usage
      fi
      shift
      ;;
  esac
done

[[ -n "$COMMAND" ]] || usage
if [[ ! -v COMMAND_FLAGS[$COMMAND] ]]; then
  echo "❌ Unknown command: ${COMMAND}" >&2
  usage
fi
for flag in "${GIVEN_FLAGS[@]}"; do
  if ! takes "$flag"; then
    echo "❌ ${COMMAND} takes no ${flag}" >&2
    exit 1
  fi
done
if [[ -n "$TARGET" ]] && ! takes target; then
  echo "❌ ${COMMAND} takes no target (got '${TARGET}')" >&2
  exit 1
fi
# --wallet and --url name the cluster's signer and endpoint: a command whose
# cluster is optional takes them only with one.
if takes --cluster && [[ -z "$CLUSTER" && ( -n "$WALLET_OVERRIDE" || -n "$RPC_OVERRIDE" ) ]]; then
  echo "❌ ${COMMAND} takes --wallet and --url only with --cluster" >&2
  exit 1
fi
# PA_TEST_MODE is read only by the commands that take --mode.
if takes --mode; then
  validate_test_mode "$TEST_MODE"
fi

# ---------- cluster resolution ----------

RPC_URL=""
EXPLORER_QS=""
PRINT_EXPLORER=false
ALLOW_DEV_TEARDOWN=false
WALLET=""

resolve_cluster() {
  local default_wallet=""
  case "$CLUSTER" in
    localnet)
      # validator-deploy.sh's defaults for the local test validator
      RPC_URL="$CLUSTER_URL"
      default_wallet="$ANCHOR_WALLET_PATH"
      ALLOW_DEV_TEARDOWN=true
      ;;
    devnet)
      RPC_URL="${DEVNET_RPC_URL:-}"
      EXPLORER_QS="?cluster=devnet"
      PRINT_EXPLORER=true
      default_wallet="${PROJECT_DIR}/scripts/devnet-wallet.json"
      ;;
    mainnet)
      RPC_URL="${MAINNET_RPC_URL:-}"
      PRINT_EXPLORER=true
      ;;
    "")
      echo "❌ Missing --cluster <localnet|devnet|mainnet>" >&2
      exit 1
      ;;
    *)
      echo "❌ Unknown cluster: ${CLUSTER} (expected localnet, devnet, or mainnet)" >&2
      exit 1
      ;;
  esac

  if [[ -n "$RPC_OVERRIDE" ]]; then
    RPC_URL="$RPC_OVERRIDE"
  fi
  # A cluster operation goes through the operator's RPC provider, never the
  # rate-limited public endpoint.
  if [[ -z "$RPC_URL" ]]; then
    echo "❌ No RPC endpoint for ${CLUSTER}: pass --url <rpc> or set ${CLUSTER^^}_RPC_URL." >&2
    exit 1
  fi

  WALLET="${WALLET_OVERRIDE:-$default_wallet}"
  if [[ -z "$WALLET" ]]; then
    echo "❌ No default wallet for cluster '${CLUSTER}' — pass --wallet <path>" >&2
    exit 1
  fi
  if [[ ! -f "$WALLET" ]]; then
    echo "❌ Wallet not found: ${WALLET}" >&2
    echo "   Nothing is auto-generated. Provide an existing, funded keypair" >&2
    echo "   (or pass a different one with --wallet)." >&2
    exit 1
  fi
}

# ---------- helpers ----------

get_wallet_pubkey() {
  solana-keygen pubkey "$WALLET"
}

get_balance() {
  # Returns numeric SOL balance (e.g. "3.5")
  solana balance --keypair "$WALLET" --url "$RPC_URL" --output json | jq -r '.lamports / 1e9'
}

# The account at <address> as the RPC's getAccountInfo gives it (JSON), or
# "null" when no account exists there; a failed request exits. Callers test
# its status explicitly: it runs in conditions, where set -e does not apply.
account_info() {
  local address="$1" request response
  request="$(jq -cn --arg address "$address" \
    '{jsonrpc: "2.0", id: 1, method: "getAccountInfo", params: [$address, {encoding: "base64", commitment: "confirmed"}]}')"
  if ! response="$(curl -fsS "$RPC_URL" -H 'Content-Type: application/json' -d "$request")"; then
    echo "❌ getAccountInfo ${address} failed" >&2
    exit 1
  fi
  if ! jq -e 'has("result")' <<<"$response" >/dev/null; then
    echo "❌ getAccountInfo ${address} failed: ${response}" >&2
    exit 1
  fi
  jq -c '.result.value' <<<"$response"
}

ensure_balance() {
  local min_sol="$1"
  local balance
  balance="$(get_balance)"

  if awk "BEGIN{exit ($balance >= $min_sol) ? 0 : 1}"; then
    echo "Balance: ${balance} SOL (need ${min_sol})"
    return 0
  fi

  echo "❌ Insufficient balance: ${balance} SOL (need ${min_sol})"
  echo "Wallet: $(get_wallet_pubkey)"
  echo "Transfer SOL to this wallet before proceeding."
  exit 1
}

# True when <program_id> is a program on the cluster, false when no account
# exists there; an account there that is no program, or a failed read, exits.
is_deployed() {
  local program_id="$1" info
  info="$(account_info "$program_id")" || exit 1
  if [[ "$info" == null ]]; then
    return 1
  fi
  if jq -e '.executable' <<<"$info" >/dev/null; then
    return 0
  fi
  echo "❌ ${program_id} on ${CLUSTER} is an account but no program" >&2
  exit 1
}

# Exit unless program <pid> (called <label> in the message) is deployed on
# the cluster; with <deploy-args>, name the dev.sh command that deploys it.
require_deployed() {
  local pid="$1" label="$2" deploy_args="${3:-}"
  if ! is_deployed "$pid"; then
    echo "❌ ${label} (${pid}) is not deployed on ${CLUSTER}"
    if [[ -n "$deploy_args" ]]; then
      echo "Run: ./scripts/dev.sh ${deploy_args} --cluster ${CLUSTER}"
    fi
    exit 1
  fi
}

print_explorer_link() {
  local address="$1"
  if [[ "$PRINT_EXPLORER" == "true" ]]; then
    echo "  https://explorer.solana.com/address/${address}${EXPLORER_QS}"
  fi
}

# An upgrade writes the new binary over the existing program-data account,
# which must be at least as large. `solana program deploy` extends it by the
# exact shortfall, but the upgradeable loader rejects ExtendProgram below
# 10240 bytes ("ExtendProgram requires a minimum of 10240 additional bytes or
# to extend to maximum size"), so a small growth fails the deploy. Extend by
# the shortfall, raised to that minimum, before deploying.
extend_program_data_if_needed() {
  local name="$1"
  local program_id="$2"
  is_deployed "$program_id" || return 0
  local current_len new_len shortfall
  current_len="$(solana program show "$program_id" --url "$RPC_URL" --output json | jq -r '.dataLen')"
  [[ "$current_len" =~ ^[0-9]+$ ]] || { echo "❌ Could not read the data length of ${program_id}" >&2; exit 1; }
  new_len="$(stat -c %s "target/deploy/${name}.so")"
  (( new_len > current_len )) || return 0
  shortfall=$(( new_len - current_len ))
  local min_extend=10240
  (( shortfall < min_extend )) && shortfall=$min_extend
  echo "Extending ${name} program data by ${shortfall} bytes (${current_len} on chain, ${new_len} needed)..."
  solana program extend "$program_id" "$shortfall" --keypair "$WALLET" --url "$RPC_URL"
}

# Deploy <name>'s binary with --program-id <program-id-arg>: its address for a
# program already there, its keypair to create it (program_id_args).
deploy_one() {
  local name="$1" program_id_arg="$2"
  local program_id
  program_id="$(get_program_id "$name")"

  extend_program_data_if_needed "$name" "$program_id"
  echo "Deploying ${name} (${program_id})..."
  if ! solana program deploy \
    "target/deploy/${name}.so" \
    --keypair "$WALLET" \
    --program-id "$program_id_arg" \
    --url "$RPC_URL" 2>&1; then
    echo ""
    echo "❌ Deploy failed for ${name}."
    echo "If the program was previously closed, the address is permanently burned:"
    echo "generate a new keypair outside the repository, set its address in"
    echo "env/${CLUSTER}.env and its path in env/${CLUSTER}.keys.env, then deploy again."
    exit 1
  fi
  echo "  ✅ ${name} deployed: ${program_id}"
  print_explorer_link "$program_id"
}

# Upgrade <name> in place along the path its upgrade authority leaves. The
# protocol adapter owns its upgrades once initialized: its upgrade authority
# becomes its own PDA, and only its owner-only `upgrade` replaces its code,
# as pa-evm's UUPS contract authorizes its own upgrades. It upgrades through
# itself when the authority is that PDA, and through the loader while the
# wallet still holds it (before `initialize` hands it over); every other
# program never owns its upgrades and upgrades through the loader.
upgrade_one() {
  local name="$1" path
  if [[ "$name" != protocol_adapter ]]; then
    deploy_one "$name" "$(get_program_id "$name")"
    return
  fi
  path="$(run_ts scripts/upgrade-program.ts path "$name")"
  case "$path" in
    loader) deploy_one "$name" "$(get_program_id "$name")" ;;
    program) upgrade_through_program "$name" ;;
    *)
      echo "❌ upgrade-program.ts printed '${path}' as ${name}'s upgrade path" >&2
      exit 1
      ;;
  esac
}

# The owner writes the new code to a loader buffer and calls the program's
# `upgrade` with it, which hands the buffer to the program's upgrade
# authority PDA and upgrades.
upgrade_through_program() {
  local name="$1" program_id output buffer
  program_id="$(get_program_id "$name")"
  # Before anything is paid for: a build whose verifier is missing or paused
  # settles nothing.
  run_ts scripts/upgrade-program.ts check-verifier "$name"
  extend_program_data_if_needed "$name" "$program_id"
  echo "Writing ${name}'s code to a buffer..."
  output="$(solana program write-buffer "target/deploy/${name}.so" --keypair "$WALLET" --url "$RPC_URL" --output json)"
  echo "$output"
  buffer="$(jq -r '.buffer // empty' <<<"$output")"
  if [[ -z "$buffer" ]]; then
    echo "❌ solana program write-buffer printed no buffer address" >&2
    exit 1
  fi
  if ! run_ts scripts/upgrade-program.ts upgrade "$name" "$buffer"; then
    echo "❌ The upgrade of ${name} failed. Buffer ${buffer} still holds its rent, under the wallet's authority:" >&2
    echo "   reclaim it with: solana program close ${buffer} --keypair ${WALLET} --url <rpc>" >&2
    exit 1
  fi
  echo "  ✅ ${name} upgraded: ${program_id}"
  print_explorer_link "$program_id"
}

# Build what deploy/upgrade ships, into target/deploy/: by default the
# production IDLs and types the TS scripts import, then each target's
# deterministic build at this cluster's addresses and build configuration,
# the binary verify-build and a remote verification reproduce. The build runs
# here, immediately before shipping, so the binary shipped is never whatever
# another build (a development, mock-selector or other cluster's build) last
# left in target/deploy/.
build_for_deploy() {
  if [[ "$DEV_TEARDOWN" == "true" ]]; then
    if [[ "$ALLOW_DEV_TEARDOWN" != "true" ]]; then
      echo "❌ --dev-teardown is refused on ${CLUSTER}: close_markers_batch deletes" >&2
      echo "   nullifier markers (replay protection) and never exists on a live" >&2
      echo "   cluster." >&2
      exit 1
    fi
    build_programs_dev
    return 0
  fi

  local t
  build_release_idls
  for t in $(resolve_targets "$TARGET"); do
    deterministic_build "${PROGRAM_BY_TARGET[$t]}"
    assert_release_idl_lacks_dev_only "${PROGRAM_BY_TARGET[$t]}"
  done
}

# The path of <name>'s keypair, from the uncommitted env/<cluster>.keys.env
# (<NAME>_PROGRAM_KEYPAIR=<path>). It must be the keypair of the address
# env/<cluster>.env gives the program: the binary has that address compiled
# in, and every PDA derivation depends on it.
program_keypair() {
  local name="$1" keys var path address actual
  keys="${PROJECT_DIR}/env/${CLUSTER}.keys.env"
  var="$(program_keypair_var "$name")"
  if [[ -f "$keys" ]]; then
    path="$(source "$keys"; echo "${!var:-}")"
  fi
  address="$(get_program_id "$name")"
  if [[ -z "${path:-}" ]]; then
    echo "❌ ${name} is not deployed at ${address}; creating it takes its keypair." >&2
    echo "   Name the keypair's path in ${keys}: ${var}=<path>" >&2
    exit 1
  fi
  if [[ ! -f "$path" ]]; then
    echo "❌ ${var} names ${path}, which does not exist." >&2
    exit 1
  fi
  actual="$(solana-keygen pubkey "$path")"
  if [[ "$actual" != "$address" ]]; then
    echo "❌ ${path} is the keypair of ${actual}, but env/${CLUSTER}.env gives ${name} the address ${address}." >&2
    exit 1
  fi
  echo "$path"
}

# The --program-id each of <targets> deploys with, resolved before building:
# its address when it is already deployed (a redeploy), else its keypair,
# since creating a program at an address takes the address's keypair.
declare -A PROGRAM_ID_ARG
program_id_args() {
  local t name address
  for t in $1; do
    name="${PROGRAM_BY_TARGET[$t]}"
    address="$(get_program_id "$name")"
    if is_deployed "$address"; then
      PROGRAM_ID_ARG[$name]="$address"
    else
      PROGRAM_ID_ARG[$name]="$(program_keypair "$name")"
    fi
  done
}

require_init_params() {
  if [[ -z "${PA_OWNER:-}" ]]; then
    echo "❌ Missing PA_OWNER: initialize sets the adapter's owner, and there is no safe default." >&2
    exit 1
  fi
}

# Resolve target list from user argument to space-separated target names.
resolve_targets() {
  local target="${1:-all}"
  if [[ "$target" == "all" ]]; then
    echo "${PROGRAM_TARGETS[*]}"
  elif [[ -n "${PROGRAM_BY_TARGET[$target]+set}" ]]; then
    echo "$target"
  else
    echo "❌ Unknown target: ${target}" >&2
    echo "Valid targets: ${PROGRAM_TARGETS[*]}, all" >&2
    exit 1
  fi
}

# Minimum SOL needed to deploy the given targets (PROGRAM_TABLE's sol column).
estimate_balance_needed() {
  local targets="$1"
  local t total=0
  for t in $targets; do
    total=$(awk "BEGIN{print $total + ${PROGRAM_DEPLOY_SOL[$t]}}")
  done
  echo "$total"
}

run_ts() {
  local script="$1"
  shift
  ANCHOR_PROVIDER_URL="$RPC_URL" \
  ANCHOR_WALLET="$WALLET" \
    npx ts-node -P tsconfig.json "$script" "$@"
}

init_pa() {
  echo "Initializing PA (idempotent)..."
  run_ts scripts/init-pa.ts
}

# ---------- commands ----------

cmd_deploy() {
  local targets
  targets="$(resolve_targets "$TARGET")"

  require_cmd anchor
  ensure_node_modules
  require_cmd npx

  if [[ " $targets " == *" pa "* ]]; then
    require_init_params
  fi

  program_id_args "$targets"
  ensure_balance "$(estimate_balance_needed "$targets")"
  build_for_deploy

  local name
  for t in $targets; do
    name="${PROGRAM_BY_TARGET[$t]}"
    deploy_one "$name" "${PROGRAM_ID_ARG[$name]}"
  done

  # `initialize` hands each self-upgrading program's upgrade authority to the
  # program, and only the upgrade authority writes the program's canonical
  # metadata accounts. On devnet and mainnet the IDLs are published first, and
  # initialization waits until the deployer has written the adapter's security
  # metadata, by hand (docs/OPERATIONS.md).
  if [[ "$CLUSTER" == "localnet" ]]; then
    if [[ " $targets " == *" pa "* ]]; then
      init_pa
    fi
  else
    cmd_idl_publish
    if [[ " $targets " == *" pa "* ]]; then
      echo "Next, by hand: write the adapter's security metadata, then run init" \
        "(docs/OPERATIONS.md, Deploy and initialize)."
    fi
  fi

  echo ""
  echo "✅ Deploy complete (${CLUSTER})"
  for t in $targets; do
    echo "  ${t}: $(get_program_id "${PROGRAM_BY_TARGET[$t]}")"
  done
}

cmd_upgrade() {
  local targets
  targets="$(resolve_targets "$TARGET")"

  require_cmd anchor
  ensure_node_modules

  # Verify target programs are already deployed
  for t in $targets; do
    local pid
    pid="$(get_program_id "${PROGRAM_BY_TARGET[$t]}")"
    if ! is_deployed "$pid"; then
      echo "❌ ${t} (${pid}) is not deployed — use 'deploy' for first-time deployment"
      exit 1
    fi
  done

  build_for_deploy

  for t in $targets; do
    upgrade_one "${PROGRAM_BY_TARGET[$t]}"
  done

  echo ""
  echo "✅ Upgrade complete (${CLUSTER})"
  for t in $targets; do
    echo "  ${t}: $(get_program_id "${PROGRAM_BY_TARGET[$t]}")"
  done
}

# The adapter operations below run a TS script against the deployed PA, which
# compiles against the node modules and the production IDLs and types.
prepare_pa_script() {
  require_cmd npx
  local pid
  pid="$(get_program_id "protocol_adapter")"
  require_deployed "$pid" "PA" "deploy pa"
  ensure_node_modules
  build_release_idls
}

cmd_init() {
  require_init_params
  prepare_pa_script
  init_pa
}

cmd_set_kind_tree_root() {
  prepare_pa_script
  run_ts scripts/set-kind-tree-root.ts
}

cmd_deny_logic_refs() {
  prepare_pa_script
  run_ts scripts/deny-logic-refs.ts
}

cmd_close_uploads() {
  prepare_pa_script
  run_ts scripts/close-uploads.ts
}

cmd_migrate_state() {
  prepare_pa_script
  run_ts scripts/migrate-state.ts
}

cmd_pause() {
  prepare_pa_script
  run_ts scripts/pause-pa.ts pause
}

cmd_unpause() {
  prepare_pa_script
  run_ts scripts/pause-pa.ts unpause
}

cmd_status() {
  echo "=== Status (${CLUSTER}) ==="
  echo ""

  local pubkey balance
  pubkey="$(get_wallet_pubkey)"
  balance="$(get_balance)"
  echo "Wallet: ${pubkey}"
  echo "Balance: ${balance} SOL"
  print_explorer_link "$pubkey"
  echo ""

  for t in "${PROGRAM_TARGETS[@]}"; do
    local name="${PROGRAM_BY_TARGET[$t]}"
    local pid
    pid="$(get_program_id "$name")"
    if is_deployed "$pid"; then
      echo "${t} (${name}): ✅ deployed — ${pid}"
    else
      echo "${t} (${name}): not deployed — ${pid}"
    fi
    print_explorer_link "$pid"
  done
  echo ""

  # PAState PDA
  local pa_pid pa_state_addr pa_state
  pa_pid="$(get_program_id "protocol_adapter")"
  pa_state_addr="$(solana find-program-derived-address "$pa_pid" string:pa_state --output json | jq -r '.address')"
  pa_state="$(account_info "$pa_state_addr")" || exit 1
  if [[ "$pa_state" == null ]]; then
    echo "PAState PDA: not initialized — ${pa_state_addr}"
  else
    echo "PAState PDA: ✅ initialized — ${pa_state_addr}"
  fi
}

cmd_balance() {
  echo "$(get_wallet_pubkey)  $(get_balance) SOL"
}

# solana-verify maps [workspace.metadata.cli] solana (Cargo.toml) to a build
# image through a table compiled into each release; 0.5.2 is the release whose
# table has the Solana version pinned there.
SOLANA_VERIFY_VERSION="0.5.2"

# The configuration env/<cluster>.env holds besides the program addresses,
# which the adapter compiles in: its RISC Zero verifier.
BUILD_CONFIG_VARS=(RISC_ZERO_VERIFIER_ROUTER RISC_ZERO_VERIFIER_SELECTOR)

# Deterministic build of program <name> at the loaded program addresses and
# build configuration, into target/deploy/<name>.so. solana-verify builds in a
# container from the repository alone, passing its trailing arguments to
# `cargo build`; the addresses and BUILD_CONFIG_VARS go in as cargo [env]
# configuration, which a remote verification repeats.
deterministic_build() {
  local library="$1" name var env_config=()
  # The container's cargo re-resolves a Cargo.lock its manifests disagree
  # with, which would build, and ship, an unreviewed dependency graph.
  ensure_lockfile_sync
  # A missing solana-verify fails the substitution ("command not found") and
  # the comparison both.
  if [[ "$(solana-verify --version)" != "solana-verify ${SOLANA_VERIFY_VERSION}" ]]; then
    echo "❌ The deterministic build needs solana-verify ${SOLANA_VERIFY_VERSION}. Install with:" >&2
    echo "   cargo install solana-verify --version ${SOLANA_VERIFY_VERSION} --locked" >&2
    exit 1
  fi
  for name in "${PROGRAM_NAMES[@]}"; do
    env_config+=(--config "env.$(program_id_var "$name")=\"$(get_program_id "$name")\"")
  done
  for var in "${BUILD_CONFIG_VARS[@]}"; do
    env_config+=(--config "env.${var}=\"${!var}\"")
  done
  checked_sbf_build solana-verify build --library-name "$library" --arch "$SBPF_ARCH" -- "${env_config[@]}"
}

# The programs the integration-test harness loads, as it ships them: the
# deterministic builds at the local addresses (env/localnet.env), so a
# consumer pinning the harness by tag runs exactly the program of that tag.
# Each entry is <program>, written as <program>.so, or, for a build with
# another verifier selector compiled in, <program>:<binary>:<selector>: the
# adapter for the mock verifier the harness's local runtime registers,
# beside the one for devnet's Groth16 verifier its e2e cases settle through.
HARNESS_PROGRAMS=(
  "protocol_adapter"
  "protocol_adapter:protocol_adapter_mock.so:${MOCK_SELECTOR}"
  "mock_verifier"
  "test_forwarder"
  "block_time_forwarder"
)
HARNESS_DIR="${PROJECT_DIR}/../crates/integration-test"
HARNESS_PROGRAMS_DIR="${HARNESS_DIR}/programs"
FIXTURE_GEN_DIR="${PROJECT_DIR}/tools/fixture-gen"

# Build the harness programs deterministically and write them to
# HARNESS_PROGRAMS_DIR; with --check, fail instead when a committed binary is
# not, byte for byte, the fresh build.
cmd_harness_programs() {
  local entry name binary selector built committed failed=0
  for entry in "${HARNESS_PROGRAMS[@]}"; do
    IFS=: read -r name binary selector <<<"$entry"
    binary="${binary:-${name}.so}"
    RISC_ZERO_VERIFIER_SELECTOR="${selector:-$RISC_ZERO_VERIFIER_SELECTOR}" deterministic_build "$name"
    built="target/deploy/${name}.so"
    committed="${HARNESS_PROGRAMS_DIR}/${binary}"
    if [[ "$CHECK" == "true" ]]; then
      if [[ ! -f "$committed" ]]; then
        echo "❌ ${committed} is missing; write it with ./scripts/dev.sh harness-programs." >&2
        failed=1
      elif cmp -s "$built" "$committed"; then
        echo "✅ ${binary}: the committed binary is the deterministic build"
      else
        echo "❌ ${binary}: the committed binary is not the deterministic build; rewrite it with ./scripts/dev.sh harness-programs." >&2
        failed=1
      fi
    else
      mkdir -p "$HARNESS_PROGRAMS_DIR"
      cp "$built" "$committed"
      echo "Wrote ${committed} ($(solana-verify get-executable-hash "$committed"))"
    fi
  done
  return "$failed"
}

# The production IDLs as committed, by program: the PA's, the file the release
# tags hold and the clients and the indexer copy from them, and the test
# forwarder's, which the integration-test harness generates its bindings from.
# `anchor idl build -o` writes the IDL alone to its destination, leaving
# target/idl and target/types as they were.
declare -A COMMITTED_IDLS=(
  [protocol_adapter]="idl/protocol_adapter.json"
  [test_forwarder]="${HARNESS_DIR}/idls/test_forwarder.json"
)

cmd_idl_write() {
  local program
  for program in "${!COMMITTED_IDLS[@]}"; do
    anchor idl build -p "$program" -o "${COMMITTED_IDLS[$program]}"
    echo "Wrote ${COMMITTED_IDLS[$program]}"
  done
}

# Fail when a committed IDL is not, byte for byte, a fresh production build's.
cmd_idl_check() {
  local fresh program failed=0
  fresh="$(mktemp --suffix .json)"
  trap "rm -f '${fresh}'" EXIT
  for program in "${!COMMITTED_IDLS[@]}"; do
    anchor idl build -p "$program" -o "$fresh"
    if cmp "$fresh" "${COMMITTED_IDLS[$program]}"; then
      echo "✅ ${COMMITTED_IDLS[$program]} is the release IDL"
    else
      echo "❌ ${COMMITTED_IDLS[$program]} differs from the release IDL: run ./scripts/dev.sh idl-write" >&2
      failed=1
    fi
  done
  return "$failed"
}

# Deterministic (verifiable) build of the PA via solana-verify's pinned
# Docker image; with a cluster, also compares against the deployed program's
# hash. deploy and upgrade ship this same build, made at their cluster's
# addresses and build configuration.
cmd_verify_build() {
  deterministic_build protocol_adapter

  local built
  built="$(solana-verify get-executable-hash target/deploy/protocol_adapter.so)"
  echo "Built executable hash: ${built}"

  if [[ -n "$CLUSTER" ]]; then
    require_deployed_pa_is "$built"
  fi
}

# Require the PA deployed on CLUSTER to have executable hash <hash>. It is
# read at the commitment deploy and upgrade confirm at: solana-verify's
# get-program-hash reads finalized state, which still holds the previous
# program for about 32 slots after an upgrade.
require_deployed_pa_is() {
  local expected="$1" pid dump="target/verify/protocol_adapter.deployed.so" deployed
  pid="$(get_program_id "protocol_adapter")"
  mkdir -p target/verify
  solana program dump --commitment confirmed -u "$RPC_URL" "$pid" "$dump"
  deployed="$(solana-verify get-executable-hash "$dump")"
  echo "Deployed program hash: ${deployed} (${pid}, ${CLUSTER})"
  if [[ "$deployed" != "$expected" ]]; then
    echo "❌ Deployed program does NOT match the deterministic build (${expected})." >&2
    echo "   Ship it with: ./scripts/dev.sh upgrade pa --cluster ${CLUSTER}" >&2
    exit 1
  fi
  echo "✅ Deployed program matches the deterministic build."
}

# The check, which CI runs, that upgrade ships the deterministic build and
# nothing else, through the path a live adapter takes. On a fresh local
# validator the harness's deterministic build of the PA, which
# harness-programs --check holds to the source, is initialized (so its
# upgrade authority is its own PDA and upgrade goes through its `upgrade`),
# then upgraded. upgrade-program.ts requires the program to run the buffer's
# code after the upgrade, and this check requires it to run the harness's
# build, so the buffer the upgrade shipped is that build.
cmd_upgrade_check() {
  local harness_pa="${HARNESS_PROGRAMS_DIR}/protocol_adapter.so" expected
  expected="$(solana-verify get-executable-hash "$harness_pa")"
  trap 'stop_validator' EXIT INT TERM
  start_validator --upgradeable-program "$(get_program_id protocol_adapter)" "$harness_pa" "$WALLET"
  PA_OWNER="$(solana-keygen pubkey "$WALLET")"
  export PA_OWNER
  prepare_pa_script
  init_pa
  TARGET=pa
  cmd_upgrade
  require_deployed_pa_is "$expected"
}

# Publish each target program's production IDL on chain as the program's
# canonical Program Metadata "idl" account (derived from the program ID), so
# explorers and generic Anchor clients decode the program's instructions,
# accounts, and events straight from the cluster. Builds the production IDLs
# first — the build self-checks that the dev-only instructions are absent, so
# a dev IDL cannot be published by accident. The program's upgrade authority
# alone writes the account (client/programMetadata.ts), so this runs only
# before `initialize`.
cmd_idl_publish() {
  require_cmd npx
  ensure_node_modules

  local targets t
  targets="$(resolve_targets "$TARGET")"
  for t in $targets; do
    require_deployed "$(get_program_id "${PROGRAM_BY_TARGET[$t]}")" "$t" "deploy ${t}"
  done

  build_release_idls

  for t in $targets; do
    assert_release_idl_lacks_dev_only "${PROGRAM_BY_TARGET[$t]}"
    publish_idl "${PROGRAM_BY_TARGET[$t]}"
  done
}

# Publish <name>'s production IDL, built by build_release_idls, as the
# program's canonical Program Metadata IDL account, and check the cluster
# serves exactly that file.
publish_idl() {
  local name="$1" idl_path
  idl_path="target/idl/${name}.json"
  run_ts scripts/publish-idl.ts "$idl_path"
}

cmd_anchor_test() {
  require_cmd yarn
  require_cmd node

  ensure_balance 2

  # Verify the cluster programs are deployed
  local pids=() t pid
  for t in "${PROGRAM_TARGETS[@]}"; do
    pid="$(get_program_id "${PROGRAM_BY_TARGET[$t]}")"
    require_deployed "$pid" "$t" "deploy"
    pids+=("$pid")
  done

  ensure_node_modules
  build_dev_idls

  # The wallet must own none of the programs under test: their owner is their
  # upgrade authority, and a spec signing as the owner could pause the
  # deployment, replace its kind tree root, or renounce the authority for good.
  # A local validator's deployment is disposable and owned by the local wallet.
  if [[ "$CLUSTER" != "localnet" ]]; then
    run_ts scripts/cluster-test-guard.ts "${pids[@]}"
  fi

  # The run proves its own fixture set for the deployment: under a salt no
  # earlier run used, so nothing in it was settled before, and against the
  # kind tree whose root the deployment stores. Each fixture is proven when a
  # test first loads it (tests/utils/fixtures.ts), so the run stops at the
  # first failure and proves only what its tests use.
  if [[ -z "${PA_KIND_TREE:-}" || ! -f "$PA_KIND_TREE" ]]; then
    echo "❌ Set PA_KIND_TREE to the kind tree (JSON, as fixture-gen reads it) whose root the deployment stores;" >&2
    echo "   the run proves its fixtures against it." >&2
    exit 1
  fi
  # PA_FIXTURE_SALT continues an interrupted run's set, whose fixtures were
  # proven but not settled; a fixture it already settled fails loudly as
  # settled.
  local salt fixture_dir
  salt="${PA_FIXTURE_SALT:-${CLUSTER}-$(date -u +%Y%m%dT%H%M%SZ)}"
  fixture_dir="${PROJECT_DIR}/.cache/cluster-fixtures/${salt}"
  mkdir -p "$fixture_dir"
  echo "The run's fixtures (salt ${salt}) are proven into ${fixture_dir} as tests need them"
  # Every spec file loads the suite harness, which reads the primary fixture
  # for the deployment's proof selector before any test runs.
  if [[ ! -f "${fixture_dir}/batch_groth16.json" ]]; then
    "${SCRIPT_DIR}/regen-fixtures.sh" real --out "$fixture_dir" --salt "$salt" --kind-tree "$PA_KIND_TREE" \
      --only batch_groth16.json
  fi

  # The suite's files that build on whatever state they find, or the ones
  # given, each in its own mocha process against the deployment, without the
  # tests tagged @localnet: those need the owner, change a deployment
  # setting, or call a program deployed only on a local validator.
  local specs=()
  if [[ ${#SPEC_FILES[@]} -gt 0 ]]; then
    specs=("${SPEC_FILES[@]}")
  else
    mapfile -t specs < <(history_spec_files)
  fi

  # No per-test timeout (-t 0): a test that first loads a fixture proves it,
  # for as long as proving takes, and a timeout would abandon a test that
  # goes on settling in the background. The RPC calls and confirmations the
  # tests wait on carry their own timeouts.
  echo "Running cluster integration tests (${CLUSTER}): ${specs[*]}"
  local spec
  for spec in "${specs[@]}"; do
    echo "==> ${spec}"
    ANCHOR_PROVIDER_URL="$RPC_URL" \
    ANCHOR_WALLET="$WALLET" \
    PA_TEST_MODE=real \
    PA_FIXTURE_DIR="$fixture_dir" \
    PA_FIXTURE_SALT="$salt" \
    PA_KIND_TREE="$PA_KIND_TREE" \
      yarn run ts-mocha --type-check --exit -p ./tsconfig.json -t 0 --grep @localnet --invert "$spec"
  done

  echo ""
  echo "✅ Cluster tests passed (${CLUSTER})"
}

# The workspace pass unifies features, so a program another one depends on
# (with `no-entrypoint`) is linted there only without its entrypoint. Each
# program is therefore also linted on its own: as built (its entrypoint), with
# its dev features when it has them (their gated code compiles only with
# them), and with `cpi`, the feature another program depends on it with to
# call it.
cmd_clippy() {
  load_workspace_programs
  check_program_ids_not_in_tree
  cargo clippy --workspace --all-targets -- -D warnings
  local name package
  for name in "${PROGRAM_NAMES[@]}"; do
    package="${PROGRAM_PACKAGE[$name]}"
    cargo clippy -p "$package" --all-targets -- -D warnings
    if [[ "${PROGRAM_DEV_FEATURES[$name]}" != "-" ]]; then
      cargo clippy -p "$package" --features "${PROGRAM_DEV_FEATURES[$name]}" --all-targets -- -D warnings
    fi
    cargo clippy -p "$package" --features cpi --all-targets -- -D warnings
  done
}

# ---------- dispatch ----------

cd "$PROJECT_DIR"
load_program_ids "${CLUSTER:-localnet}"

case "$COMMAND" in
  anchor-build)
    require_cmd anchor
    build_programs_dev noidl
    ;;
  release-build)
    require_cmd anchor
    require_cmd node
    build_programs_release
    ;;
  idl-write)
    require_cmd anchor
    cmd_idl_write
    ;;
  idl-check)
    require_cmd anchor
    cmd_idl_check
    ;;
  fmt)
    require_cmd cargo
    cargo fmt --all -- --check
    ensure_node_modules
    yarn run lint
    ;;
  clippy)
    require_cmd cargo
    require_cmd node
    cmd_clippy
    ;;
  test)
    require_cmd cargo
    cargo test --workspace
    cargo test -p protocol-adapter --features idl-build --test event_signature
    cargo test -p protocol-adapter --features idl-build --test idl_seeds
    ;;
  verify-build)
    if [[ -n "$CLUSTER" ]]; then
      require_cmd solana
      require_cmd solana-keygen
      resolve_cluster
    fi
    cmd_verify_build
    ;;
  upgrade-check)
    # It upgrades on a local validator it starts.
    CLUSTER=localnet
    require_cmd solana-test-validator
    require_cmd solana
    require_cmd solana-keygen
    resolve_cluster
    cmd_upgrade_check
    ;;
  harness-programs)
    cmd_harness_programs
    ;;
  harness-lint)
    require_cmd cargo
    cargo fmt --manifest-path "${HARNESS_DIR}/Cargo.toml" -- --check
    cargo clippy --manifest-path "${HARNESS_DIR}/Cargo.toml" --all-targets --features e2e -- -D warnings
    ;;
  harness-test)
    require_cmd cargo
    if [[ "$E2E" == "true" ]]; then
      # The e2e cases (the harness reads E2E_RUNTIME, with DEVNET_RPC_URL for
      # devnet, refusing cluster; E2E_PROVER; and QUEUE_BASE_URL and
      # QUEUE_AUTH_TOKEN for the queue) one at a time, like
      # pa-evm's, in release mode, since risc0 proves far faster optimized.
      RUST_TEST_THREADS=1 cargo test --release --manifest-path "${HARNESS_DIR}/Cargo.toml" --features e2e e2e_test
    else
      cargo test --manifest-path "${HARNESS_DIR}/Cargo.toml"
      # The e2e environment's unit tests (its config), which prove nothing.
      cargo test --manifest-path "${HARNESS_DIR}/Cargo.toml" --features e2e --lib envs::e2e::
    fi
    ;;
  fixture-gen-lint)
    require_cmd cargo
    cargo fmt --manifest-path "${FIXTURE_GEN_DIR}/Cargo.toml" --all -- --check
    cargo clippy --manifest-path "${FIXTURE_GEN_DIR}/Cargo.toml" --all-targets -- -D warnings
    ;;
  fixture-gen-test)
    require_cmd cargo
    cargo test --manifest-path "${FIXTURE_GEN_DIR}/Cargo.toml"
    ;;
  lock-check)
    require_cmd cargo
    ensure_lockfile_sync
    echo "All Cargo.lock files are in sync."
    ;;
  refresh-devnet-programs)
    if [[ -z "$RPC_OVERRIDE" ]]; then
      echo "❌ refresh-devnet-programs reads devnet through --url <rpc>; there is no default endpoint." >&2
      exit 1
    fi
    require_cmd solana
    require_cmd jq
    refresh_devnet_programs "$RPC_OVERRIDE"
    ;;
  validator)
    require_cmd solana-test-validator
    # start_validator (validator-deploy.sh) preloads the devnet programs and
    # the synthetic verifier-entry account fixtures — a bare validator cannot
    # settle anything.
    require_cmd solana
    start_validator
    trap 'stop_validator' EXIT INT TERM
    echo "Validator running (pid ${VALIDATOR_PID}); log: ${VALIDATOR_LOG}"
    tail -f "$VALIDATOR_LOG"
    ;;
  validator-deploy)
    # Full local stack, kept running: build, start the validator
    # with every program loaded at genesis, then hold it up for external
    # clients (harnesses, manual testing). Ctrl-C tears the validator down.
    require_commands
    ensure_wallet
    ensure_lockfile_sync
    ensure_node_modules
    use_test_mode_selector "$TEST_MODE"
    build_programs_dev
    workspace_program_args
    start_validator "${WORKSPACE_PROGRAM_ARGS[@]}"
    trap 'stop_validator' EXIT INT TERM
    echo "Validator running with programs deployed (pid ${VALIDATOR_PID}); log: ${VALIDATOR_LOG}"
    tail -f "$VALIDATOR_LOG"
    ;;
  anchor-test)
    if [[ -z "$CLUSTER" ]]; then
      # Full deterministic local flow: build, then the spec files
      # (all, or the ones given) on one validator with the programs loaded at
      # genesis. Guard against Cargo.lock skew first.
      ensure_lockfile_sync
      PA_TEST_MODE="$TEST_MODE" exec "${SCRIPT_DIR}/anchor-test.sh" all "${SPEC_FILES[@]}"
    fi
    # With a cluster, the cluster-safe subset against the programs deployed
    # there, as `deploy` treats localnet: the validator already running (such
    # as the build `deploy --cluster localnet` shipped). It proves real
    # fixtures for the deployment.
    if [[ "$TEST_MODE" == "mock" ]]; then
      echo "❌ Mock mode (--mode mock or PA_TEST_MODE=mock) runs only in the full local flow, without --cluster: a run against a deployment proves real fixtures for it" >&2
      exit 1
    fi
    require_cmd solana
    require_cmd solana-keygen
    resolve_cluster
    cmd_anchor_test
    ;;
  deploy|upgrade|init|set-kind-tree-root|deny-logic-refs|close-uploads|migrate-state|pause|unpause|status|balance|idl-publish)
    require_cmd solana
    require_cmd solana-keygen
    resolve_cluster
    "cmd_${COMMAND//-/_}"
    ;;
esac
