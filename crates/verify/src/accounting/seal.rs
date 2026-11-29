//! Operator-attested complete balance checkpoints over a covered evidence prefix.

use doubleentry::canonical::CanonicalWriter;
use doubleentry::merkle::MerkleLog;
use doubleentry::{ConsistencyProof, Hash, InclusionProof, TreeHead};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

use super::{Direction, Error, EventKind, EvidenceEvent, Layer, Purpose, UNIT};

/// One Cala account's actual layers at the covered prefix, in credit-normal sign.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct BalanceCheckpoint {
    /// Immutable scoped engine account.
    pub account: Uuid,
    /// Fixed purpose and its immutable ownership classification.
    pub purpose: Purpose,
    /// Settled credits minus debits.
    pub settled: i64,
    /// Pending debits minus credits.
    pub reserved: i64,
}
impl BalanceCheckpoint {
    /// Construct an exact layer checkpoint from an authoritative balance read.
    pub fn new(account: Uuid, purpose: Purpose, settled: i64, reserved: i64) -> Self {
        Self {
            account,
            purpose,
            settled,
            reserved,
        }
    }
    fn encode(&self, writer: &mut CanonicalWriter) {
        writer
            .fixed(self.account.as_bytes())
            .u8(self.purpose as u8)
            .str(UNIT)
            .i64(self.settled)
            .i64(self.reserved);
    }
}

/// One attributed usage-day commitment captured in the period-close transaction.
/// Attribution is an operator assertion; the included event hashes remain independently checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct UsageDayCheckpoint {
    /// UTC Unix day.
    pub day: i32,
    /// Existing application end-user attribution, not a new financial customer.
    pub end_user: String,
    /// Number of committed usage records in log order.
    pub entry_count: u64,
    /// Merkle root over the usage event hashes.
    pub rows_root: Hash,
    /// Existing versioned usage-day leaf.
    pub leaf_hash: Hash,
}
impl UsageDayCheckpoint {
    /// Construct a checkpoint after reading the frozen day projection.
    pub fn try_new(
        day: i32,
        end_user: String,
        entry_count: u64,
        rows_root: Hash,
        leaf_hash: Hash,
    ) -> Result<Self, Error> {
        let value = Self {
            day,
            end_user,
            entry_count,
            rows_root,
            leaf_hash,
        };
        value.validate()?;
        Ok(value)
    }
    fn validate(&self) -> Result<(), Error> {
        let day =
            time::Date::from_julian_day(2_440_588i32.checked_add(self.day).ok_or(Error::Overflow)?)
                .map_err(|_| Error::Shape)?;
        if self.end_user.is_empty()
            || self.entry_count == 0
            || crate::usage_day_leaf(&day.to_string(), self.entry_count, &self.rows_root)
                != self.leaf_hash
        {
            return Err(Error::Shape);
        }
        Ok(())
    }
    /// Verify exact ordered row membership; each row also needs inclusion in the
    /// period's covered customer prefix. This does not verify external identity.
    pub fn verify_rows(
        &self,
        events: &[(EvidenceEvent, InclusionProof)],
        head: &TreeHead,
        origin: &str,
    ) -> Result<(), Error> {
        self.validate()?;
        if u64::try_from(events.len()).map_err(|_| Error::Overflow)? != self.entry_count {
            return Err(Error::Inclusion);
        }
        let mut log = MerkleLog::new();
        let mut prior = None;
        for (event, proof) in events {
            let context = &event.record.context;
            let hash = event.content_hash()?;
            if event.record.origin() != origin
                || context.booking_day != self.day
                || prior.is_some_and(|position| position >= context.position)
                || proof.leaf_index != context.position
                || !proof.verify(&hash, head)
            {
                return Err(Error::Inclusion);
            }
            prior = Some(context.position);
            log.append(hash);
        }
        if log.head().root != self.rows_root {
            return Err(Error::Digest);
        }
        Ok(())
    }
    fn encode(&self, writer: &mut CanonicalWriter) {
        writer
            .i32(self.day)
            .str(&self.end_user)
            .u64(self.entry_count)
            .fixed(self.rows_root.as_bytes())
            .fixed(self.leaf_hash.as_bytes());
    }
}

/// An explicit new-protocol period closure. The marker is appended after
/// `tree_head`; it binds `seal_hash` without including itself recursively.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct PeriodSeal {
    /// Versioned canonical seal domain.
    pub protocol: String,
    /// Complete customer evidence origin.
    pub ledger: String,
    /// UTC YYYY-MM display identity.
    pub period: String,
    /// First closed Unix day.
    pub starts_on: i32,
    /// Last closed Unix day.
    pub ends_on: i32,
    /// First matching event position, if any.
    pub first_index: Option<u64>,
    /// Last matching event position, if any.
    pub last_index: Option<u64>,
    /// Count of records dated inside this period, not a contiguous-range claim.
    pub entry_count: u64,
    /// Covered prefix before the closure marker.
    pub tree_head: TreeHead,
    /// Merkle root of the exact balance checkpoint rows.
    pub trial_balance: TreeHead,
    /// Merkle root of the immutable scoped account/purpose bindings.
    pub accounts: TreeHead,
    /// Complete ordered chart checkpoint, not a selective balance proof.
    pub checkpoint: Vec<BalanceCheckpoint>,
    /// Exact recorded usage-day commitments captured under the customer guard.
    pub usage_days: Vec<UsageDayCheckpoint>,
    /// Previous seal digest, if any.
    pub prev_seal: Option<Hash>,
    /// Retained-head consistency from the previous seal's prefix, when nonempty.
    #[serde(with = "super::wire::optional_consistency")]
    pub prev_consistency: Option<ConsistencyProof>,
    /// Digest of the canonical fields above, with independent hash domain.
    pub seal_hash: Hash,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SealMarker {
    protocol: String,
    period: String,
    seal_hash: Hash,
    covered_head: TreeHead,
}
impl PeriodSeal {
    /// Construct a seal from actual balances and the exact pre-marker prefix.
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        ledger: String,
        period: String,
        starts_on: i32,
        ends_on: i32,
        first_index: Option<u64>,
        last_index: Option<u64>,
        entry_count: u64,
        tree_head: TreeHead,
        checkpoint: Vec<BalanceCheckpoint>,
        usage_days: Vec<UsageDayCheckpoint>,
        prev_seal: Option<Hash>,
        prev_consistency: Option<ConsistencyProof>,
    ) -> Result<Self, Error> {
        let (trial_balance, accounts) = roots(&checkpoint)?;
        let mut seal = Self {
            protocol: "oxsum/accounting-period-seal/v1".into(),
            ledger,
            period,
            starts_on,
            ends_on,
            first_index,
            last_index,
            entry_count,
            tree_head,
            trial_balance,
            accounts,
            checkpoint,
            usage_days,
            prev_seal,
            prev_consistency,
            seal_hash: Hash::from_bytes([0; 32]),
        };
        seal.seal_hash = seal.digest()?;
        Ok(seal)
    }
    /// Bounded marker payload; the full immutable checkpoint is a separately
    /// exported artifact bound by this digest, so a large usage map fits safely.
    pub fn marker_description(&self) -> Result<String, Error> {
        self.verify()?;
        serde_json::to_string(&self.marker()).map_err(|_| Error::Shape)
    }
    fn marker(&self) -> SealMarker {
        SealMarker {
            protocol: self.protocol.clone(),
            period: self.period.clone(),
            seal_hash: self.seal_hash,
            covered_head: self.tree_head,
        }
    }
    /// Verify canonical checkpoint roots and seal digest. A caller must separately
    /// verify marker inclusion/trust, and needs complete records to recompute money.
    pub fn verify(&self) -> Result<(), Error> {
        if self.digest()? != self.seal_hash {
            return Err(Error::Digest);
        }
        Ok(())
    }
    /// Independently recompute all account layers and period membership from
    /// every event in the covered prefix, starting at genesis. Inclusion of a
    /// selected subset cannot satisfy this check. Trust in this seal's origin
    /// and marker is a separate requirement.
    pub fn verify_complete_history(&self, events: &[EvidenceEvent]) -> Result<(), Error> {
        self.verify()?;
        if u64::try_from(events.len()).map_err(|_| Error::Overflow)? != self.tree_head.size {
            return Err(Error::Inclusion);
        }
        let mut log = MerkleLog::new();
        let mut totals = vec![(0i64, 0i64); self.checkpoint.len()];
        let mut identities = BTreeSet::new();
        let mut first = None;
        let mut last = None;
        let mut count = 0u64;
        for (index, event) in events.iter().enumerate() {
            if event.record.context.position != index as u64
                || !identities.insert(event.record.context.event_id)
            {
                return Err(Error::Ordering);
            }
            self.accumulate(event, &mut totals)?;
            log.append(event.content_hash()?);
            if (self.starts_on..=self.ends_on).contains(&event.record.context.booking_day) {
                first.get_or_insert(index as u64);
                last = Some(index as u64);
                count = count.checked_add(1).ok_or(Error::Overflow)?;
            }
        }
        if log.head() != self.tree_head {
            return Err(Error::Inclusion);
        }
        if (first, last, count) != (self.first_index, self.last_index, self.entry_count) {
            return Err(Error::Shape);
        }
        self.matches_totals(&totals)
    }

    /// Recompute balances from an independently trusted previous checkpoint and
    /// every subsequent event, each included at its exact position. This checks
    /// account balances; period membership still needs the complete history.
    pub fn verify_balances_from_checkpoint(
        &self,
        previous: &Self,
        events: &[(EvidenceEvent, InclusionProof)],
    ) -> Result<(), Error> {
        self.verify_previous(previous)?;
        let size = self
            .tree_head
            .size
            .checked_sub(previous.tree_head.size)
            .ok_or(Error::Shape)?;
        if u64::try_from(events.len()).map_err(|_| Error::Overflow)? != size {
            return Err(Error::Inclusion);
        }
        if self
            .checkpoint
            .iter()
            .zip(&previous.checkpoint)
            .any(|(a, b)| a.account != b.account || a.purpose != b.purpose)
        {
            return Err(Error::WrongScope);
        }
        let mut totals = previous
            .checkpoint
            .iter()
            .map(|row| (row.settled, row.reserved))
            .collect::<Vec<_>>();
        for (offset, (event, proof)) in events.iter().enumerate() {
            let position = previous
                .tree_head
                .size
                .checked_add(offset as u64)
                .ok_or(Error::Overflow)?;
            if event.record.context.position != position
                || proof.leaf_index != position
                || !proof.verify(&event.content_hash()?, &self.tree_head)
            {
                return Err(Error::Inclusion);
            }
            self.accumulate(event, &mut totals)?;
        }
        self.matches_totals(&totals)
    }

    /// Check the immutable seal chain and the consistency of its covered prefixes.
    pub fn verify_previous(&self, previous: &Self) -> Result<(), Error> {
        self.verify()?;
        previous.verify()?;
        if self.ledger != previous.ledger
            || self.prev_seal != Some(previous.seal_hash)
            || self.starts_on <= previous.ends_on
        {
            return Err(Error::WrongScope);
        }
        if previous.tree_head.size == 0 {
            if self.prev_consistency.is_some() {
                return Err(Error::Shape);
            }
        } else if !self
            .prev_consistency
            .as_ref()
            .is_some_and(|proof| proof.verify(&previous.tree_head, &self.tree_head))
        {
            return Err(Error::Inclusion);
        }
        Ok(())
    }

    /// Check that the evidence-only closure marker immediately follows and binds
    /// this prefix, and includes under the supplied independently trusted head.
    pub fn verify_marker(
        &self,
        event: &EvidenceEvent,
        inclusion: &InclusionProof,
        prefix: Option<&ConsistencyProof>,
        trusted_head: &TreeHead,
    ) -> Result<(), Error> {
        self.verify()?;
        if event.record.origin() != self.ledger {
            return Err(Error::WrongScope);
        }
        if event.record.context.event_kind != EventKind::PeriodSeal
            || event.record.context.position != self.tree_head.size
            || !event.record.transactions.is_empty()
            || event.facts.document.as_deref() != Some("oxsum/accounting-period-seal/v1")
            || event.facts.document_hash != Some(self.seal_hash)
        {
            return Err(Error::Shape);
        }
        let embedded: SealMarker =
            serde_json::from_str(&event.facts.description).map_err(|_| Error::Shape)?;
        if embedded != self.marker() {
            return Err(Error::Digest);
        }
        if inclusion.leaf_index != self.tree_head.size
            || !inclusion.verify(&event.content_hash()?, trusted_head)
            || if self.tree_head.size == 0 {
                prefix.is_some() || self.tree_head.root != doubleentry::merkle::empty_root()
            } else {
                !prefix.is_some_and(|proof| proof.verify(&self.tree_head, trusted_head))
            }
        {
            return Err(Error::Inclusion);
        }
        Ok(())
    }

    fn accumulate(&self, event: &EvidenceEvent, totals: &mut [(i64, i64)]) -> Result<(), Error> {
        event.content_hash()?;
        if event.record.origin() != self.ledger {
            return Err(Error::WrongScope);
        }
        for entry in event.record.transactions.iter().flat_map(|tx| &tx.entries) {
            let index = usize::from(entry.purpose as u8);
            let row = self.checkpoint.get(index).ok_or(Error::Shape)?;
            if row.account != entry.account_id || row.purpose != entry.purpose {
                return Err(Error::WrongScope);
            }
            let delta = match entry.direction {
                Direction::Credit => entry.minor,
                Direction::Debit => entry.minor.checked_neg().ok_or(Error::Overflow)?,
            };
            let total = totals.get_mut(index).ok_or(Error::Shape)?;
            match entry.layer {
                Layer::Settled => total.0 = total.0.checked_add(delta).ok_or(Error::Overflow)?,
                Layer::Pending => total.1 = total.1.checked_sub(delta).ok_or(Error::Overflow)?,
                Layer::Encumbrance => return Err(Error::Unsupported),
            }
        }
        Ok(())
    }
    fn matches_totals(&self, totals: &[(i64, i64)]) -> Result<(), Error> {
        if self
            .checkpoint
            .iter()
            .zip(totals)
            .any(|(row, total)| (row.settled, row.reserved) != *total)
        {
            return Err(Error::Conservation);
        }
        Ok(())
    }

    fn digest(&self) -> Result<Hash, Error> {
        if self.protocol != "oxsum/accounting-period-seal/v1" {
            return Err(Error::Unsupported);
        }
        let day = |value: i32| {
            time::Date::from_julian_day(2_440_588i32.checked_add(value).ok_or(Error::Overflow)?)
                .map_err(|_| Error::Shape)
        };
        let first = day(self.starts_on)?;
        let last = day(self.ends_on)?;
        if first.day() != 1
            || first.year() != last.year()
            || first.month() != last.month()
            || last.day() != last.month().length(last.year())
            || self.period != format!("{:04}-{:02}", first.year(), u8::from(first.month()))
            || !self.ledger.starts_with("oxsum/accounting/")
        {
            return Err(Error::Shape);
        }
        match (self.first_index, self.last_index, self.entry_count) {
            (None, None, 0) => {}
            (Some(first), Some(last), count)
                if count > 0
                    && first <= last
                    && last < self.tree_head.size
                    && count <= last - first + 1 => {}
            _ => return Err(Error::Shape),
        }
        if self.prev_consistency.as_ref().is_some_and(|p| {
            self.prev_seal.is_none()
                || p.old_size == 0
                || p.old_size > p.new_size
                || p.new_size != self.tree_head.size
        }) {
            return Err(Error::Shape);
        }
        let mut prior = None;
        for row in &self.usage_days {
            row.validate()?;
            let key = (row.day, row.end_user.as_str());
            if !(self.starts_on..=self.ends_on).contains(&row.day)
                || prior.is_some_and(|previous| previous >= key)
            {
                return Err(Error::Ordering);
            }
            prior = Some(key);
        }
        if roots(&self.checkpoint)? != (self.trial_balance, self.accounts) {
            return Err(Error::Digest);
        }
        let mut w = CanonicalWriter::new();
        w.str(&self.protocol)
            .str(&self.ledger)
            .str(&self.period)
            .i32(self.starts_on)
            .i32(self.ends_on);
        for index in [self.first_index, self.last_index] {
            w.option(index.as_ref(), |w, i| {
                w.u64(*i);
            });
        }
        w.u64(self.entry_count);
        for head in [self.tree_head, self.trial_balance, self.accounts] {
            w.u64(head.size).fixed(head.root.as_bytes());
        }
        w.seq(self.checkpoint.iter(), |w, row| row.encode(w));
        w.seq(self.usage_days.iter(), |w, row| row.encode(w));
        w.option(self.prev_seal.as_ref(), |w, hash| {
            w.fixed(hash.as_bytes());
        });
        w.option(self.prev_consistency.as_ref(), |w, proof| {
            w.u64(proof.old_size)
                .u64(proof.new_size)
                .seq(proof.path.iter(), |w, hash| {
                    w.fixed(hash.as_bytes());
                });
        });
        Ok(Hash::from_bytes(Sha256::digest(w.finish()).into()))
    }
}
fn roots(rows: &[BalanceCheckpoint]) -> Result<(TreeHead, TreeHead), Error> {
    if rows.len() != 14
        || rows
            .iter()
            .enumerate()
            .any(|(i, r)| usize::from(r.purpose as u8) != i || r.account.is_nil())
    {
        return Err(Error::Shape);
    }
    let unique = rows.iter().map(|row| row.account).collect::<BTreeSet<_>>();
    if unique.len() != rows.len() {
        return Err(Error::Shape);
    }
    if rows.iter().map(|r| i128::from(r.settled)).sum::<i128>() != 0
        || rows.iter().map(|r| i128::from(r.reserved)).sum::<i128>() != 0
    {
        return Err(Error::Conservation);
    }
    for row in rows.iter().filter(|r| {
        matches!(
            r.purpose,
            Purpose::Wallet | Purpose::Bonus | Purpose::Promo | Purpose::CreditLine
        )
    }) {
        if row.settled < 0 || row.reserved < 0 || row.settled < row.reserved {
            return Err(Error::Conservation);
        }
    }
    if i128::from(rows[5].settled) > 0 || i128::from(rows[4].settled) > -i128::from(rows[5].settled)
    {
        return Err(Error::Conservation);
    }
    let mut balances = MerkleLog::new();
    let mut accounts = MerkleLog::new();
    for row in rows {
        let mut w = CanonicalWriter::new();
        w.str("oxsum/accounting-checkpoint-row/v1");
        row.encode(&mut w);
        balances.append(Hash::from_bytes(Sha256::digest(w.finish()).into()));
        let mut w = CanonicalWriter::new();
        w.str("oxsum/accounting-account-binding/v1")
            .fixed(row.account.as_bytes())
            .u8(row.purpose as u8)
            .u8(row.purpose.owner() as u8)
            .str(UNIT);
        accounts.append(Hash::from_bytes(Sha256::digest(w.finish()).into()));
    }
    Ok((balances.head(), accounts.head()))
}
