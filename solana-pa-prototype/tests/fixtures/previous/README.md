# Previous builds

This directory holds the builds that ran on devnet before the in-place upgrade
to this release. The tests in `tests/upgrade/` start from them. Each spec file
`tests/upgrade/<program>.ts` runs on its own validator
(scripts/anchor-test.sh). The validator loads `<program>.so` from this
directory at the program's id, in place of this build. The mock suite loads it
from `mock/`. The test then upgrades the program in place and runs it.

`protocol_adapter.so` is the adapter that devnet ran at
`2gH5DnTwDLLFk3oYxnbrceSFdTMtvaxQz29x5W8Etmpx` before the upgrade to this
release (see docs/DEVNET_DEPLOYMENT.md). It is protocol-adapter 2.0.0-rc.16,
with state schema version 5. The file is the deterministic build of
`contracts/v2.0.0-rc.16` at the local addresses (env/localnet.env), which are
also the devnet addresses. `solana-verify get-executable-hash` reports the
executable hash
`fa01d0e49dee687a91ff772f1be07ca3ba75fb9cbf3c248a77284f2a10031c6a` for the
file. The file is the same as the integration-test harness's
`protocol_adapter.so` at that tag.

`mock/protocol_adapter.so` is the same build with the selector of the mock
verifier (`0xffffffff`) compiled in. It is the harness's
`protocol_adapter_mock.so` at that tag, with executable hash
`71491d4209bbb95d419a8319ec9b31aaf4dc3db85cec49ab83eb75a436ef0a01`.

`protocol_adapter.json` is the production IDL of that release, that is,
`solana-pa-prototype/idl/protocol_adapter.json` at the tag. The test calls the
instructions of the previous build through it.

`batch_groth16_transfer_shape.json` is the fixture that the previous build
settles before the upgrade. The mock suite uses the file in `mock/`. It is the
fixture of that name as of `contracts/v2.0.0-rc.16`, proven for the circuits of
arm-risc0 2.0.0. The real fixture is proven by risc0 3.1.0 under selector
`0xe71e6620`, which the previous build compiles in. `regen-fixtures` does not
regenerate these files.

When a release is deployed, replace each program's files in this directory with
its deployed build, and update the upgrade test with them.
