//! Derived admission totals maintained in the posting's own commit.
//!
//! Admission budget and concurrency reads must reflect the books exactly, but
//! aggregating a customer's evidence history per key costs milliseconds once
//! the history grows — inside the serialized financial guard, that is queue
//! time every other request pays (screening v9). The writer here projects the
//! same quantities the scan computes: pending/settled net minor per actor over
//! the spendable accounts, and the per-event open-hold counters. Because the
//! upsert rides the posting's own transaction, the projection cannot drift
//! from the actual entries; the scan SQL remains in `wallet/keys.rs` as the
//! equivalence oracle the tests compare against.

use oxsum_verify::accounting::{Direction, Layer, Purpose, Transaction};
use sqlx::PgConnection;
use time::Date;

use super::AccountingScope;
use super::runtime::{self, Accounting};
use crate::WalletError;

impl Accounting {
    /// Project one committed event's contribution to the admission counters.
    /// `transactions` holds the actual entries just posted and verified; the
    /// attribution is the facts actor, exactly what the scan correlates on.
    /// An unattributed or zero-effect event projects nothing, matching the
    /// scan's actor filter and its per-event thresholds.
    pub(crate) async fn project_admission_in(
        &self,
        connection: &mut PgConnection,
        scope: AccountingScope,
        transactions: &[Transaction],
        actor: Option<&str>,
        on: Date,
    ) -> Result<(), WalletError> {
        let Some(actor) = actor else {
            return Ok(());
        };
        // Scan semantics, mirrored exactly:
        // - committed nets debit-positive over wallet/bonus/credit accounts,
        //   split by layer so reads can date-filter settled entries while
        //   always counting pending ones;
        // - an event is an open debit/credit when its *aggregate* pending
        //   amount over wallet/bonus/promo/credit crosses zero — settle events
        //   carry both directions yet net out, so the counters below move per
        //   event, not per entry.
        let committed_index = |purpose: Purpose| {
            matches!(
                purpose,
                Purpose::Wallet | Purpose::Bonus | Purpose::CreditLine
            )
        };
        let hold_index = |purpose: Purpose| committed_index(purpose) || purpose == Purpose::Promo;
        let mut committed_pending = 0i64;
        let mut committed_settled = 0i64;
        let mut pending_debit = 0i64;
        let mut pending_credit = 0i64;
        for entry in transactions.iter().flat_map(|tx| &tx.entries) {
            let signed = match entry.direction {
                Direction::Debit => entry.minor,
                // Validated wire data carries only debit or credit; any future
                // variant is not a positive contribution either way.
                _ => -entry.minor,
            };
            if committed_index(entry.purpose) {
                match entry.layer {
                    Layer::Pending => {
                        committed_pending = committed_pending
                            .checked_add(signed)
                            .ok_or_else(|| runtime::fault("projection overflow"))?;
                    }
                    // The scan's windowed half counts every non-pending layer;
                    // no template posts encumbrance today, but the projection
                    // mirrors the scan rather than relying on that reachability.
                    _ => {
                        committed_settled = committed_settled
                            .checked_add(signed)
                            .ok_or_else(|| runtime::fault("projection overflow"))?;
                    }
                }
            }
            if hold_index(entry.purpose) && entry.layer == Layer::Pending {
                match entry.direction {
                    Direction::Debit => {
                        pending_debit = pending_debit
                            .checked_add(entry.minor)
                            .ok_or_else(|| runtime::fault("projection overflow"))?;
                    }
                    Direction::Credit => {
                        pending_credit = pending_credit
                            .checked_add(entry.minor)
                            .ok_or_else(|| runtime::fault("projection overflow"))?;
                    }
                    _ => {}
                }
            }
        }
        if committed_pending == 0
            && committed_settled == 0
            && pending_debit == 0
            && pending_credit == 0
        {
            return Ok(());
        }
        let debit_events = i64::from(pending_debit > 0);
        let credit_events = i64::from(pending_credit > 0);
        // One round trip for both upserts: the daily bucket carries the
        // settled windowed part, the single-row counters carry the parts the
        // scan never date-filters (screening v9).
        sqlx::query(
            "WITH daily AS ( \
                INSERT INTO oxsum.key_admission_daily (business_id,customer_id,actor,booking_date,settled_net_minor) \
                VALUES ($1,$2,$3,$4,$5) \
                ON CONFLICT (business_id,customer_id,actor,booking_date) \
                DO UPDATE SET settled_net_minor = oxsum.key_admission_daily.settled_net_minor + EXCLUDED.settled_net_minor \
            ) \
            INSERT INTO oxsum.key_admission_holds (business_id,customer_id,actor,pending_net_minor,open_debit_events,open_credit_events) \
            VALUES ($1,$2,$3,$6,$7,$8) \
            ON CONFLICT (business_id,customer_id,actor) \
            DO UPDATE SET pending_net_minor = oxsum.key_admission_holds.pending_net_minor + EXCLUDED.pending_net_minor, \
                open_debit_events = oxsum.key_admission_holds.open_debit_events + EXCLUDED.open_debit_events, \
                open_credit_events = oxsum.key_admission_holds.open_credit_events + EXCLUDED.open_credit_events",
        )
        .bind(scope.business)
        .bind(scope.customer)
        .bind(actor)
        .bind(on)
        .bind(committed_settled)
        .bind(committed_pending)
        .bind(debit_events)
        .bind(credit_events)
        .execute(connection)
        .await?;
        Ok(())
    }
}
