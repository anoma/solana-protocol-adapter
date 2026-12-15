# Program addresses and keypairs

Each program reads its address at compile time. Its `declare_id!` takes the
variable `<NAME>_PROGRAM_ID`, for example `protocol_adapter` →
`PROTOCOL_ADAPTER_PROGRAM_ID`. The scripts export these variables from the
files in this directory:

- `localnet.env`: the address of every program on the local validator. The
  validator loads each program at genesis at that address. The committed
  fixtures prove against these addresses.
- `<cluster>.env` (`devnet.env`, and `mainnet.env` from the first mainnet
  deploy): the address of every program that is deployed to that cluster. The
  scripts load it on top of `localnet.env`, so the localnet-only programs keep
  their local addresses.

Do not commit program keypairs. A deploy needs a program's keypair only to
create the program at its address, on the first deploy to a cluster. Upgrades
use the address. Each operator writes the keypair paths in the uncommitted file
`<cluster>.keys.env`, one line for each program:

```
PROTOCOL_ADAPTER_PROGRAM_KEYPAIR=/path/outside/the/repository/protocol_adapter-keypair.json
```

A deploy refuses a keypair whose address is not the address that
`<cluster>.env` gives the program.

If you change an address in `localnet.env`, the committed fixtures become
invalid. Regenerate them with `./scripts/dev.sh regen-fixtures`. For the mock
verifier, the change also changes the VerifierEntry genesis accounts. The
validator rewrites these accounts from `localnet.env` before it starts
(`scripts/regen-mock-verifier-entry.ts`). Commit them together with the
address.
