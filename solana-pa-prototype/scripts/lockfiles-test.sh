#!/usr/bin/env bash
# The tooling installs and builds exactly the committed lockfiles, and changes
# neither: given manifests a lockfile does not satisfy, it fails, names the
# fix, and leaves the lockfile byte-identical. yarn.lock: ensure_node_modules,
# on a copy, with yarn's registry unreachable. Cargo.lock: the deterministic
# build deploy and upgrade ship (verify-build), refused before it builds.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

# shellcheck source=validator-deploy.sh
source "${SCRIPT_DIR}/validator-deploy.sh"

scratch="$(mktemp -d)"
PA_MANIFEST="${PROJECT_DIR}/programs/solana-pa-prototype/Cargo.toml"
cp "$PA_MANIFEST" "${scratch}/Cargo.toml"
cp "${PROJECT_DIR}/Cargo.lock" "${scratch}/Cargo.lock"
restore() {
  cp "${scratch}/Cargo.toml" "$PA_MANIFEST"
  cp "${scratch}/Cargo.lock" "${PROJECT_DIR}/Cargo.lock"
  rm -rf "$scratch"
}
trap restore EXIT
# An interrupt exits, so the manifest and the lockfile are restored then too.
trap 'exit 130' INT TERM

failures=0
check() {
  local what="$1"
  shift
  if "$@"; then
    echo "ok   ${what}"
  else
    echo "FAIL ${what}" >&2
    failures=$((failures + 1))
  fi
}

# run <command...>: its exit status in `status`, its output in `out`, shown.
run() {
  if out="$("$@" 2>&1)"; then
    status=0
  else
    status=$?
  fi
  echo "$out" | sed 's/^/    /'
}

echo "== yarn.lock"
# A local dependency the lockfile lacks: yarn resolves it without the
# registry, so the frozen install fails on the lockfile, not on the network.
mkdir "${scratch}/node" "${scratch}/node/unlocked"
cp "${PROJECT_DIR}/yarn.lock" "${scratch}/node/yarn.lock"
echo '{"name": "unlocked", "version": "1.0.0"}' >"${scratch}/node/unlocked/package.json"
jq '.dependencies.unlocked = "file:./unlocked"' "${PROJECT_DIR}/package.json" >"${scratch}/node/package.json"
# The frozen install fails before fetching anything. A closed port as yarn's
# proxy and an empty cache keep a regressed install, one that re-resolves the
# lockfile, from downloading the whole tree before the checks below fail it.
install_unlocked() {
  cd "${scratch}/node" &&
    YARN_CACHE_FOLDER="${scratch}/node/cache" \
      YARN_PROXY=http://127.0.0.1:1 YARN_HTTPS_PROXY=http://127.0.0.1:1 \
      ensure_node_modules
}
run install_unlocked
check "the install fails (exit ${status})" test "$status" -ne 0
check "yarn's cause is reported" grep -q "Your lockfile needs to be updated" <<<"$out"
check "the deliberate fix is named" grep -q "./scripts/dev.sh update-deps" <<<"$out"
check "yarn.lock is unchanged" cmp "${PROJECT_DIR}/yarn.lock" "${scratch}/node/yarn.lock"

echo "== Cargo.lock"
# A dependency the lockfile does not list for the adapter: cargo would add it.
sed -i '/^\[dependencies\]$/a itoa = "1"' "$PA_MANIFEST"
run "${SCRIPT_DIR}/ops.sh" verify-build
check "the deterministic build is refused (exit ${status})" test "$status" -ne 0
check "the stale lockfile is reported" grep -q "Cargo.lock is not the resolution of its manifests" <<<"$out"
check "the deliberate fix is named" grep -q "./scripts/dev.sh lock-sync" <<<"$out"
check "Cargo.lock is unchanged" cmp "${PROJECT_DIR}/Cargo.lock" "${scratch}/Cargo.lock"

if [[ "$failures" -ne 0 ]]; then
  echo "❌ ${failures} lockfile check(s) failed" >&2
  exit 1
fi
echo "✅ the tooling installs and builds only the committed lockfiles"
