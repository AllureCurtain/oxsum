//! Cala accounting authority, scoped to an authorized Business and customer.
//!
//! Domain code retains commercial policy. This module owns the engine unit,
//! account binding and the hook-capable transaction boundary. No engine account
//! or template supplied by an API client constitutes authority.

// P1 foundation is exercised directly; P2/P3 connect every production caller.
#![allow(dead_code, unused_imports)]

mod balances;
mod business_facts;
mod chart;
mod corrections;
mod effects;
mod integrity;
mod operation;
mod reads;
mod reservations;
mod runtime;
mod scope;
mod templates;
mod unit;

pub use operation::FinancialOp;
pub(crate) use runtime::Accounting;
pub(crate) use scope::AccountingScope;
pub(crate) use unit::{UNIT, from_decimal, to_decimal};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod adapter_tests;
