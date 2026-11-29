//! Versioned API spelling of the existing pure Merkle inclusion proof.

use doubleentry::{Hash, InclusionProof};
use serde::{Deserialize, Serialize};

/// Customer evidence proof with the API's camelCase field names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct Inclusion {
    /// Dense evidence position.
    pub leaf_index: u64,
    /// Prefix size of the independently retained head.
    pub tree_size: u64,
    /// Existing Merkle sibling hashes from leaf upward.
    pub path: Vec<Hash>,
}

impl From<InclusionProof> for Inclusion {
    fn from(proof: InclusionProof) -> Self {
        Self {
            leaf_index: proof.leaf_index,
            tree_size: proof.tree_size,
            path: proof.path,
        }
    }
}

impl From<Inclusion> for InclusionProof {
    fn from(proof: Inclusion) -> Self {
        Self {
            leaf_index: proof.leaf_index,
            tree_size: proof.tree_size,
            path: proof.path,
        }
    }
}
