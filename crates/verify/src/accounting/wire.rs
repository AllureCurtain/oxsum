//! API spellings for existing Merkle primitives; canonical hashing is unchanged.

use doubleentry::{ConsistencyProof, Hash};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Consistency {
    old_size: u64,
    new_size: u64,
    path: Vec<Hash>,
}

pub(super) mod inclusion {
    use super::super::Inclusion;
    use doubleentry::InclusionProof;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &InclusionProof,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        Inclusion::from(value.clone()).serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<InclusionProof, D::Error> {
        Inclusion::deserialize(deserializer).map(Into::into)
    }
}

pub(super) mod optional_consistency {
    use super::{Consistency, ConsistencyProof};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<ConsistencyProof>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value
            .as_ref()
            .map(|proof| Consistency {
                old_size: proof.old_size,
                new_size: proof.new_size,
                path: proof.path.clone(),
            })
            .serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<ConsistencyProof>, D::Error> {
        Option::<Consistency>::deserialize(deserializer).map(|value| {
            value.map(|proof| ConsistencyProof {
                old_size: proof.old_size,
                new_size: proof.new_size,
                path: proof.path,
            })
        })
    }
}
