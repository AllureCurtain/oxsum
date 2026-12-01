//! Isolated decoder for retained pre-Cala proof artifacts. No live storage.

use doubleentry::{Balanced, Draft, Entry, Hash};

pub(crate) type Source = Entry<Draft, { crate::SCALE }>;
pub(crate) type Verified = Entry<Balanced, { crate::SCALE }>;

pub(crate) fn verify(source: &Source, hash: Hash) -> Result<Verified, ()> {
    source.clone().adopt_verified(hash).map_err(|_| ())
}
