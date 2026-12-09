#!/usr/bin/env bash
# ops.sh refuses every flag and argument a command does not take, and accepts
# the ones it does. Every call here stops before any build, validator or
# network access: a refused one at the check, an accepted one at the first
# failure after it (a cluster with no env file, or a stray target).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OPS="${SCRIPT_DIR}/ops.sh"
failures=0

# expect <message> <ops.sh argument...>: the call fails with <message>.
expect() {
  local message="$1" out status
  shift
  if out="$("$OPS" "$@" 2>&1)"; then
    status=0
  else
    status=$?
  fi
  if [[ "$status" -ne 0 && "$out" == *"$message"* ]]; then
    echo "ok   ops.sh $*"
  else
    echo "FAIL ops.sh $* (exit ${status}): expected '${message}', got:" >&2
    echo "$out" | sed 's/^/       /' >&2
    failures=$((failures + 1))
  fi
}

# The first failure after the check on a cluster command: no env file.
NO_CLUSTER="no cluster 'nowhere' is configured"

echo "== refused"
expect "deploy takes no --mode" deploy --mode mock --cluster localnet
expect "deploy takes no --e2e" deploy --e2e --cluster localnet
expect "anchor-test takes no --dev-teardown" anchor-test --dev-teardown
expect "status takes no --check" status --check --cluster localnet
expect "build-release takes no --no-idl" build-release --no-idl
expect "lock-check takes no --cluster" lock-check --cluster devnet
expect "harness-programs takes no --cluster" harness-programs --check --cluster localnet
expect "upgrade-check takes no --url" upgrade-check --url http://127.0.0.1:1
expect "unit-test takes no --wallet" unit-test --wallet w.json
expect "init takes no target (got 'pa')" init pa --cluster localnet
expect "Unknown flag: --prebuilt" anchor-test --prebuilt --cluster localnet
expect "anchor-test takes --wallet and --url only with --cluster" anchor-test --wallet w.json
expect "verify-build takes --wallet and --url only with --cluster" verify-build --url http://127.0.0.1:1
expect "Unknown command: nonsense" nonsense
PA_TEST_MODE=bogus expect "test mode must be 'real' or 'mock', got 'bogus'" anchor-test
expect "test mode must be 'real' or 'mock', got 'bogus'" validator-deploy --mode bogus
# A run against a deployment, localnet's running validator included, proves
# real fixtures.
expect "Mock mode (--mode mock or PA_TEST_MODE=mock) runs only in the full local flow" \
  anchor-test --mode mock --cluster localnet

echo "== accepted"
for command in deploy upgrade idl-publish; do
  expect "$NO_CLUSTER" "$command" pa --cluster nowhere --wallet w.json --url http://127.0.0.1:1
done
expect "$NO_CLUSTER" deploy pa --dev-teardown --cluster nowhere
expect "$NO_CLUSTER" upgrade --dev-teardown --cluster nowhere
for command in init set-kind-tree-root deny-logic-refs migrate-state pause unpause status balance verify-build; do
  expect "$NO_CLUSTER" "$command" --cluster nowhere --wallet w.json --url http://127.0.0.1:1
done
expect "$NO_CLUSTER" anchor-test tests/settle.ts --mode real --cluster nowhere --wallet w.json --url http://127.0.0.1:1
# A command that reads no PA_TEST_MODE ignores it.
PA_TEST_MODE=bogus expect "$NO_CLUSTER" status --cluster nowhere
# The commands without a cluster or a target: each flag passes the flag check,
# and the stray target after it is refused.
expect "build-dev takes no target (got 'stray')" build-dev --no-idl stray
expect "harness-programs takes no target (got 'stray')" harness-programs --check stray
expect "harness-test takes no target (got 'stray')" harness-test --e2e stray
expect "upgrade-check takes no target (got 'stray')" upgrade-check --wallet w.json stray
expect "refresh-devnet-programs takes no target (got 'stray')" refresh-devnet-programs --url http://127.0.0.1:1 stray
expect "validator-deploy takes no target (got 'stray')" validator-deploy --mode mock stray

if [[ "$failures" -ne 0 ]]; then
  echo "❌ ${failures} ops.sh flag case(s) failed" >&2
  exit 1
fi
echo "✅ ops.sh takes exactly each command's flags"
