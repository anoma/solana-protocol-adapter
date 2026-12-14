#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_DIR="$(cd "${PROJECT_DIR}/.." && pwd)"

resolve_project_workdir() {
  if [[ "$PROJECT_DIR" != *" "* ]]; then
    printf '%s' "$PROJECT_DIR"
    return
  fi

  # Some linker/toolchain paths break on spaces. Use a stable symlink with no spaces.
  local link_root="${TMPDIR:-/tmp}/solana-pa-nix"
  local link_path="${link_root}/solana-pa-prototype"
  mkdir -p "$link_root"
  ln -sfn "$PROJECT_DIR" "$link_path"
  printf '%s' "$link_path"
}

run_in_project() {
  local cmd="$1"
  local workdir
  workdir="$(resolve_project_workdir)"
  if [[ -n "${IN_NIX_SHELL:-}" ]]; then
    (cd "$workdir" && bash --noprofile --norc -c "$cmd")
  else
    nix --extra-experimental-features 'nix-command flakes' develop "$REPO_DIR" --command bash --noprofile --norc -c "cd '$workdir' && $cmd"
  fi
}

# Shared library: lockfile-sync checks (LOCK_FILES, ensure_lockfile_sync)
# and program build/registry functions. Sourcing has no side effects beyond
# variable defaults, so it is safe outside the Nix shell.
# shellcheck source=validator-deploy.sh
source "${SCRIPT_DIR}/validator-deploy.sh"

# Every command here builds or runs against the local addresses; cluster
# operations (dispatched to ops.sh) load their cluster's on top.
load_program_ids localnet

# Re-lock every present lockfile to its manifests' pins, so all of them pin the
# same commit once the manifests do. `cargo update --workspace` re-locks only
# the entries whose pin no longer matches; `cargo update -p` re-resolves other
# packages too, and can move one onto a version the rest of the graph does not
# build with (five8 accepts both five8_core 0.1 and 1.0; solana-keypair needs
# 1.0).
sync_lockfiles() {
  local lockfile manifest_rel
  for lockfile in "${LOCK_FILES[@]}"; do
    manifest_rel="${lockfile%Cargo.lock}Cargo.toml"
    if [[ ! -f "${PROJECT_DIR}/${manifest_rel}" ]]; then
      continue
    fi
    echo "==> ${lockfile}"
    run_in_project "cargo update --workspace --manifest-path '${manifest_rel}'"
  done
}

# These commands handled here take no arguments; ops.sh checks the arguments
# of its own.
case "${1:-}" in
  shell|clippy|lock-sync|ops-flags-test|lockfiles-test|update-deps|clean|coverage)
    if [[ $# -gt 1 ]]; then
      echo "❌ $1 takes no arguments (got: ${*:2})" >&2
      exit 1
    fi
    ;;
esac

case "${1:-}" in
  shell)
    if [[ -n "${IN_NIX_SHELL:-}" ]]; then
      cd "$PROJECT_DIR"
      exec bash
    fi

    cd "$REPO_DIR"
    exec nix --extra-experimental-features 'nix-command flakes' develop
    ;;

  gen-fixtures)
    shift
    run_in_project "./scripts/ops.sh lock-check && cargo run --release --manifest-path tools/fixture-gen/Cargo.toml -- $*"
    ;;

  regen-fixtures)
    # Regenerate the COMPLETE fixture set for one proof mode, sequentially.
    shift
    run_in_project "./scripts/ops.sh lock-check && ./scripts/regen-fixtures.sh $(printf '%q ' "$@")"
    ;;

  lock-sync)
    sync_lockfiles
    ;;

  ops-flags-test)
    # ops.sh refuses every flag a command does not take (no build, no network).
    run_in_project "./scripts/ops-flags-test.sh"
    ;;

  lockfiles-test)
    # The tooling refuses a stale yarn.lock or Cargo.lock and leaves it as is.
    run_in_project "./scripts/lockfiles-test.sh"
    ;;

  update-deps)
    run_in_project "rm -f yarn.lock && yarn install"
    ;;

  clean)
    run_in_project "rm -rf .validator-ledger .validator.log test-ledger"
    ;;

  clippy)
    run_in_project "./scripts/ops.sh clippy && ./scripts/ops.sh fixture-gen-lint && ./scripts/ops.sh harness-lint"
    ;;

  coverage)
    echo "Building test binaries..."
    BUILD_JSON=$(run_in_project "cargo test --workspace --no-run --message-format=json")
    BINS=$(echo "$BUILD_JSON" | jq -r 'select(.executable != null and .profile.test == true) | .executable')

    if [[ -z "$BINS" ]]; then
      echo "❌ No test binaries found"
      exit 1
    fi

    KCOV_DIR="/tmp/kcov-solana-pa"
    rm -rf "$KCOV_DIR"
    SRC_INCLUDE="$PROJECT_DIR/programs"

    for bin in $BINS; do
      echo "Tracing: $(basename "$bin")"
      nix --extra-experimental-features 'nix-command flakes' shell nixpkgs#kcov --command \
        kcov --include-path="$SRC_INCLUDE" "$KCOV_DIR" "$bin" 2>&1 | tail -1
    done

    # Find merged coverage (or single-binary coverage)
    COV_JSON=$(find "$KCOV_DIR" -name coverage.json -path "*/kcov-merged/*" -print -quit)
    if [[ -z "$COV_JSON" ]]; then
      COV_JSON=$(find "$KCOV_DIR" -name coverage.json -print -quit)
    fi

    if [[ -z "$COV_JSON" ]]; then
      echo "❌ No coverage data produced"
      exit 1
    fi

    python3 << PYEOF
import json

with open("$COV_JSON") as f:
    data = json.load(f)

files = data.get("files", [])
src_files = []
test_files = []
for fi in files:
    fname = fi.get("file", "")
    short = fname.split("/programs/")[-1]
    cov = int(fi.get("covered_lines", 0))
    tot = int(fi.get("total_lines", 0))
    pct = float(fi.get("percent_covered", "0"))
    entry = (short, cov, tot, pct)
    if "/tests/" in fname or "test" in short.split("/")[-1]:
        test_files.append(entry)
    else:
        src_files.append(entry)

src_files.sort(key=lambda r: r[3])

print()
print("Source file coverage (sorted by %, ascending):")
print("{:<55} {:>5} {:>5} {:>7}".format("File", "Cov", "Total", "Pct"))
print("-" * 75)
src_cov = src_tot = 0
for short, cov, tot, pct in src_files:
    src_cov += cov
    src_tot += tot
    print("{:<55} {:>5} {:>5} {:>6.1f}%".format(short, cov, tot, pct))
if src_tot > 0:
    print("-" * 75)
    print("{:<55} {:>5} {:>5} {:>6.1f}%".format("TOTAL (source)", src_cov, src_tot, src_cov/src_tot*100))

print()
print("Full HTML report: file://$KCOV_DIR/kcov-merged/index.html")
PYEOF
    ;;

  run)
    shift
    run_in_project "$*"
    ;;

  "")
    echo "Usage: $0 <command>"
    echo ""
    echo "Commands handled here:"
    echo "  shell        Enter the Nix development shell"
    echo "  clippy       ops.sh's clippy, fixture-gen-lint and harness-lint"
    echo "  gen-fixtures <shape> [options] OUT"
    echo "               Generate one fixture (gen-fixtures --help lists the shapes)"
    echo "  regen-fixtures <real|mock> [--out DIR] [--salt SALT] [--kind-tree PATH] [--only FILE]"
    echo "               Regenerate the complete fixture set for one proof mode, or one"
    echo "               fixture of it (sequential)"
    echo "  ops-flags-test Check that ops.sh takes exactly each command's flags"
    echo "  lockfiles-test Check that the tooling never rewrites yarn.lock or Cargo.lock"
    echo "  update-deps  Regenerate yarn.lock"
    echo "  coverage     Run unit tests with kcov and report line coverage"
    echo "  clean        Remove local validator/test artifacts"
    echo "  lock-sync    Re-lock every Cargo.lock to its manifests' pins"
    echo "  run <cmd>    Run an arbitrary command in the Nix dev shell"
    echo ""
    echo "Every other command is ops.sh's, run in the Nix dev shell:"
    echo ""
    exec "${SCRIPT_DIR}/ops.sh"
    ;;

  *)
    # Every other command is ops.sh's, which takes and checks its arguments.
    run_in_project "./scripts/ops.sh $(printf '%q ' "$@")"
    ;;
esac
