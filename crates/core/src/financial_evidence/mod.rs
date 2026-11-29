//! Shared customer evidence storage; never an authority for available money.
//!
//! Writers use the same customer guard and connection as Cala and domain state.
//! Each append stores only the newly completed Merkle nodes. The stream root,
//! dense position, source identity and all referenced effects commit together.

// P1 foundation is tested before the production proof consumers switch in P2/P3.
#![allow(dead_code, unused_imports)]

mod store;

pub(crate) use store::{
    append_in, consistency_on, ensure_stream_in, head_at_on, head_in, head_on, inclusion_in,
    inclusion_on,
};
