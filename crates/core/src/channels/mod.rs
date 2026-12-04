//! Channels and their prices: what a gateway request relays to, and what it is charged by.
//!
//! A channel is an OpenAI-compatible upstream plus the models it serves. Every model carries a price
//! per million tokens and an output ceiling, and every price change appends a version instead of
//! overwriting one — the table is append-only, and a trigger enforces it. A request resolves the
//! version in force *when it starts* and carries it to the settlement, so a price change lands on
//! later requests only: a turn already in flight and a bill already written keep the version they
//! were priced by (docs/product.md, "Channels and prices").
//!
//! The upstream credential is stored sealed with AES-256-GCM under `OXSUM_SECRET_KEY`
//! ([`SecretKey`]): the database holds a nonce and a ciphertext, never the key, and a dump of
//! `oxsum.channels` cannot call upstream.

mod aliases;
mod bootstrap;
mod catalog;
mod cloud;
mod management;
mod prices;
mod resolution;
mod secrets;
mod selection;
mod types;
mod validation;

#[cfg(test)]
mod tests;
pub use cloud::{
    AzureResourceType, BedrockEndpointPreference, CLOUD_PROVIDER_KEY, CloudProviderConfig,
};
pub use prices::price_row;
pub(crate) use prices::{append_price_in, event_price, price_from_row, prices_in};
pub(crate) use secrets::{LAST4, lock_configuration};
pub use secrets::{MAX_WEIGHT, SecretKey};
pub use selection::route_order;
pub use types::{CatalogModel, Channel, ModelAlias, ModelPrice, ProbeChannel, Serving};
pub(crate) use validation::{base_url_of, channel_name, credential_text, last_chars, model_name};
