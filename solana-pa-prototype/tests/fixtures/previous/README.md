# Previous builds

This directory holds the builds that ran on devnet before the in-place upgrade
to this release. The tests in `tests/upgrade/` start from them. Each spec file
`tests/upgrade/<program>.ts` runs on its own validator
(scripts/anchor-test.sh). The validator loads `<program>.so` from this
directory at the program's id, in place of this build. The mock suite loads it
from `mock/`. The test then upgrades the program in place and runs it.

`protocol_adapter.so` is the adapter that devnet ran at
`2gH5DnTwDLLFk3oYxnbrceSFdTMtvaxQz29x5W8Etmpx` before the upgrade to this
release (see docs/DEVNET_DEPLOYMENT.md). It is protocol-adapter 2.0.0-rc.17,
with state schema version 5. The file is the deterministic build of
`contracts/v2.0.0-rc.17` at the local addresses (env/localnet.env), which are
also the devnet addresses. `solana-verify get-executable-hash` reports the
executable hash
`099a9c9e198eb012c99e622b2dafab1893b9dc5f10bc16447942484c1477a53b` for the
file. The file is the same as the integration-test harness's
`protocol_adapter.so` at that tag.

`mock/protocol_adapter.so` is the same build with the selector of the mock
verifier (`0xffffffff`) compiled in. It is the harness's
`protocol_adapter_mock.so` at that tag, with executable hash
`8605eb87b3b293caeb3effb6ed6dac9e3c0a0a5ddb1c9b56b38c25843f98ed9d`.

`protocol_adapter.json` is the production IDL of that release, that is,
`solana-pa-prototype/idl/protocol_adapter.json` at the tag. The test calls the
instructions of the previous build through it.

`batch_groth16_transfer_shape.json` is the fixture that the previous build
settles before the upgrade. The mock suite uses the file in `mock/`. It is the
fixture of that name as of `contracts/v2.0.0-rc.17`, proven for the circuits of
arm-risc0 2.0.0. The real fixture is proven by risc0 3.1.0 under selector
`0xe71e6620`, which the previous build compiles in. `regen-fixtures` does not
regenerate these files.

When a release is deployed, replace each program's files in this directory with
its deployed build, and update the upgrade test with them.
