import blockTimeForwarderIdl from "../target/idl/block_time_forwarder.json";
import paIdl from "../target/idl/protocol_adapter.json";

type IdlWithConstants = { metadata: { name: string }; constants: { name: string; value: string }[] };

// A program's `#[constant]`, as its IDL renders it: Rust's `{:?}` of the value.
function idlConstant(idl: IdlWithConstants, name: string): string {
  const constant = idl.constants.find((c) => c.name === name);
  if (!constant) {
    throw new Error(`The ${idl.metadata.name} IDL has no constant ${name}: rebuild the IDLs (anchor idl build).`);
  }
  return constant.value;
}

// A byte-string or byte-array constant, rendered as a list of numbers.
function idlBytes(idl: IdlWithConstants, name: string): Buffer {
  return Buffer.from(JSON.parse(idlConstant(idl, name)) as number[]);
}

export function idlNumber(idl: IdlWithConstants, name: string): number {
  const value = Number(idlConstant(idl, name));
  if (!Number.isSafeInteger(value)) {
    throw new Error(`The ${idl.metadata.name} IDL constant ${name} is not a safe integer.`);
  }
  return value;
}

// Protocol adapter
export const PA_STATE_SEED = idlBytes(paIdl, "PA_STATE_SEED");
export const NULLIFIER_SEED = idlBytes(paIdl, "NULLIFIER_SEED");
export const TX_DATA_SEED = idlBytes(paIdl, "TX_DATA_SEED");
export const ROOT_SEED = idlBytes(paIdl, "ROOT_SEED");
export const SCHEMA_VERSION = idlNumber(paIdl, "SCHEMA_VERSION");
export const PREVIOUS_SCHEMA_VERSION = idlNumber(paIdl, "PREVIOUS_SCHEMA_VERSION");
/** Seed of a program's upgrade authority PDA, through which only the program upgrades itself. */
export const UPGRADE_AUTHORITY_SEED = idlBytes(paIdl, "UPGRADE_AUTHORITY_SEED");
export const EMPTY_KIND_TREE_ROOT = idlBytes(paIdl, "EMPTY_KIND_TREE_ROOT");
/** arm-risc0's `PADDING_LEAF`, `sha256("EMPTY")`: the root of the empty commitment tree. */
export const PADDING_LEAF_BYTES = idlBytes(paIdl, "PADDING_LEAF_BYTES");
/** The most leaves the commitment tree holds. */
export const MAX_LEAF_COUNT = BigInt(idlNumber(paIdl, "MAX_LEAF_COUNT"));
export const MIN_ALLOWED_EXPIRY = idlNumber(paIdl, "MIN_ALLOWED_EXPIRY");
export const MAX_ALLOWED_EXPIRY = idlNumber(paIdl, "MAX_ALLOWED_EXPIRY");

// Block-time forwarder
export const RESULT_LT = idlNumber(blockTimeForwarderIdl, "RESULT_LT");
