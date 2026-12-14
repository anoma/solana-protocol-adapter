# Previous builds

The builds deployed on devnet before the in-place upgrade to this build, which
`tests/upgrade/` starts from. Each spec file `tests/upgrade/<program>.ts` runs
on its own validator, which loads `<program>.so` from here (from `mock/` in
the mock suite) at that program's id instead of this build
(scripts/anchor-test.sh), upgrades the program in place and runs it.

`protocol_adapter.so` is the adapter as deployed on devnet at
`2gH5DnTwDLLFk3oYxnbrceSFdTMtvaxQz29x5W8Etmpx` (protocol-adapter
2.0.0-rc.16, state schema version 5): the deterministic build of
`contracts/v2.0.0-rc.16` at the local addresses (env/localnet.env, which are
devnet's), executable hash
`fa01d0e49dee687a91ff772f1be07ca3ba75fb9cbf3c248a77284f2a10031c6a` (see
docs/DEVNET_DEPLOYMENT.md), which `solana-verify get-executable-hash` reports
for the file; the integration-test harness's `protocol_adapter.so` at that
tag. `mock/protocol_adapter.so` is the same build with the mock verifier's
selector compiled in (`0xffffffff`), the harness's `protocol_adapter_mock.so`
at that tag, executable hash
`71491d4209bbb95d419a8319ec9b31aaf4dc3db85cec49ab83eb75a436ef0a01`.
`protocol_adapter.json` is that release's production IDL,
`solana-pa-prototype/idl/protocol_adapter.json` at the tag; the test calls the
previous build's own instructions through it.

`batch_groth16_transfer_shape.json` (and `mock/` for the mock suite) is the
fixture the previous build settles before the upgrade: the fixture of that
name as of `contracts/v2.0.0-rc.16`, proven for arm-risc0 2.0.0's circuits,
the real one by risc0 3.1.0 under selector `0xe71e6620`, which the previous
build compiles in. These are not regenerated with the set.

Replace a program's files with its deployed build whenever a release is
deployed, and the upgrade test with them.
