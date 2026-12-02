//! Cala accounting authority, scoped to an authorized Business and customer.
//!
//! Domain code retains commercial policy. This module owns the engine unit,
//! account binding and the hook-capable transaction boundary. No engine account
//! or template supplied by an API client constitutes authority.

mod balances;
mod business_facts;
mod chart;
mod corrections;
mod customer_store;
mod effects;
mod integrity;
mod intent;
mod intent_posting;
mod lifecycle;
mod markers;
mod operation;
mod periods;
mod projection;
pub(crate) mod queue;
mod reads;
mod reservations;
mod runtime;
mod scope;
mod templates;
mod unit;

#[cfg(feature = "test-fixtures")]
pub mod test_fixtures;

pub(crate) use customer_store::{CustomerStore, StoredEvent};
pub(crate) use intent::{Intent, IntentLeg};
pub(crate) use lifecycle::ProcessAccounting;
pub use operation::FinancialOp;
pub(crate) use runtime::Accounting;
pub(crate) use scope::AccountingScope;
pub(crate) use templates::Action;
pub(crate) use unit::{UNIT, from_decimal, to_decimal};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod adapter_tests;

pub(crate) fn purpose_at(index: u32) -> Option<oxsum_verify::accounting::Purpose> {
    chart::CHART
        .get(index as usize)
        .map(|definition| definition.purpose)
}

#[cfg(test)]
mod commercial_tests;

#[cfg(test)]
mod lifecycle_tests;
