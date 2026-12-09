#!/usr/bin/env bash
# ensure_node_modules installs exactly the committed yarn.lock: given a
# package.json the lockfile does not satisfy, it fails, names the fix, and
# leaves yarn.lock byte-identical. Runs on a copy of the project's package.json
# and yarn.lock, with yarn's registry unreachable (no network).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

# shellcheck source=validator-deploy.sh
source "${SCRIPT_DIR}/validator-deploy.sh"

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

# A local dependency the lockfile lacks: yarn resolves it without the
# registry, so the frozen install fails on the lockfile, not on the network.
cp "${PROJECT_DIR}/yarn.lock" "${scratch}/yarn.lock"
mkdir "${scratch}/unlocked"
echo '{"name": "unlocked", "version": "1.0.0"}' >"${scratch}/unlocked/package.json"
jq '.dependencies.unlocked = "file:./unlocked"' "${PROJECT_DIR}/package.json" >"${scratch}/package.json"

# The frozen install fails before fetching anything. A closed port as yarn's
# proxy and an empty cache keep a regressed install, one that re-resolves the
# lockfile, from downloading the whole tree before the checks below fail it.
if out="$(cd "$scratch" &&
  YARN_CACHE_FOLDER="${scratch}/cache" \
    YARN_PROXY=http://127.0.0.1:1 YARN_HTTPS_PROXY=http://127.0.0.1:1 \
    ensure_node_modules 2>&1)"; then
  status=0
else
  status=$?
fi
echo "$out" | sed 's/^/    /'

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
check "the install fails (exit ${status})" test "$status" -ne 0
check "yarn's cause is reported" grep -q "Your lockfile needs to be updated" <<<"$out"
check "the deliberate fix is named" grep -q "./scripts/dev.sh update-deps" <<<"$out"
check "yarn.lock is unchanged" cmp "${PROJECT_DIR}/yarn.lock" "${scratch}/yarn.lock"

if [[ "$failures" -ne 0 ]]; then
  echo "❌ ${failures} node-modules check(s) failed" >&2
  exit 1
fi
echo "✅ ensure_node_modules installs only the committed yarn.lock"
