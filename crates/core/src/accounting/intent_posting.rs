//! Match domain intent to one server-owned template before posting actual effects.

use std::collections::BTreeMap;

use doubleentry::Hash;
use doubleentry::canonical::CanonicalWriter;
use oxsum_verify::accounting::{Direction, Layer, Purpose, Source};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::effects::EffectReceipt;
use super::intent::{Intent, IntentLeg};
use super::{Accounting, AccountingScope, Action, FinancialOp, runtime};
use crate::WalletError;

type Shape = BTreeMap<(Purpose, Layer, Direction), i64>;
fn shape<'a>(legs: impl Iterator<Item = &'a IntentLeg>) -> Result<Shape, WalletError> {
    let mut shape = Shape::new();
    for leg in legs {
        let total = shape
            .entry((leg.purpose, leg.layer, leg.direction))
            .or_default();
        *total = total
            .checked_add(leg.minor)
            .ok_or_else(|| runtime::fault("intent sum overflow"))?;
    }
    Ok(shape)
}

impl Intent {
    /// The fingerprint binds exact intent, not an inferred current balance.
    pub(super) fn source(&self, action: Action) -> Result<Source, WalletError> {
        let mut writer = CanonicalWriter::new();
        writer
            .str("oxsum/financial-intent/v1")
            .str(action.code())
            .fixed(self.facts.digest().map_err(runtime::fault)?.as_bytes());
        for ((purpose, layer, direction), minor) in shape(self.legs.iter())? {
            writer
                .u8(purpose as u8)
                .u8(layer as u8)
                .u8(direction as u8)
                .i64(minor);
        }
        Ok(Source::new(
            "wallet".into(),
            Uuid::new_v5(&Uuid::NAMESPACE_URL, self.facts.source_key.as_bytes()),
            action.code().into(),
            0,
            Hash::from_bytes(Sha256::digest(writer.finish()).into()),
        ))
    }

    pub(super) fn amounts(&self, action: Action) -> Result<BTreeMap<String, i64>, WalletError> {
        self.validate()?;
        let shape = shape(self.legs.iter())?;
        let legs = action.legs();
        let mut amounts = BTreeMap::new();
        for leg in &legs {
            if amounts.contains_key(leg.amount) {
                continue;
            }
            // Resolve a parameter by an account/direction that belongs only to
            // that parameter. Shared counterparts cannot establish its split.
            let candidate = legs
                .iter()
                .find(|candidate| {
                    candidate.amount == leg.amount
                        && legs.iter().all(|other| {
                            (other.purpose, other.layer, other.direction)
                                != (candidate.purpose, candidate.layer, candidate.direction)
                                || other.amount == candidate.amount
                        })
                })
                .ok_or_else(|| runtime::fault("template amount lacks a distinct source leg"))?;
            let value = shape
                .get(&(candidate.purpose, candidate.layer, candidate.direction))
                .copied()
                .unwrap_or(0);
            amounts.insert(leg.amount.into(), value);
        }
        action.validate(&amounts)?;
        let expected = legs
            .iter()
            .map(|leg| IntentLeg {
                purpose: leg.purpose,
                valid_binding: true,
                layer: leg.layer,
                direction: leg.direction,
                minor: amounts[leg.amount],
            })
            .filter(|leg| leg.minor > 0)
            .collect::<Vec<_>>();
        if shape != self::shape(expected.iter())? {
            return Err(runtime::fault(
                "intent differs from permitted template shape",
            ));
        }
        Ok(amounts)
    }
}

impl Accounting {
    pub(crate) async fn post_intent_in(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        intent: Intent,
    ) -> Result<EffectReceipt, WalletError> {
        let result = self.post_intent_inner(op, scope, intent).await;
        if result.is_err() {
            op.poison();
        }
        result
    }
    async fn post_intent_inner(
        &self,
        op: &mut FinancialOp,
        scope: AccountingScope,
        intent: Intent,
    ) -> Result<EffectReceipt, WalletError> {
        intent.validate()?;
        if *intent.event_id.as_uuid() != scope.event_id(&intent.facts.source_key) {
            return Err(runtime::fault(
                "intent event identity is not customer scoped",
            ));
        }
        if let Some(kind) = intent.marker {
            return self.marker_in(op, scope, intent, kind).await;
        }
        let action = intent
            .action
            .ok_or_else(|| runtime::fault("domain did not select an accounting action"))?;
        let mut source = intent.source(action)?;
        let amounts = intent.amounts(action)?;
        if action == Action::Reserve {
            source.action = "reserve".into();
            return self
                .reserve_in(
                    op,
                    scope,
                    &source,
                    super::reservations::Pools {
                        promo: amounts["promo"],
                        bonus: amounts["bonus"],
                        wallet: amounts["wallet"],
                        credit: amounts["credit"],
                    },
                    intent.on,
                    &intent.facts,
                    vec![],
                )
                .await;
        }
        if action == Action::Settle {
            let key = intent
                .reservation
                .as_ref()
                .ok_or_else(|| runtime::fault("closure lacks original hold key"))?;
            source.id = Uuid::new_v5(&Uuid::NAMESPACE_URL, key.as_bytes());
            source.action = "settle".into();
            let (_, original) = self
                .reservation_in(op, scope, &source.kind, source.id)
                .await?;
            if [
                original.promo,
                original.bonus,
                original.wallet,
                original.credit,
            ] != [
                amounts["promo_held"],
                amounts["bonus_held"],
                amounts["wallet_held"],
                amounts["credit_held"],
            ] {
                return Err(runtime::fault("closure differs from original hold pools"));
            }
            let total = [
                "promo_charged",
                "bonus_charged",
                "wallet_charged",
                "credit_charged",
            ]
            .into_iter()
            .try_fold(0i64, |total, name| total.checked_add(amounts[name]))
            .ok_or_else(|| runtime::fault("charge overflow"))?;
            let charged = original.charge(total)?;
            if [charged.promo, charged.bonus, charged.wallet, charged.credit]
                != [
                    amounts["promo_charged"],
                    amounts["bonus_charged"],
                    amounts["wallet_charged"],
                    amounts["credit_charged"],
                ]
            {
                return Err(runtime::fault("closure changes original pool priority"));
            }
            return self
                .settle_in(op, scope, &source, total, intent.on, &intent.facts, vec![])
                .await;
        }
        if action == Action::RequestCorrection {
            let facts: serde_json::Value =
                serde_json::from_str(&intent.facts.description).map_err(runtime::fault)?;
            let original = facts["sourceEntryId"]
                .as_str()
                .ok_or_else(|| runtime::fault("missing correction source"))?
                .parse()
                .map_err(runtime::fault)?;
            let hash = Hash::parse_hex(
                facts["sourceHash"]
                    .as_str()
                    .ok_or_else(|| runtime::fault("missing correction hash"))?,
            )
            .map_err(runtime::fault)?;
            source.action = "correct-request".into();
            return self
                .correct_request_in(
                    op,
                    scope,
                    &source,
                    original,
                    hash,
                    amounts["wallet"],
                    intent.on,
                    &intent.facts,
                )
                .await;
        }
        self.post_in(
            op,
            scope,
            &source,
            action,
            &amounts,
            intent.on,
            &intent.facts,
            vec![],
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_template_parameter_is_recoverable_without_guessing_a_shared_counterpart() {
        for action in super::super::templates::ACTIONS {
            let legs = action.legs();
            for leg in &legs {
                assert!(
                    legs.iter().any(|candidate| candidate.amount == leg.amount
                        && legs
                            .iter()
                            .all(|other| (other.purpose, other.layer, other.direction)
                                != (candidate.purpose, candidate.layer, candidate.direction)
                                || other.amount == candidate.amount)),
                    "{}: {}",
                    action.code(),
                    leg.amount
                );
            }
        }
    }
}
