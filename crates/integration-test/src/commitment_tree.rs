//! The adapter's commitment tree as pa-testkit's `FrontierCommitmentTree`,
//! and the commitments the harness's settlements created.

use anoma_pa_solana_client::generated::protocol_adapter::accounts::PAStateAccount;
use anoma_pa_testkit::commitment_tree::FrontierCommitmentTree;
use anoma_rm_risc0::Digest;
use anoma_rm_risc0::merkle_path::MerklePath;
use anyhow::Context;

/// The tree the adapter's state holds: its commitment count and its frontier,
/// one node per level of the tree at that count.
pub fn from_state(state: &PAStateAccount) -> anyhow::Result<FrontierCommitmentTree> {
    let count = usize::try_from(state.next_index).context("the commitment count exceeds usize")?;
    let sides = state
        .frontier
        .iter()
        .map(|side| Digest::from_bytes(*side))
        .collect();
    FrontierCommitmentTree::new(count, sides)
}

/// The tree `state` holds, checked to give the root the adapter stores.
pub(crate) fn checked_from_state(state: &PAStateAccount) -> anyhow::Result<FrontierCommitmentTree> {
    let tree = from_state(state)?;
    let root = tree.root();
    anyhow::ensure!(
        root.as_bytes() == state.root,
        "the tree gives the root {root}, the adapter stores {}",
        Digest::from_bytes(state.root)
    );
    Ok(tree)
}

/// The commitments the harness's settlements created, and a path to each.
/// The adapter stores only its tree's frontier, so the harness keeps the
/// leaves it adds, in one tree per run of its settlements that no other
/// submitter's settlement interrupted. A path in an earlier run's tree leads
/// to the root the adapter held when that run ended: one of its historical
/// roots, which a transaction consumes against as it does the latest.
#[derive(Clone, Debug)]
pub struct SettledCommitments {
    /// The tree the harness's next settlement adds to.
    current: FrontierCommitmentTree,
    /// The trees of the earlier runs, oldest first.
    earlier: Vec<FrontierCommitmentTree>,
}

impl SettledCommitments {
    /// None yet, on the tree `state` holds.
    pub fn new(state: &PAStateAccount) -> anyhow::Result<Self> {
        Ok(Self {
            current: checked_from_state(state)?,
            earlier: Vec::new(),
        })
    }

    /// None yet, on an empty tree.
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            current: FrontierCommitmentTree::new(0, Vec::new()).unwrap(),
            earlier: Vec::new(),
        }
    }

    /// Follows the adapter to `state`, which a settlement is about to build
    /// on: when another submitter's settlement changed the root since the
    /// harness's last one, a new run starts from `state`.
    pub(crate) fn catch_up(&mut self, state: &PAStateAccount) -> anyhow::Result<()> {
        if self.current.root().as_bytes() != state.root {
            let next = checked_from_state(state)?;
            self.earlier
                .push(std::mem::replace(&mut self.current, next));
        }
        Ok(())
    }

    /// Adds the commitments a harness settlement created, in order.
    pub(crate) fn add(&mut self, commitments: impl IntoIterator<Item = Digest>) {
        self.current.add(commitments);
    }

    /// The root after the harness's last settlement.
    pub fn root(&self) -> Digest {
        self.current.root()
    }

    /// The path to `leaf`, which a harness settlement created, from the root
    /// its run's tree ends at.
    pub fn path_to(&self, leaf: Digest) -> anyhow::Result<MerklePath> {
        std::iter::once(&self.current)
            .chain(self.earlier.iter().rev())
            .find_map(|tree| tree.path_to(leaf).ok())
            .context("no settlement of the harness's created this commitment")
    }
}
