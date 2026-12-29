use anchor_lang::prelude::{borsh, AnchorDeserialize as BorshDeserialize, Pubkey};
use anoma_pa_solana_client::constants::MOCK_SELECTOR;
use anoma_pa_solana_client::generated::protocol_adapter::types as adapter;
use anoma_pa_solana_client::merkle::merkle_path;
use anoma_pa_solana_client::settlement::{encoded, settled_resources};
use anoma_pa_testkit::environment::Prover as _;
use anoma_pa_testkit::fixtures::passthrough::{PASSTHROUGH_LOGIC_PK, PASSTHROUGH_LOGIC_VK};
use anoma_pa_testkit::prover::{LocalProver, QueueProver, Risc0Prover};
use anoma_pa_testkit::witness::{ActionWitnesses, LogicWitness};
use anyhow::{anyhow, bail, Context, Result};
use arm::action_tree::ActionTree;
use arm::compliance::{ComplianceWitness, KindPath, INITIAL_ROOT};
use arm::constants::{global_kind_tree, init_kind_tree_from_file, kind_tree_root};
use arm::logic_instance::ExpirableBlob;
use arm::logic_instance::{AppData, LogicInstance};
use arm::merkle_path::MerklePath;
use arm::nullifier_key::NullifierKey;
use arm::proving_system::JournalEncoding;
use arm::resource::{Resource, ResourceWitness, ResourceWitnessConsumed};
use arm::transaction::{Delta, Transaction};
use arm::Digest;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use clap::{Args, Parser, Subcommand, ValueEnum};
use k256::Scalar;
use serde::{Deserialize, Serialize};
use solana_pa::verifier_router::types::Seal;
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The kind tree a fixture commits to unless `--kind-tree` names another:
/// the committed empty tree. The compliance circuit commits the root of the
/// witness's tree in the instance, and the PA pins that root at
/// initialization, so fixtures and deployment tooling must agree on this file.
const KIND_TREE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/kind_tree.json");

/// The aggregation journal encoding the Solana adapter verifies.
const JOURNAL_ENCODING: JournalEncoding = JournalEncoding::Risc0Serde;

/// The pa-testkit prover a fixture is proven with.
enum Prover {
    /// Constrains the circuits natively and emits a mock seal (selector
    /// 0xffffffff) only the localnet mock verifier accepts; proves nothing.
    Local(LocalProver),
    /// risc0's prover in-process; its Groth16 step needs podman/docker.
    Risc0(Risc0Prover),
    /// The AnomaPay workers queue.
    Queue(QueueProver),
}

impl Prover {
    /// The proven, delta-proved, aggregated transaction of `actions`.
    async fn prove(&self, actions: &[ActionWitnesses]) -> Result<Transaction> {
        let tx = match self {
            Prover::Local(prover) => prover.prove(actions).await,
            Prover::Risc0(prover) => prover.prove(actions).await,
            Prover::Queue(prover) => prover.prove(actions).await,
        }?;
        Ok(tx.into_arm())
    }
}

use block_time_forwarder::{RESULT_GT, RESULT_LT};
use solana_pa::external_calls::encode_external_call;
use solana_pa::state::PAStateAccount;
use solana_pa::types::{OutputMode, SolanaExternalCall};
use test_forwarder::{MODE_EMPTY, MODE_FAIL, MODE_SILENT};

#[derive(Serialize)]
struct Fixture {
    /// The name the fixture's resource nonces derive from (see `fixture_name`).
    name: String,
    format: &'static str,
    aggregation_strategy: &'static str,
    aggregation_proof_type: &'static str,
    /// Groth16 verifier selector extracted from the proof's verifier_parameters.
    /// Format: "0x" + 4-byte hex (e.g., "0xe71e6620").
    selector: String,
    tx_b64: String,
    /// The transaction with one resource's tag changed, its structure kept.
    /// Error variants, broken already, carry none.
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_tampered_b64: Option<String>,
    consumed_nullifiers_b64: Vec<String>,
    /// Created commitments in instance order — the leaves settlement appends.
    /// Clients derive the produced-root marker address from these plus the
    /// on-chain tree state.
    created_commitments_b64: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    historical_roots_b64: Vec<String>,
}

const FIXTURE_FORMAT: &str = "solana-protocol-adapter:Transaction(borsh)";

/// Generate the Solana PA's test fixtures: proven, aggregated transactions
/// the integration suite settles.
#[derive(Parser)]
#[command(name = "fixture-gen")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Generate(ShapeCommand),
    /// Print a fixture's transaction structure.
    Dump { input: PathBuf },
}

/// One fixture shape per subcommand, each taking only its own options.
#[derive(Subcommand)]
enum ShapeCommand {
    /// One action whose consumed resource calls the block-time forwarder.
    Batch {
        /// Append a second block-time-forwarder external call.
        #[arg(long)]
        multi_external_call: bool,
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// The block-time-forwarder call with a wrong expected output, for the
    /// ForwarderCallOutputMismatch test.
    OutputMismatch {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// The test forwarder with a failing instruction.
    ForwarderFail {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// The test forwarder returning no data where the call expects an empty
    /// output.
    ForwarderSilent {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// The test forwarder returning the empty output the call expects.
    ForwarderEmptyOutput {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// One action that consumes a zero-quantity ephemeral resource and
    /// creates nothing: a settlement that appends no commitment.
    ConsumeOnly {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// Three single-unit actions with event-emitted payload blobs and no
    /// external calls: the captured mainnet transfer's shape.
    TransferShape {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// One action that consumes an ephemeral resource and creates a
    /// non-ephemeral one, which a later transaction can only spend through
    /// a real Merkle path to a retained historical root.
    HistoricalRootCommitter {
        #[command(flatten)]
        generate: GenerateArgs,
    },
    /// Spend the committer's resource through its Merkle path to the root
    /// the committer's settlement produced on a fresh adapter.
    HistoricalRootConsumer {
        /// The committer fixture, the first settlement of a fresh adapter:
        /// its created commitments are the tree the consumer proves
        /// membership in.
        #[arg(long, value_name = "FIXTURE")]
        committer: PathBuf,
        #[command(flatten)]
        generate: GenerateArgs,
    },
}

/// The options every generated fixture takes.
#[derive(Args)]
struct GenerateArgs {
    /// Where to write the fixture. Every resource nonce derives from its file
    /// stem (and `--salt`), so fixtures with different names never share a
    /// nullifier.
    out_path: PathBuf,
    /// Set this run's fixtures apart from every other run's on the same
    /// deployment: resource nonces derive from it too, so nothing the run
    /// settles was spent before.
    #[arg(long, value_name = "SALT")]
    salt: Option<String>,
    #[command(flatten)]
    prover: ProverArgs,
    /// Also write the final transaction's error variants to DIR:
    /// wrong_root, short_proof, garbage_proof, wrong_selector, corrupt_seal,
    /// zero_action, foreign_kind_tree and witness_delta.
    #[arg(long, value_name = "DIR")]
    error_variants: Option<PathBuf>,
    /// Prove against this kind tree instead of the committed empty one
    /// (kind_tree.json); the PA must store its root.
    #[arg(long, value_name = "PATH", default_value = KIND_TREE_PATH)]
    kind_tree: PathBuf,
}

#[derive(Args)]
struct ProverArgs {
    /// Constrain the circuits natively instead of proving (seconds, no GPU
    /// or container proving step), and emit a mock seal (selector
    /// 0xffffffff) only the localnet mock verifier accepts.
    #[arg(long, conflicts_with = "prover")]
    mock: bool,
    /// The prover backend; defaults to queue when QUEUE_BASE_URL is set,
    /// local otherwise. local runs risc0's CPU prover in-process (its Groth16
    /// step needs podman/docker); queue dispatches to the AnomaPay workers
    /// queue at QUEUE_BASE_URL, authenticated with QUEUE_AUTH_TOKEN.
    #[arg(long, value_enum)]
    prover: Option<ProverChoice>,
}

/// Explicit `--prover` selection. `None` (the flag was not passed) resolves
/// to `Queue` if `QUEUE_BASE_URL` is set in the environment, `Local`
/// otherwise — see `resolve_prover`.
#[derive(Clone, Copy, ValueEnum)]
enum ProverChoice {
    Local,
    Queue,
}

enum ForwarderMode {
    BlockTimeForwarder {
        output_mismatch: bool,
        multi_external_call: bool,
    },
    /// The test forwarder in the given mode, expecting an empty output.
    TestForwarder(u8),
}

/// The verifier selector of the adapter transaction's aggregation proof.
fn seal_selector(tx: &adapter::Transaction) -> Result<[u8; 4]> {
    let seal: Seal = Seal::try_from_slice(&tx.aggregation_proof)
        .context("decode Seal from aggregation proof bytes")?;
    Ok(seal.selector)
}

/// Flip one bit of a tag of the first action: its first created commitment,
/// or its first consumed nullifier when it creates nothing. The transaction
/// still decodes and settles structurally, but the journal digest the PA
/// recomputes from the mutated instance no longer matches the proof, so
/// verification must fail.
fn mutate_tag_keep_structure(tx: &mut adapter::Transaction) -> Result<()> {
    let resources = &mut tx
        .actions
        .get_mut(0)
        .ok_or_else(|| anyhow!("the transaction has no actions"))?
        .resources;
    let index = resources
        .iter()
        .position(|resource| !resource.consumed)
        .unwrap_or(0);
    resources
        .get_mut(index)
        .ok_or_else(|| anyhow!("the first action has no resources"))?
        .tag[0] ^= 1;
    Ok(())
}

fn block_time_forwarder_external_payload_blob(output_mismatch: bool) -> ExpirableBlob {
    let program_id = block_time_forwarder::ID.to_bytes();

    // Use -1 so expected_time < current_time for any reasonable cluster clock.
    // The forwarder will return RESULT_LT (0x00).
    let input = (-1_i64).to_le_bytes().to_vec();

    // If output_mismatch is true, set expected_output to RESULT_GT which is WRONG.
    // The forwarder will return RESULT_LT, but we expect RESULT_GT, causing ForwarderCallOutputMismatch.
    let expected_output = if output_mismatch {
        vec![RESULT_GT]
    } else {
        vec![RESULT_LT]
    };

    encode_external_call(&SolanaExternalCall {
        program_id,
        instruction_data: input,
        expected_output,
        output_mode: OutputMode::ReturnData,
        num_accounts: 2,
    })
}

/// A call to the test forwarder in `mode`, expecting an empty output.
fn test_forwarder_payload_blob(mode: u8) -> ExpirableBlob {
    encode_external_call(&SolanaExternalCall {
        program_id: test_forwarder::ID.to_bytes(),
        instruction_data: vec![mode],
        expected_output: vec![],
        output_mode: OutputMode::ReturnData,
        num_accounts: 1,
    })
}

/// The root of the adapter's commitment tree after appending `leaves` in
/// order, replayed through the program's own `push` and `current_root` on a
/// fresh state, so the root carries the on-chain growth rule rather than a
/// second implementation.
fn pa_tree_root(leaves: &[Digest]) -> Result<Digest> {
    let mut state = PAStateAccount::running(0, Pubkey::default());
    for leaf in leaves {
        solana_pa::merkle::push(&mut state, *leaf).map_err(|e| anyhow!("replay push: {e:?}"))?;
    }
    Ok(solana_pa::merkle::current_root(&state))
}

/// The Merkle path of leaf `index` in the adapter's tree over `leaves`, as
/// the client library derives it for integrators.
fn pa_merkle_path(leaves: &[Digest], index: usize) -> MerklePath {
    let leaves: Vec<[u8; 32]> = leaves.iter().map(|leaf| (*leaf).into()).collect();
    let path: Vec<(Digest, bool)> = merkle_path(&leaves, index)
        .into_iter()
        .map(|(sibling, leaf_is_on_right)| (Digest::from_bytes(sibling), leaf_is_on_right))
        .collect();
    MerklePath::from_path(&path)
}

/// The Merkle path of leaf `index` and the root it reconstructs, checked
/// against the adapter's own replay of the tree: a client path that
/// disagrees with the program's growth rule fails here, not at settlement.
fn checked_pa_merkle_path(leaves: &[Digest], index: usize) -> Result<(MerklePath, Digest)> {
    let path = pa_merkle_path(leaves, index);
    let expected_root = pa_tree_root(leaves)?;
    let path_root = path.root(&leaves[index]);
    if path_root != expected_root {
        bail!(
            "the Merkle path of leaf {index} does not reconstruct the adapter's root: \
             path {} vs the adapter's {}",
            hex::encode(path_root.as_bytes()),
            hex::encode(expected_root.as_bytes())
        );
    }
    Ok((path, expected_root))
}

/// Domain tag of the resource nonces derived from fixture names.
const FIXTURE_NONCE_DOMAIN: &[u8] = b"solana-pa/fixture-gen/resource-nonce";

/// The nonce of the `index`-th resource the fixture `fixture_name` generates:
/// sha256 of the domain tag, the length-prefixed name, and the index. Two
/// differently named fixtures never share a nonce, so never a nullifier, and
/// a fixture's nonces are the same on every run.
fn fixture_nonce(fixture_name: &str, index: u32) -> [u8; 32] {
    let mut preimage = FIXTURE_NONCE_DOMAIN.to_vec();
    preimage.extend_from_slice(&(fixture_name.len() as u64).to_le_bytes());
    preimage.extend_from_slice(fixture_name.as_bytes());
    preimage.extend_from_slice(&index.to_le_bytes());
    arm::utils::hash_bytes(&preimage).into()
}

/// A fixture's name, which its resource nonces derive from: its file stem
/// (`batch_groth16` for `tests/fixtures/batch_groth16.json`), followed by
/// `/<salt>` when the run is salted.
fn fixture_name(path: &Path, salt: Option<&str>) -> Result<String> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            anyhow!(
                "{} has no UTF-8 file stem to name the fixture",
                path.display()
            )
        })?;
    Ok(match salt {
        Some(salt) => format!("{stem}/{salt}"),
        None => stem.to_string(),
    })
}

/// The name an existing fixture was generated under, which the resources it
/// created derive from.
fn read_fixture_name(path: &Path) -> Result<String> {
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    let named: Named = serde_json::from_slice(
        &fs::read(path).with_context(|| format!("read {}", path.display()))?,
    )
    .with_context(|| format!("{} carries no fixture name", path.display()))?;
    Ok(named.name)
}

/// The nonce of an action's first created resource: the compliance circuit
/// requires created nonces to be derived from the action's consumed nullifiers.
fn first_created_nonce(consumed_nf: Digest) -> Result<[u8; 32]> {
    Resource::derive_nonce_from_nullifiers(0, &[consumed_nf])
        .map_err(|e| anyhow!("derive created nonce: {e:?}"))
}

/// The `index`-th passthrough-logic ephemeral resource of the fixture
/// `fixture_name` (nonce from `fixture_nonce`), its nullifier under the
/// default nullifier key, and the resource its action creates: the same
/// resource under `first_created_nonce`.
fn deterministic_ephemeral_resource(
    fixture_name: &str,
    index: u32,
) -> Result<(Resource, NullifierKey, Digest, Resource)> {
    let nf_key = NullifierKey::default();
    let consumed_resource = Resource {
        logic_ref: PASSTHROUGH_LOGIC_VK,
        quantity: 1,
        is_ephemeral: true,
        nonce: fixture_nonce(fixture_name, index),
        nk_commitment: nf_key.commit(),
        ..Default::default()
    };
    let consumed_nf = consumed_resource
        .nullifier(&nf_key)
        .map_err(|e| anyhow!("compute consumed nullifier: {e:?}"))?;
    let mut created_resource = consumed_resource;
    created_resource.nonce = first_created_nonce(consumed_nf)?;
    Ok((consumed_resource, nf_key, consumed_nf, created_resource))
}

/// Build the compliance witness for a single-consumed / single-created
/// action, consumed then created.
fn single_action_compliance_witness(
    consumed: Resource,
    cm_merkle_path: MerklePath,
    nf_key: NullifierKey,
    created: Resource,
    rcv: Scalar,
) -> ComplianceWitness {
    compliance_witness(
        vec![
            ResourceWitness::Consumed(ResourceWitnessConsumed {
                resource: consumed,
                cm_merkle_path,
                nf_key,
            }),
            ResourceWitness::Created(created),
        ],
        rcv,
    )
}

/// The compliance witness of an action's resources, in their order. Built
/// through `from_parts` with a fixed, caller-chosen `rcv` rather than arm's
/// randomized `from_resources*` constructors, which draw a fresh `rcv` and
/// would make fixture generation nondeterministic. Carries the resources'
/// paths in the globally loaded kind tree, as the compliance circuit reads
/// them: a resource the tree does not list has none, and the circuit derives
/// its kind base by hash-to-curve. An instance whose resources are all
/// unlisted commits to the empty tree's root.
fn compliance_witness(resources: Vec<ResourceWitness>, rcv: Scalar) -> ComplianceWitness {
    let kind_paths: Vec<Option<KindPath>> = global_kind_tree()
        .expect("the kind tree is loaded before any witness is built")
        .kind_paths_for(&resources);
    ComplianceWitness::from_parts(resources, INITIAL_ROOT, &rcv.to_bytes(), kind_paths)
}

/// The passthrough logic's witness: the logic instance itself, which the
/// guest commits unchanged. pa-testkit's own `PassthroughLogicWitness` is
/// private to it at the pinned revision.
struct PassthroughLogicWitness(LogicInstance);

impl LogicWitness for PassthroughLogicWitness {
    fn verifying_key(&self) -> Digest {
        PASSTHROUGH_LOGIC_VK
    }

    fn constrain(&self) -> Result<LogicInstance> {
        Ok(self.0.clone())
    }

    fn witness_to_vec(&self) -> Result<Vec<u32>> {
        risc0_zkvm::serde::to_vec(&self.0).context("serialize the passthrough witness")
    }

    fn proving_key(&self) -> Vec<u8> {
        PASSTHROUGH_LOGIC_PK.to_vec()
    }
}

/// One action's witnesses: its compliance witness plus one passthrough logic
/// witness per resource, in the witness's resource order, the resource at
/// `i` carrying `app_data[i]`.
fn action_witnesses(
    compliance_witness: ComplianceWitness,
    app_data: Vec<AppData>,
) -> Result<ActionWitnesses> {
    let resources = &compliance_witness.resource_witnesses;
    if app_data.len() != resources.len() {
        bail!(
            "{} app data for an action of {} resources",
            app_data.len(),
            resources.len()
        );
    }
    let tags: Vec<Digest> = resources
        .iter()
        .map(|resource| match resource {
            ResourceWitness::Consumed(consumed) => consumed
                .resource
                .nullifier(&consumed.nf_key)
                .map_err(|e| anyhow!("compute consumed nullifier: {e:?}")),
            ResourceWitness::Created(created) => Ok(created.commitment()),
        })
        .collect::<Result<_>>()?;
    let action_tree_root = ActionTree::new(tags.clone())
        .root()
        .map_err(|e| anyhow!("compute action tree root: {e:?}"))?;
    let logic_witnesses = resources
        .iter()
        .zip(tags)
        .zip(app_data)
        .map(|((resource, tag), app_data)| {
            Box::new(PassthroughLogicWitness(LogicInstance {
                tag,
                is_consumed: matches!(resource, ResourceWitness::Consumed(_)),
                action_tree_root,
                app_data,
            })) as Box<dyn LogicWitness>
        })
        .collect();
    Ok(ActionWitnesses {
        compliance_witness: Box::new(compliance_witness),
        logic_witnesses,
    })
}

/// Check the transaction's kind tree root against the loaded kind tree: the
/// provers check it only against the root the compliance instances commit to.
/// Verify the transaction's delta proof against its aggregation instance:
/// the mock prover builds it without verifying it, and a fixture whose
/// actions do not balance must fail here, not on chain.
fn verify_delta(tx: &Transaction) -> Result<()> {
    let Delta::Proof(proof) = &tx.delta_proof else {
        bail!("the transaction carries its delta witness, not a proof");
    };
    let instance =
        arm::transaction::delta(tx).map_err(|e| anyhow!("compute delta instance: {e:?}"))?;
    arm::delta_proof::verify(proof, &instance).map_err(|e| anyhow!("verify delta proof: {e:?}"))
}

fn check_kind_tree(tx: &Transaction) -> Result<()> {
    let kind_tree_root = kind_tree_root().ok_or_else(|| anyhow!("kind tree not loaded"))?;
    arm::transaction::kind_tree_root_check(tx, kind_tree_root)
        .map_err(|e| anyhow!("check the kind tree root: {e:?}"))
}

/// Shape constants for the transfer-shape fixture, anchored to the real
/// mainnet AnomaPay shielded transfer captured in May 2026 (commit e17e969,
/// `anomapay_transfer_0e345103.json`): 3 compliance units and 3,020 wire
/// bytes. That capture was the suite's heap-exhaustion (OOM) regression;
/// its proving inputs lived outside this repo and the pipeline that made it
/// is frozen, so this synthetic reproduction of its shape replaces it.
const TRANSFER_SHAPE_ACTIONS: usize = 3;
const CAPTURED_TRANSFER_WIRE_BYTES: usize = 3020;
/// Per created resource: an encrypted-note-sized resource payload and a
/// discovery payload, both with deletion criterion "never" so they are
/// emitted as events at settlement (the indexer-facing path the real
/// transfer exercised).
///
/// Sizing: the adapter's intake ceiling is the TxData account, created in a
/// single CPI, which Solana caps at 10,240 bytes of allocation — so the
/// largest settleable transaction is TxData's capacity (10,240 minus its
/// 89-byte header). The fixture sits just under that ceiling: 512 + 192
/// words = 2,816 payload bytes per created resource, 8,448 across the
/// three, for roughly 9.9 KiB of wire. The heap-budget test observes
/// whether settling a maximum-size transaction exceeds the default 32 KiB
/// BPF heap (the property the captured transfer's OOM had under v1).
const TRANSFER_SHAPE_RESOURCE_PAYLOAD_WORDS: usize = 512;
const TRANSFER_SHAPE_DISCOVERY_PAYLOAD_WORDS: usize = 192;

/// Deterministic payload blob: `words` u32 words derived from the action
/// index, deletion criterion "never" (emitted as an event at settlement).
fn transfer_shape_payload_blob(action_idx: usize, words: usize, salt: u32) -> ExpirableBlob {
    ExpirableBlob {
        blob: (0..words as u32)
            .map(|w| (action_idx as u32) << 16 | salt << 8 | (w & 0xff))
            .collect(),
        deletion_criterion: solana_pa::state::DELETION_CRITERION_NEVER,
    }
}

/// The multi-action transfer-shape transaction's actions: three single-unit
/// actions (the fixture's nonces 0..=2, distinct rcvs so the delta points
/// differ, as with production's random rcvs), each created resource
/// carrying event-emitted payload blobs. No external calls — the real
/// transfer had none.
fn transfer_shape_actions(fixture_name: &str) -> Result<Vec<ActionWitnesses>> {
    (0..TRANSFER_SHAPE_ACTIONS)
        .map(|i| {
            let (consumed_resource, nf_key, _, created_resource) =
                deterministic_ephemeral_resource(fixture_name, i as u32)?;

            // Distinct rcv per action: identical rcvs (with identical kinds and
            // quantities) would collapse the actions' delta points onto one
            // point, which is not the shape production transactions have.
            let rcv = Scalar::from((i + 1) as u64);
            let witness = single_action_compliance_witness(
                consumed_resource,
                MerklePath::empty(),
                nf_key,
                created_resource,
                rcv,
            );

            let created_app_data = AppData {
                resource_payload: vec![transfer_shape_payload_blob(
                    i,
                    TRANSFER_SHAPE_RESOURCE_PAYLOAD_WORDS,
                    1,
                )],
                discovery_payload: vec![transfer_shape_payload_blob(
                    i,
                    TRANSFER_SHAPE_DISCOVERY_PAYLOAD_WORDS,
                    2,
                )],
                ..AppData::default()
            };

            action_witnesses(witness, vec![AppData::default(), created_app_data])
        })
        .collect()
}

/// The transfer-shape fixture must be at least as large on the wire as the
/// captured mainnet transfer it replaces, or the OOM-regression coverage is
/// weaker than the real transaction it stands in for. Checked against the
/// final fixture bytes (aggregated, seal-encoded), which is the
/// representation the capture's 3,020 bytes measured.
fn check_transfer_shape_wire_size(tx_b64: &str) -> Result<()> {
    let wire_bytes = BASE64
        .decode(tx_b64)
        .context("decode transfer-shape fixture bytes")?
        .len();
    if wire_bytes < CAPTURED_TRANSFER_WIRE_BYTES {
        bail!(
            "transfer-shape fixture is {wire_bytes} wire bytes, smaller than the \
             {CAPTURED_TRANSFER_WIRE_BYTES}-byte captured mainnet transfer it replaces — \
             increase the payload sizes"
        );
    }
    Ok(())
}

/// The one action of a fixture whose consumed resource carries the external
/// call(s) of `forwarder_mode`.
fn external_payload_actions(
    forwarder_mode: ForwarderMode,
    fixture_name: &str,
) -> Result<Vec<ActionWitnesses>> {
    let (consumed_resource, nf_key, _, created_resource) =
        deterministic_ephemeral_resource(fixture_name, 0)?;
    // The consumed resource is ephemeral, so it needs no inclusion proof.
    let compliance_witness = single_action_compliance_witness(
        consumed_resource,
        MerklePath::empty(),
        nf_key,
        created_resource,
        Scalar::ONE,
    );

    // Bind the external payload into the consumed resource's app_data via
    // the passthrough logic circuit, which commits whatever it is given.
    let mut consumed_app_data = AppData::default();
    let external_blob = match &forwarder_mode {
        ForwarderMode::BlockTimeForwarder {
            output_mismatch, ..
        } => block_time_forwarder_external_payload_blob(*output_mismatch),
        ForwarderMode::TestForwarder(mode) => test_forwarder_payload_blob(*mode),
    };
    consumed_app_data.external_payload.push(external_blob);
    if let ForwarderMode::BlockTimeForwarder {
        multi_external_call: true,
        ..
    } = forwarder_mode
    {
        consumed_app_data
            .external_payload
            .push(block_time_forwarder_external_payload_blob(false));
    }

    Ok(vec![action_witnesses(
        compliance_witness,
        vec![consumed_app_data, AppData::default()],
    )?])
}

/// The action of a one-action transaction that consumes a zero-quantity ephemeral
/// passthrough resource and creates nothing, so its settlement appends no
/// commitment. The zero quantity keeps the action balanced with no created
/// resource to offset it.
fn consume_only_actions(fixture_name: &str) -> Result<Vec<ActionWitnesses>> {
    let (mut consumed, nf_key, _, _) = deterministic_ephemeral_resource(fixture_name, 0)?;
    consumed.quantity = 0;
    let compliance_witness = compliance_witness(
        vec![ResourceWitness::Consumed(ResourceWitnessConsumed {
            resource: consumed,
            cm_merkle_path: MerklePath::empty(),
            nf_key,
        })],
        Scalar::ONE,
    );
    Ok(vec![action_witnesses(
        compliance_witness,
        vec![AppData::default()],
    )?])
}

/// Write the error variants of `fixture` (whose transaction is `tx`) to
/// `out_dir`, each labeled as `fixture` is.
fn write_error_variant_fixtures(
    tx: &adapter::Transaction,
    fixture: &Fixture,
    out_dir: &Path,
) -> Result<()> {
    fs::create_dir_all(out_dir)
        .with_context(|| format!("create error variants dir {}", out_dir.display()))?;
    for (file_name, variant) in error_variant_fixtures(tx, fixture)? {
        let out_path = out_dir.join(file_name);
        fs::write(&out_path, serde_json::to_vec_pretty(&variant)?)
            .with_context(|| format!("write error variant fixture to {}", out_path.display()))?;
    }
    Ok(())
}

/// The error variants of `fixture` (whose transaction is `tx`), each named by
/// its file: `tx` with one part broken, labeled as `fixture` is.
fn error_variant_fixtures(
    tx: &adapter::Transaction,
    fixture: &Fixture,
) -> Result<Vec<(&'static str, Fixture)>> {
    let mut variants = Vec::new();
    let mut push = |file_name, variant_tx: &adapter::Transaction| {
        let variant = Fixture::new(
            fixture.name.clone(),
            fixture.aggregation_proof_type,
            fixture.selector.clone(),
            variant_tx,
            None,
        );
        variants.push((file_name, variant));
    };

    {
        let mut wrong_root = tx.clone();
        wrong_root
            .actions
            .get_mut(0)
            .and_then(|a| a.resources.iter_mut().find(|r| r.consumed))
            .ok_or_else(|| anyhow!("the first action consumes no resource"))?
            .commitment_tree_root = [1u8; 32];
        push("wrong_root.json", &wrong_root);
    }

    {
        // pa-evm's RiscZeroProofTooShort: an aggregation proof shorter than
        // a selector.
        let mut short_proof = tx.clone();
        short_proof.aggregation_proof.truncate(3);
        push("short_proof.json", &short_proof);
    }

    {
        // The fixture's own selector, so the adapter's selector check passes,
        // followed by bytes that do not decode as a seal.
        let mut garbage = tx.clone();
        garbage.aggregation_proof = [seal_selector(tx)?.to_vec(), vec![0xDE; 60]].concat();
        push("garbage_proof.json", &garbage);
    }

    {
        // A well-formed seal under another selector than the fixture's (its
        // first four bytes flipped): the adapter refuses it before it decodes
        // or verifies the seal.
        let mut wrong_selector = tx.clone();
        wrong_selector
            .aggregation_proof
            .get_mut(..4)
            .context("aggregation proof shorter than a selector")?
            .iter_mut()
            .for_each(|byte| *byte = !*byte);
        push("wrong_selector.json", &wrong_selector);
    }

    {
        // A well-formed seal under the fixture's own selector whose proof
        // point pi_c is corrupted: it decodes and routes to the verifier,
        // which must reject it. pi_c[0] lies in the claim digest a mock seal
        // carries, so the mock verifier rejects it as the Groth16 one does.
        let mut corrupt_seal = tx.clone();
        let mut seal = Seal::try_from_slice(&corrupt_seal.aggregation_proof)
            .context("decode Seal from aggregation proof bytes")?;
        seal.proof.pi_c[0] ^= 0xff;
        corrupt_seal.aggregation_proof =
            borsh::to_vec(&seal).context("serialize corrupted Seal")?;
        push("corrupt_seal.json", &corrupt_seal);
    }

    {
        let mut zero_action = tx.clone();
        zero_action.actions = Vec::new();
        push("zero_action.json", &zero_action);
    }

    {
        // The transaction claiming a kind tree that is neither the empty
        // one nor any deployment's: the adapter refuses its root before it
        // verifies the proof.
        let mut foreign_kind_tree = tx.clone();
        foreign_kind_tree.kind_tree_root = [0x4b; 32];
        push("foreign_kind_tree.json", &foreign_kind_tree);
    }

    {
        // The delta witness the fixture was signed with in place of its
        // proof: 32 bytes, no 65-byte signature, pa-evm's
        // ECDSAInvalidSignatureLength.
        let mut witness_delta = tx.clone();
        witness_delta.delta_proof = Scalar::ONE.to_bytes().to_vec();
        push("witness_delta.json", &witness_delta);
    }

    Ok(variants)
}

impl Fixture {
    /// The fixture of `tx` (and of `tampered`, its tag-tampered clone, when
    /// given): their Borsh encodings and the nullifiers, created commitments
    /// and historical roots of `tx`, all base64.
    fn new(
        name: String,
        aggregation_proof_type: &'static str,
        selector: String,
        tx: &adapter::Transaction,
        tampered: Option<&adapter::Transaction>,
    ) -> Self {
        let resources = settled_resources(tx);
        Fixture {
            name,
            format: FIXTURE_FORMAT,
            aggregation_strategy: "batch",
            aggregation_proof_type,
            selector,
            tx_b64: BASE64.encode(encoded(tx)),
            tx_tampered_b64: tampered.map(|t| BASE64.encode(encoded(t))),
            consumed_nullifiers_b64: resources
                .nullifiers
                .iter()
                .map(|nf| BASE64.encode(nf))
                .collect(),
            created_commitments_b64: resources
                .created
                .iter()
                .map(|cm| BASE64.encode(cm))
                .collect(),
            historical_roots_b64: resources
                .consumed_roots
                .iter()
                .filter(|root| **root != <[u8; 32]>::from(INITIAL_ROOT))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|root| BASE64.encode(root))
                .collect(),
        }
    }
}

/// A fixture's label, from its seal's selector: the proof type ("mock" for
/// the localnet mock verifier's selector, "groth16" otherwise) and the
/// selector as "0x" + hex.
fn seal_label(settled: &adapter::Transaction) -> Result<(&'static str, String)> {
    let selector = seal_selector(settled).context("extract selector from proof")?;
    let proof_type = if selector == MOCK_SELECTOR {
        "mock"
    } else {
        "groth16"
    };
    Ok((proof_type, format!("0x{}", hex::encode(selector))))
}

/// Convert the transaction to the adapter's, serialize it (and a tampered
/// clone), extract nullifiers/selector/historical roots, and write the
/// resulting `Fixture` JSON under `name`. Returns the fixture and the
/// adapter's transaction.
fn finalize_and_write_fixture(
    tx: &Transaction,
    out_path: &Path,
    name: String,
) -> Result<(Fixture, adapter::Transaction)> {
    // The client crate's conversion: the local prover's mock receipts become
    // mock seals for the localnet mock verifier, real Groth16 receipts arm's
    // seal.
    let settled = timed_phase("convert", || {
        adapter::Transaction::try_from(tx).map_err(|e| anyhow!("convert the transaction: {e}"))
    })?;

    let fixture = timed_phase("derive_fixture_fields", || {
        eprintln!("  {} bytes", encoded(&settled).len());
        let mut tampered = settled.clone();
        mutate_tag_keep_structure(&mut tampered)?;
        let (proof_type, selector) = seal_label(&settled)?;
        eprintln!("  selector: {selector}");
        Ok(Fixture::new(
            name,
            proof_type,
            selector,
            &settled,
            Some(&tampered),
        ))
    })?;

    timed_phase("write_fixture", || {
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create dir {parent:?}"))?;
        }
        fs::write(out_path, serde_json::to_vec_pretty(&fixture)?)
            .with_context(|| format!("write fixture to {}", out_path.display()))?;
        Ok(())
    })?;

    eprintln!("wrote fixture: {}", out_path.display());

    Ok((fixture, settled))
}

/// Build the compliance witness for the historical-root *committer*
/// transaction: consumes a fresh ephemeral resource as usual, but its
/// created resource is genuinely non-ephemeral (`is_ephemeral: false`), so a
/// later transaction can consume it through a real Merkle-inclusion proof
/// rather than the ephemeral-root shortcut. Returns the witness plus the
/// created resource and the nullifier key that unlocks it, both needed to
/// build the consumer transaction afterward. The consumed resource carries
/// the committer fixture's first nonce.
fn build_historical_root_committer_witness(
    committer_name: &str,
) -> Result<(ComplianceWitness, Resource, NullifierKey)> {
    let (consumed_resource, nf_key, _, mut created_resource) =
        deterministic_ephemeral_resource(committer_name, 0)?;
    created_resource.is_ephemeral = false;

    let compliance_witness = single_action_compliance_witness(
        consumed_resource,
        MerklePath::empty(),
        nf_key.clone(),
        created_resource,
        Scalar::ONE,
    );

    Ok((compliance_witness, created_resource, nf_key))
}

/// Build the compliance witness for the historical-root *consumer*
/// transaction: genuinely consumes `committed_resource` (is_ephemeral:
/// false) via `merkle_path`, which must reconstruct the real on-chain root
/// the committer's settlement produced.
fn build_historical_root_consumer_witness(
    committed_resource: Resource,
    committer_nf_key: NullifierKey,
    merkle_path: MerklePath,
) -> Result<ComplianceWitness> {
    let passthrough_vk = PASSTHROUGH_LOGIC_VK;

    let consumed_nf = committed_resource
        .nullifier(&committer_nf_key)
        .map_err(|e| anyhow!("compute consumer's consumed nullifier: {e:?}"))?;

    let output_nf_key = NullifierKey::default();
    let created_resource = Resource {
        logic_ref: passthrough_vk,
        nk_commitment: output_nf_key.commit(),
        quantity: 1,
        is_ephemeral: true,
        nonce: first_created_nonce(consumed_nf)?,
        ..Default::default()
    };

    Ok(single_action_compliance_witness(
        committed_resource,
        merkle_path,
        committer_nf_key,
        created_resource,
        Scalar::ONE,
    ))
}

/// The historical-root consumer's action: spends the resource the committer fixture
/// `committer_name` created, the last of `leaves` (the tree settled before
/// the consumer), through its Merkle path. The root that path reconstructs is
/// a real historical root, never the initial one, so settlement must find
/// its marker.
fn historical_root_consumer_actions(
    committer_name: &str,
    leaves: &[Digest],
) -> Result<Vec<ActionWitnesses>> {
    let (_, committed_resource, committer_nf_key) =
        build_historical_root_committer_witness(committer_name)?;
    let committed_cm = committed_resource.commitment();
    let index = leaves.len().checked_sub(1).ok_or_else(|| {
        anyhow!("the consumer needs the leaves settled before it, the committer's last")
    })?;
    if leaves[index] != committed_cm {
        bail!(
            "the last leaf must be the committer's created commitment {}, found {}",
            hex::encode(committed_cm.as_bytes()),
            hex::encode(leaves[index].as_bytes())
        );
    }
    let (merkle_path, root) = checked_pa_merkle_path(leaves, index)?;
    eprintln!(
        "verified: the committed resource is leaf {index} of {}; root {}",
        leaves.len(),
        hex::encode(root.as_bytes())
    );
    let witness =
        build_historical_root_consumer_witness(committed_resource, committer_nf_key, merkle_path)?;
    Ok(vec![action_witnesses(
        witness,
        vec![AppData::default(); 2],
    )?])
}

fn fmt_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let millis = d.subsec_millis();
    if secs < 60 {
        return format!("{secs}.{millis:03}s");
    }
    let mins = secs / 60;
    let rem = secs % 60;
    if mins < 60 {
        return format!("{mins}m{rem:02}.{millis:03}s");
    }
    let hours = mins / 60;
    let rem_mins = mins % 60;
    format!("{hours}h{rem_mins:02}m{rem:02}.{millis:03}s")
}

fn timed_phase<F, T>(name: &str, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    eprintln!("phase: {name}");
    let start = Instant::now();
    let result = f()?;
    eprintln!("phase done: {name} ({})", fmt_duration(start.elapsed()));
    Ok(result)
}

/// Read a fixture JSON and decode its adapter transaction.
fn load_fixture_tx(path: &Path) -> Result<adapter::Transaction> {
    let raw = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let map: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&raw).context("parsing fixture JSON")?;
    let tx_b64 = map
        .get("tx_b64")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("missing tx_b64 field in {}", path.display()))?;
    let tx_bytes = BASE64.decode(tx_b64).context("decoding tx_b64")?;
    adapter::Transaction::try_from_slice(&tx_bytes).context("decoding the adapter's Transaction")
}

fn dump_fixture(input: &Path) -> Result<()> {
    let tx = load_fixture_tx(input)?;

    eprintln!("Transaction:");
    eprintln!("  kind_tree_root: {}", hex::encode(&tx.kind_tree_root[..4]));
    eprintln!("  actions: {}", tx.actions.len());
    for (ai, action) in tx.actions.iter().enumerate() {
        eprintln!("  Action {ai}:");
        for (ri, resource) in action.resources.iter().enumerate() {
            let (kind, tag) = if resource.consumed {
                ("consumed", "nf")
            } else {
                ("created", "cm")
            };
            eprintln!(
                "    resource {ri} ({kind}): {tag}={:02x}{:02x}..., external_payload={}",
                resource.tag[0],
                resource.tag[1],
                resource.app_data.external_payload.len()
            );
        }
    }
    eprintln!("  delta proof: {} bytes", tx.delta_proof.len());
    eprintln!("  aggregation proof: {} bytes", tx.aggregation_proof.len());
    Ok(())
}

/// Resolve the `Prover` to use: `--mock` is the local mock prover; an
/// explicit `--prover` wins otherwise; with neither, the queue when
/// `QUEUE_BASE_URL` is set, risc0 in-process otherwise (so fixture-gen works
/// out of the box with no queue credentials). Logs the resolved prover.
fn resolve_prover(&ProverArgs { mock, prover }: &ProverArgs) -> Result<Prover> {
    if mock {
        eprintln!("mode: mock (natively constrained, mock seal, selector 0xffffffff)");
        return Ok(Prover::Local(LocalProver::new(JOURNAL_ENCODING)));
    }
    let choice = prover.unwrap_or_else(|| {
        if env::var("QUEUE_BASE_URL").is_ok() {
            ProverChoice::Queue
        } else {
            ProverChoice::Local
        }
    });
    Ok(match choice {
        ProverChoice::Local => {
            eprintln!("prover: local (CPU risc0 prover)");
            Prover::Risc0(Risc0Prover::new(JOURNAL_ENCODING))
        }
        ProverChoice::Queue => {
            let base_url = env::var("QUEUE_BASE_URL")
                .map_err(|_| anyhow!("QUEUE_BASE_URL must be set (workers queue endpoint)"))?;
            let auth_token = env::var("QUEUE_AUTH_TOKEN").map_err(|_| {
                anyhow!("QUEUE_AUTH_TOKEN must be set (workers queue bearer token)")
            })?;
            eprintln!("prover: queue ({base_url})");
            Prover::Queue(QueueProver::new(&base_url, &auth_token, JOURNAL_ENCODING)?)
        }
    })
}

/// Load the kind tree every proving and verification path checks witness
/// kind paths against.
fn load_kind_tree(path: &Path) -> Result<()> {
    init_kind_tree_from_file(path)
        .map_err(|e| anyhow!("load kind tree {}: {e:?}", path.display()))?;
    eprintln!(
        "kind tree: {} (root {})",
        path.display(),
        hex::encode(
            kind_tree_root()
                .ok_or_else(|| anyhow!("kind tree not loaded"))?
                .as_bytes()
        )
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Dump { input } => {
            load_kind_tree(Path::new(KIND_TREE_PATH))?;
            dump_fixture(&input)
        }
        Command::Generate(shape) => generate_fixture(shape).await,
    }
}

async fn generate_fixture(shape: ShapeCommand) -> Result<()> {
    let (ShapeCommand::Batch { generate, .. }
    | ShapeCommand::OutputMismatch { generate }
    | ShapeCommand::ForwarderFail { generate }
    | ShapeCommand::ForwarderSilent { generate }
    | ShapeCommand::ForwarderEmptyOutput { generate }
    | ShapeCommand::ConsumeOnly { generate }
    | ShapeCommand::TransferShape { generate }
    | ShapeCommand::HistoricalRootCommitter { generate }
    | ShapeCommand::HistoricalRootConsumer { generate, .. }) = &shape;
    let GenerateArgs {
        out_path,
        salt,
        prover,
        error_variants,
        kind_tree,
    } = generate;
    load_kind_tree(kind_tree)?;
    let total_start = Instant::now();

    let prover = resolve_prover(prover)?;

    eprintln!("fixture output: {}", out_path.display());
    eprintln!("mode: aggregated (batch Groth16)");
    match &shape {
        ShapeCommand::Batch {
            multi_external_call: true,
            ..
        } => eprintln!("mode: multi-external-call (two external payload blobs)"),
        ShapeCommand::OutputMismatch { .. } => eprintln!(
            "mode: output-mismatch (intentionally wrong expected_output for ForwarderCallOutputMismatch test)"
        ),
        ShapeCommand::ConsumeOnly { .. } => {
            eprintln!("mode: consume-only (one zero-quantity consumed resource, nothing created)")
        }
        ShapeCommand::TransferShape { .. } => eprintln!(
            "mode: transfer-shape ({TRANSFER_SHAPE_ACTIONS} actions, event-emitted payloads, no external calls)"
        ),
        ShapeCommand::HistoricalRootCommitter { .. } => {
            eprintln!("mode: historical-root committer (creates a non-ephemeral resource)")
        }
        ShapeCommand::HistoricalRootConsumer { committer, .. } => eprintln!(
            "mode: historical-root consumer (spends committer {}'s resource)",
            committer.display()
        ),
        ShapeCommand::Batch { .. }
        | ShapeCommand::ForwarderFail { .. }
        | ShapeCommand::ForwarderSilent { .. }
        | ShapeCommand::ForwarderEmptyOutput { .. } => {}
    }
    if let Some(dir) = &error_variants {
        eprintln!("error variants output dir: {}", dir.display());
    }

    eprintln!("phase: build_witnesses");
    let name = fixture_name(out_path, salt.as_deref())?;
    let name = name.as_str();
    let single_action = |mode| external_payload_actions(mode, name);
    let actions = match &shape {
        ShapeCommand::Batch {
            multi_external_call,
            ..
        } => single_action(ForwarderMode::BlockTimeForwarder {
            output_mismatch: false,
            multi_external_call: *multi_external_call,
        })?,
        ShapeCommand::OutputMismatch { .. } => single_action(ForwarderMode::BlockTimeForwarder {
            output_mismatch: true,
            multi_external_call: false,
        })?,
        ShapeCommand::ForwarderFail { .. } => {
            single_action(ForwarderMode::TestForwarder(MODE_FAIL))?
        }
        ShapeCommand::ForwarderSilent { .. } => {
            single_action(ForwarderMode::TestForwarder(MODE_SILENT))?
        }
        ShapeCommand::ForwarderEmptyOutput { .. } => {
            single_action(ForwarderMode::TestForwarder(MODE_EMPTY))?
        }
        ShapeCommand::ConsumeOnly { .. } => consume_only_actions(name)?,
        ShapeCommand::TransferShape { .. } => transfer_shape_actions(name)?,
        ShapeCommand::HistoricalRootCommitter { .. } => {
            let (witness, _, _) = build_historical_root_committer_witness(name)?;
            vec![action_witnesses(witness, vec![AppData::default(); 2])?]
        }
        ShapeCommand::HistoricalRootConsumer { committer, .. } => historical_root_consumer_actions(
            &read_fixture_name(committer)?,
            &settled_resources(&load_fixture_tx(committer)?)
                .created
                .into_iter()
                .map(Digest::from_bytes)
                .collect::<Vec<_>>(),
        )?,
    };

    eprintln!("phase: prove (batch Groth16 aggregation; the expensive step)");
    let prove_start = Instant::now();
    let tx = prover
        .prove(&actions)
        .await
        .context("prove the transaction")?;
    eprintln!(
        "phase done: prove ({})",
        fmt_duration(prove_start.elapsed())
    );

    timed_phase("check_kind_tree", || check_kind_tree(&tx))?;
    timed_phase("verify_delta", || verify_delta(&tx))?;

    let (fixture, settled) = finalize_and_write_fixture(&tx, out_path, name.to_string())?;

    if matches!(shape, ShapeCommand::TransferShape { .. }) {
        check_transfer_shape_wire_size(&fixture.tx_b64)?;
    }

    if let Some(dir) = error_variants.as_deref() {
        timed_phase("write_error_variants", || {
            write_error_variant_fixtures(&settled, &fixture, dir)
        })?;
    }

    eprintln!(
        "wrote fixture: {} (total {})",
        out_path.display(),
        fmt_duration(total_start.elapsed())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arm::aggregation_instance::{ActionAggregated, AggregationResourceInstance};

    fn init_test_kind_tree() {
        init_kind_tree_from_file(Path::new(KIND_TREE_PATH)).expect("load committed kind tree");
    }

    fn synthetic_leaves(n: usize) -> Vec<Digest> {
        (0..n)
            .map(|i| Digest::from_bytes([i as u8 + 1; 32]))
            .collect()
    }

    /// Every leaf's path reconstructs the root the adapter's own `push` and
    /// `current_root` produce, for trees below and above the growth points.
    #[test]
    fn pa_merkle_path_reconstructs_the_adapter_root_for_every_leaf() {
        for n in 1..=12 {
            let leaves = synthetic_leaves(n);
            for i in 0..n {
                checked_pa_merkle_path(&leaves, i)
                    .unwrap_or_else(|e| panic!("leaf {i} of {n}: {e}"));
            }
        }
    }

    /// A salted run names its fixtures apart from the unsalted set and from
    /// every other salt, so their resources never share a nullifier.
    #[test]
    fn salt_sets_the_fixture_name_apart() {
        let path = Path::new("tests/fixtures/batch_groth16.json");
        assert_eq!(fixture_name(path, None).unwrap(), "batch_groth16");
        assert_eq!(
            fixture_name(path, Some("run1")).unwrap(),
            "batch_groth16/run1"
        );
        assert_ne!(
            fixture_nullifier(&fixture_name(path, Some("run1")).unwrap(), 0),
            fixture_nullifier(&fixture_name(path, Some("run2")).unwrap(), 0),
            "two salted runs must not share a nullifier"
        );
    }

    /// Each fixture shape is its own subcommand, and options that belong to
    /// another shape are rejected by the parser.
    #[test]
    fn subcommands_accept_only_their_own_options() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("fixture-gen").chain(args.iter().copied()))
        };
        assert!(parse(&["batch", "--multi-external-call", "out.json"]).is_ok());
        assert!(parse(&[
            "historical-root-consumer",
            "--committer",
            "a.json",
            "out.json"
        ])
        .is_ok());
        for rejected in [
            &["historical-root-consumer", "out.json"][..],
            &["forwarder-fail", "--multi-external-call", "out.json"],
            &["transfer-shape", "--multi-external-call", "out.json"],
            &["batch", "--committer", "a.json", "out.json"],
            &["output-mismatch", "--multi-external-call", "out.json"],
            &[
                "historical-root-consumer",
                "--committer",
                "a.json",
                "--committer",
                "b.json",
                "out.json",
            ],
            &[
                "historical-root-committer",
                "--multi-external-call",
                "out.json",
            ],
            &["batch", "--mock", "--prover", "queue", "out.json"],
            &["batch", "--error-variants", "", "out.json"],
            &[
                "historical-root",
                "--kind-tree",
                "t.json",
                "a.json",
                "b.json",
                "c.json",
            ],
            &["batch"],
        ] {
            assert!(parse(rejected).is_err(), "must reject {rejected:?}");
        }
    }

    /// The committed error variants, in each proof mode, are what the
    /// generator makes of the committed transaction they break, field for
    /// field: the nullifiers, commitments and roots of the variant's own
    /// transaction.
    #[test]
    fn committed_error_variants_are_the_generators() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        for dir in [fixtures.clone(), fixtures.join("mock")] {
            let rejected_path = dir.join("batch_groth16_rejected.json");
            let tx = load_fixture_tx(&rejected_path).unwrap();
            let (proof_type, selector) = seal_label(&tx).unwrap();
            let rejected = Fixture::new(
                "batch_groth16_rejected".to_owned(),
                proof_type,
                selector,
                &tx,
                None,
            );
            for (file_name, variant) in error_variant_fixtures(&tx, &rejected).unwrap() {
                let path = dir.join(file_name);
                let committed: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                assert_eq!(
                    serde_json::to_value(&variant).unwrap(),
                    committed,
                    "{} is not the generator's variant of {}: regenerate it with \
                     ./scripts/dev.sh regen-fixtures <real|mock> --only {file_name}",
                    path.display(),
                    rejected_path.display(),
                );
            }
        }
    }

    fn fixture_nullifier(fixture_name: &str, index: u32) -> Digest {
        let (_, _, nullifier, _) = deterministic_ephemeral_resource(fixture_name, index).unwrap();
        nullifier
    }

    /// A fixture's nullifiers are a function of its name alone: the same name
    /// gives the same nullifier on every run, and different names (or
    /// different resource indices within one fixture) give different ones.
    #[test]
    fn fixture_nullifiers_derive_from_the_fixture_name() {
        assert_eq!(
            fixture_nullifier("batch_groth16", 0),
            fixture_nullifier("batch_groth16", 0),
            "the same fixture name must derive the same nullifier"
        );
        assert_ne!(
            fixture_nullifier("batch_a", 0),
            fixture_nullifier("batch_b", 0),
            "differently named fixtures must not share a nullifier"
        );
        assert_ne!(
            fixture_nullifier("batch_groth16_transfer_shape", 0),
            fixture_nullifier("batch_groth16_transfer_shape", 1),
            "a fixture's resources must not share a nullifier"
        );
    }

    /// A transaction proven as `--mock` proves fixtures: one passthrough
    /// action over ephemeral resources.
    async fn prove_mock_tx(fixture_name: &str) -> Transaction {
        init_test_kind_tree();
        let (consumed, nf_key, _, created) =
            deterministic_ephemeral_resource(fixture_name, 0).unwrap();
        let witness = single_action_compliance_witness(
            consumed,
            MerklePath::empty(),
            nf_key,
            created,
            Scalar::ONE,
        );
        Prover::Local(LocalProver::new(JOURNAL_ENCODING))
            .prove(&[action_witnesses(witness, vec![AppData::default(); 2]).unwrap()])
            .await
            .unwrap()
    }

    /// Set the action's tree root to the root of its tags, as the
    /// aggregation circuit computes it: an aggregated transaction's delta
    /// message is its actions' tree roots.
    fn recompute_action_tree_root(action: &mut ActionAggregated) {
        action.action_tree_root =
            ActionTree::new(action.resource_instances.iter().map(|r| r.tag()).collect())
                .root()
                .unwrap();
    }

    fn first_action(tx: &mut Transaction) -> &mut ActionAggregated {
        &mut tx
            .aggregation
            .as_mut()
            .expect("the transaction is aggregated")
            .instance
            .actions[0]
    }

    /// A mock-proven fixture transaction passes delta verification and the
    /// kind tree check, and converts to the adapter's transaction under the
    /// mock verifier's selector.
    #[tokio::test]
    async fn valid_tx_passes_delta_verification() {
        let tx = prove_mock_tx("valid_tx").await;
        verify_delta(&tx).unwrap();
        check_kind_tree(&tx).unwrap();
        let settled = adapter::Transaction::try_from(&tx).unwrap();
        let (proof_type, selector) = seal_label(&settled).unwrap();
        println!("mock fixture label: {proof_type} {selector}");
        assert_eq!((proof_type, selector.as_str()), ("mock", "0xffffffff"));
    }

    /// Swapping the nullifier and commitment tags changes the action tree
    /// root the delta message is made of, which must invalidate the delta
    /// proof signature.
    #[tokio::test]
    async fn swapped_tags_invalidate_delta_proof() {
        let mut tx = prove_mock_tx("swapped_tags").await;
        verify_delta(&tx).unwrap();

        let [AggregationResourceInstance::Consumed { nullifier, .. }, AggregationResourceInstance::Created { commitment, .. }] =
            &mut first_action(&mut tx).resource_instances[..]
        else {
            panic!("the action is not one consumed, then one created resource");
        };
        std::mem::swap(nullifier, commitment);
        recompute_action_tree_root(first_action(&mut tx));

        let result = verify_delta(&tx);
        println!("swapped nf/cm: {result:?}");
        assert!(result.is_err(), "swapped nf/cm must invalidate delta proof");
    }

    /// Mutating a single delta coordinate must invalidate the delta proof.
    #[tokio::test]
    async fn mutated_delta_x_invalidates_proof() {
        let mut tx = prove_mock_tx("mutated_delta_x").await;
        verify_delta(&tx).unwrap();

        first_action(&mut tx).delta_x[0] ^= 0xFFFFFFFF;

        let result = verify_delta(&tx);
        println!("mutated delta_x: {result:?}");
        assert!(
            result.is_err(),
            "mutated delta_x must invalidate delta proof"
        );
    }

    /// Mutating a nullifier must invalidate the delta proof (changes the message hash).
    #[tokio::test]
    async fn mutated_nullifier_invalidates_delta_proof() {
        let mut tx = prove_mock_tx("mutated_nullifier").await;
        verify_delta(&tx).unwrap();

        let Some(AggregationResourceInstance::Consumed { nullifier, .. }) =
            first_action(&mut tx).resource_instances.first_mut()
        else {
            panic!("the action's first resource is not consumed");
        };
        *nullifier = Digest::from_bytes([0xFF; 32]);
        recompute_action_tree_root(first_action(&mut tx));

        let result = verify_delta(&tx);
        println!("mutated nullifier: {result:?}");
        assert!(
            result.is_err(),
            "mutated nullifier must invalidate delta proof"
        );
    }
}
