//! Pure receipt verification. No database or engine access is used here.
use anyhow::{Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Line {
    pub entry: Uuid,
    pub transaction: Uuid,
    pub journal: Uuid,
    pub account: Uuid,
    pub currency: String,
    pub layer: String,
    pub direction: String,
    pub minor: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    pub version: u32,
    pub business: Uuid,
    pub customer: Uuid,
    pub journal: Uuid,
    pub wallet: Uuid,
    pub revenue: Uuid,
    pub operation: Uuid,
    pub transaction: Option<Uuid>,
    pub fingerprint: String,
    pub kind: String,
    pub quantity: Option<i64>,
    pub price: i64,
    pub hold: i64,
    pub charge: i64,
    pub released: i64,
    pub lines: Vec<Line>,
    pub sequence: i64,
    pub previous: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub body: Body,
    pub hash: String,
    pub signature: String,
}

pub(crate) struct Trust {
    pub customer: Uuid,
    pub business: Uuid,
    pub journal: Uuid,
    pub wallet: Uuid,
    pub revenue: Uuid,
    pub key: VerifyingKey,
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn bytes(body: &Body) -> Result<Vec<u8>> {
    let mut bytes = b"oxsum/cala-experiment/receipt/v1\0".to_vec();
    bytes.extend(serde_json::to_vec(body)?);
    Ok(bytes)
}
pub(crate) fn sign(body: Body, key: &SigningKey) -> Result<Receipt> {
    let bytes = bytes(&body)?;
    Ok(Receipt {
        hash: digest(&bytes),
        signature: hex::encode(key.sign(&bytes).to_bytes()),
        body,
    })
}
pub(crate) fn verify(receipt: &Receipt, trust: &Trust, retained_hash: &str) -> Result<()> {
    let b = &receipt.body;
    ensure!(
        b.version == 1
            && b.business == trust.business
            && b.customer == trust.customer
            && b.journal == trust.journal
            && b.wallet == trust.wallet
            && b.revenue == trust.revenue,
        "identity mismatch"
    );
    let bytes = bytes(b)?;
    ensure!(
        receipt.hash == retained_hash && receipt.hash == digest(&bytes),
        "retained hash mismatch"
    );
    trust.key.verify_strict(
        &bytes,
        &Signature::from_slice(&hex::decode(&receipt.signature)?)?,
    )?;
    ensure!(
        b.price >= 0 && b.hold >= 0 && b.charge >= 0 && b.released >= 0,
        "negative money"
    );
    let mut sums = BTreeMap::<(&str, &str), i128>::new();
    let mut ids = BTreeSet::new();
    let mut wallet_settled = 0_i128;
    let mut wallet_pending = 0_i128;
    for line in &b.lines {
        ensure!(ids.insert(line.entry), "duplicate entry");
        ensure!(
            line.journal == b.journal
                && Some(line.transaction) == b.transaction
                && [b.wallet, b.revenue].contains(&line.account),
            "foreign posting"
        );
        ensure!(line.currency == "XTS" && line.minor > 0, "wrong units");
        ensure!(
            ["debit", "credit"].contains(&line.direction.as_str())
                && ["settled", "pending"].contains(&line.layer.as_str()),
            "invalid posting"
        );
        let delta = i128::from(line.minor) * if line.direction == "credit" { 1 } else { -1 };
        *sums.entry((&line.currency, &line.layer)).or_default() += delta;
        if line.account == b.wallet {
            if line.layer == "settled" {
                wallet_settled += delta;
            } else {
                wallet_pending += delta;
            }
        }
    }
    ensure!(sums.values().all(|s| *s == 0), "unbalanced entries");
    match b.kind.as_str() {
        "reserve" => ensure!(
            b.charge == 0
                && b.released == 0
                && wallet_settled == 0
                && wallet_pending == -i128::from(b.hold),
            "reserve mismatch"
        ),
        "refund" => ensure!(
            b.released == 0 && wallet_pending == 0 && wallet_settled == i128::from(b.charge),
            "refund mismatch"
        ),
        "usage" | "unknown_zero" | "release" => {
            let expected = if b.kind == "usage" {
                let quantity = b
                    .quantity
                    .ok_or_else(|| anyhow::anyhow!("missing quantity"))?;
                ensure!(quantity >= 0, "negative usage");
                i128::from(quantity)
                    .checked_mul(i128::from(b.price))
                    .ok_or_else(|| anyhow::anyhow!("overflow"))?
                    .min(i128::from(b.hold))
            } else {
                0
            };
            ensure!(
                i128::from(b.charge) == expected
                    && b.released == b.hold
                    && wallet_pending == i128::from(b.hold)
                    && wallet_settled == -expected,
                "closure mismatch"
            );
        }
        _ => anyhow::bail!("unknown receipt kind"),
    }
    Ok(())
}
pub(crate) fn verify_extension(
    receipts: &[Receipt],
    previous: &str,
    sequence: i64,
    trust: &Trust,
) -> Result<()> {
    let mut head = previous.to_owned();
    for (next, receipt) in (sequence + 1..).zip(receipts.iter()) {
        ensure!(
            receipt.body.previous == head && receipt.body.sequence == next,
            "broken prefix"
        );
        verify(receipt, trust, &receipt.hash)?;
        head.clone_from(&receipt.hash);
    }
    Ok(())
}
