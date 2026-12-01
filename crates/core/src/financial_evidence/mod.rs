//! Shared customer evidence storage; never an authority for available money.
//!
//! Writers use the same customer guard and connection as Cala and domain state.
//! Each append stores only the newly completed Merkle nodes. The stream root,
//! dense position, source identity and all referenced effects commit together.

mod store;

pub(crate) use store::{
    append_in, consistency_on, ensure_stream_in, head_at_on, head_in, head_on, inclusion_on,
};

#[cfg(test)]
pub(crate) use store::inclusion_in;
