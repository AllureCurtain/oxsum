//! Exact reads of Cala's authoritative balances, never an independent accumulator.

use cala_ledger::balance::BalanceSnapshot;
use oxsum_verify::accounting::Purpose;
use sqlx::PgConnection;

use super::runtime::{self, Accounting};
use super::{AccountingScope, chart, from_decimal};
use crate::WalletError;

/// Credit-normal spendable state: settled, reserved pending and available.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PoolBalance {
    pub(crate) settled: i64,
    pub(crate) reserved: i64,
    pub(crate) available: i64,
}

impl Accounting {
    pub(crate) async fn balance_in(
        &self,
        connection: &mut PgConnection,
        scope: AccountingScope,
        purpose: Purpose,
    ) -> Result<PoolBalance, WalletError> {
        let row:Option<Option<serde_json::Value>>=sqlx::query_scalar("SELECT b.latest_values FROM oxsum.accounting_accounts a LEFT JOIN public.cala_current_balances b ON b.account_id=a.account_id AND b.journal_id=a.journal_id AND b.currency=a.unit WHERE a.business_id=$1 AND a.customer_id=$2 AND a.account_id=$3 AND a.journal_id=$4 AND a.unit='OXSUM_CREDIT_MINOR'")
            .bind(scope.business).bind(scope.customer).bind(Self::account(scope,purpose)).bind(scope.journal).fetch_optional(connection).await?;
        let Some(value) = row.ok_or_else(|| runtime::fault("missing scoped account"))? else {
            return Ok(PoolBalance::default());
        };
        let snapshot: BalanceSnapshot = serde_json::from_value(value).map_err(runtime::fault)?;
        if uuid::Uuid::from(snapshot.account_id) != Self::account(scope, purpose)
            || uuid::Uuid::from(snapshot.journal_id) != scope.journal
            || snapshot.currency != super::UNIT
        {
            return Err(runtime::fault("foreign engine balance"));
        }
        let settled = from_decimal(
            snapshot
                .settled
                .cr_balance
                .checked_sub(snapshot.settled.dr_balance)
                .ok_or_else(|| runtime::fault("engine balance overflow"))?,
        )?;
        let reserved = from_decimal(
            snapshot
                .pending
                .dr_balance
                .checked_sub(snapshot.pending.cr_balance)
                .ok_or_else(|| runtime::fault("engine pending overflow"))?,
        )?;
        let available = settled
            .checked_sub(reserved)
            .ok_or_else(|| runtime::fault("available credit overflow"))?;
        Ok(PoolBalance {
            settled,
            reserved,
            available,
        })
    }

    /// One balance row parsed and scope-verified, shared by the single and
    /// batched readers.
    fn parse_balance(
        &self,
        scope: AccountingScope,
        purpose: Purpose,
        value: serde_json::Value,
    ) -> Result<PoolBalance, WalletError> {
        let snapshot: BalanceSnapshot = serde_json::from_value(value).map_err(runtime::fault)?;
        if uuid::Uuid::from(snapshot.account_id) != Self::account(scope, purpose)
            || uuid::Uuid::from(snapshot.journal_id) != scope.journal
            || snapshot.currency != super::UNIT
        {
            return Err(runtime::fault("foreign engine balance"));
        }
        let settled = from_decimal(
            snapshot
                .settled
                .cr_balance
                .checked_sub(snapshot.settled.dr_balance)
                .ok_or_else(|| runtime::fault("engine balance overflow"))?,
        )?;
        let reserved = from_decimal(
            snapshot
                .pending
                .dr_balance
                .checked_sub(snapshot.pending.cr_balance)
                .ok_or_else(|| runtime::fault("engine pending overflow"))?,
        )?;
        let available = settled
            .checked_sub(reserved)
            .ok_or_else(|| runtime::fault("available credit overflow"))?;
        Ok(PoolBalance {
            settled,
            reserved,
            available,
        })
    }

    pub(super) async fn assert_invariants_in(
        &self,
        connection: &mut PgConnection,
        scope: AccountingScope,
    ) -> Result<(), WalletError> {
        // Every needed purpose in one round trip: six sequential fetches cost
        // more connection time than the posting itself under a hot customer's
        // serialized guard (screening v9). Missing rows read as zero balances,
        // exactly like `balance_in`.
        let purposes: Vec<Purpose> = chart::CHART
            .iter()
            .filter(|definition| definition.spendable)
            .map(|definition| definition.purpose)
            .chain([Purpose::Facility, Purpose::CreditLine])
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let accounts: Vec<uuid::Uuid> = purposes
            .iter()
            .map(|purpose| Self::account(scope, *purpose))
            .collect();
        let rows: Vec<(uuid::Uuid, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT a.account_id, b.latest_values FROM oxsum.accounting_accounts a \
             LEFT JOIN public.cala_current_balances b ON b.account_id=a.account_id \
             AND b.journal_id=a.journal_id AND b.currency=a.unit \
             WHERE a.business_id=$1 AND a.customer_id=$2 AND a.account_id=ANY($3) \
             AND a.journal_id=$4 AND a.unit='OXSUM_CREDIT_MINOR'",
        )
        .bind(scope.business)
        .bind(scope.customer)
        .bind(&accounts)
        .bind(scope.journal)
        .fetch_all(connection)
        .await?;
        let mut balances = std::collections::BTreeMap::new();
        for (account, value) in rows {
            let purpose = *chart::CHART
                .iter()
                .find(|definition| Self::account(scope, definition.purpose) == account)
                .map(|definition| &definition.purpose)
                .ok_or_else(|| runtime::fault("unscoped invariant account"))?;
            let state = match value {
                Some(value) => self.parse_balance(scope, purpose, value)?,
                None => PoolBalance::default(),
            };
            balances.insert(purpose, state);
        }
        if balances.len() != purposes.len() {
            return Err(runtime::fault("missing scoped account"));
        }
        for purpose in chart::CHART
            .iter()
            .filter(|definition| definition.spendable)
            .map(|definition| definition.purpose)
        {
            let state = balances.get(&purpose).copied().unwrap_or_default();
            if state.settled < 0 || state.reserved < 0 || state.available < 0 {
                return Err(runtime::fault(
                    "settled/pending reservation invariant violated",
                ));
            }
        }
        let facility = balances
            .get(&Purpose::Facility)
            .copied()
            .unwrap_or_default();
        let line = balances
            .get(&Purpose::CreditLine)
            .copied()
            .unwrap_or_default();
        let gross = facility
            .settled
            .checked_neg()
            .ok_or_else(|| runtime::fault("facility overflow"))?;
        if gross < 0 || line.settled > gross {
            return Err(runtime::fault("credit line exceeds gross granted facility"));
        }
        Ok(())
    }
}
