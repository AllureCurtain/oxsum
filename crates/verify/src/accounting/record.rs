//! Canonical records, retained scope and Merkle inclusion checks.

use doubleentry::{Hash, InclusionProof, TreeHead};
use uuid::Uuid;

use super::{Error, Record, encoding, validation};

impl Record {
    /// Canonical fixed-width/length-prefixed encoding after semantic validation.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        validation::validate(self)?;
        Ok(encoding::encode(self))
    }

    /// SHA-256 over the length-prefixed protocol domain and canonical bytes.
    pub fn content_hash(&self) -> Result<Hash, Error> {
        encoding::digest(self)
    }

    /// Unambiguous origin for this fresh deployment and customer generation.
    pub fn origin(&self) -> String {
        format!(
            "oxsum/accounting/{}/{}/{}/{}",
            self.context.deployment_id,
            self.context.business_id,
            self.context.customer_id,
            self.context.generation
        )
    }
}

/// Verify canonical facts, independently retained identity/hash, and inclusion.
/// Signature/trust and full-history arithmetic are deliberately separate checks.
pub fn verify_record(
    record: &Record,
    expected_origin: &str,
    expected_customer: Uuid,
    expected_hash: Hash,
    proof: &InclusionProof,
    head: &TreeHead,
) -> Result<(), Error> {
    if record.context.customer_id != expected_customer || record.origin() != expected_origin {
        return Err(Error::WrongScope);
    }
    if record.content_hash()? != expected_hash {
        return Err(Error::Digest);
    }
    // An inclusion proof for the same bytes at another position is not this
    // record: the position itself is committed in the canonical record.
    if proof.leaf_index != record.context.position || !proof.verify(&expected_hash, head) {
        return Err(Error::Inclusion);
    }
    Ok(())
}
