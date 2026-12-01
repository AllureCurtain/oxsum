//! Customer-scoped Merkle persistence using the established pure node algorithm.
use doubleentry::merkle::{MerkleAccumulator, nodes};
use doubleentry::{ConsistencyProof, Hash, InclusionProof, TreeHead};
use oxsum_verify::accounting::{Context, Record};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::accounting::{AccountingScope, FinancialOp};
use crate::error::{WalletError, invalid};

fn stream_id(scope: AccountingScope) -> Uuid {
    scope.effect_id("evidence-stream", scope.customer, "genesis", 1)
}

fn origin(scope: AccountingScope) -> String {
    format!(
        "oxsum/accounting/{}/{}/{}/{}",
        scope.deployment, scope.business, scope.customer, scope.generation
    )
}

pub(crate) async fn ensure_stream_in(
    op: &mut FinancialOp,
    scope: AccountingScope,
) -> Result<(), WalletError> {
    op.lock_customer(scope).await?;
    let root = doubleentry::merkle::empty_root();
    sqlx::query("INSERT INTO oxsum.financial_evidence_streams \
        (business_id,customer_id,stream_id,deployment_id,protocol_version,generation,origin,root,frontier) \
        VALUES ($1,$2,$3,$4,1,$5,$6,$7,$8) ON CONFLICT (business_id,customer_id,protocol_version,generation) DO NOTHING")
        .bind(scope.business).bind(scope.customer).bind(stream_id(scope)).bind(scope.deployment)
        .bind(scope.generation).bind(origin(scope)).bind(root.as_bytes().as_slice()).bind(Vec::<u8>::new())
        .execute(op.connection()).await?;
    Ok(())
}

fn hash(bytes: Vec<u8>) -> Result<Hash, WalletError> {
    Ok(Hash::from_bytes(
        bytes
            .try_into()
            .map_err(|_| invalid("invalid stored evidence hash"))?,
    ))
}

pub(crate) async fn head_in(
    op: &mut FinancialOp,
    scope: AccountingScope,
) -> Result<TreeHead, WalletError> {
    head_on(op.connection(), scope).await
}

pub(crate) async fn head_on(
    connection: &mut PgConnection,
    scope: AccountingScope,
) -> Result<TreeHead, WalletError> {
    let (size, root): (i64, Vec<u8>) = sqlx::query_as(
        "SELECT size,root FROM oxsum.financial_evidence_streams \
        WHERE business_id=$1 AND customer_id=$2 AND stream_id=$3",
    )
    .bind(scope.business)
    .bind(scope.customer)
    .bind(stream_id(scope))
    .fetch_one(connection)
    .await?;
    Ok(TreeHead {
        size: u64::try_from(size).map_err(invalid)?,
        root: hash(root)?,
    })
}

/// Append already projected actual effects. The caller must validate the full
/// engine/source binding before constructing the record. Same source retries
/// compare immutable record bytes and never regenerate a success from new input.
pub(crate) async fn append_in(
    op: &mut FinancialOp,
    scope: AccountingScope,
    record: &Record,
) -> Result<TreeHead, WalletError> {
    op.lock_customer(scope).await?;
    let Context {
        deployment_id,
        business_id,
        customer_id,
        generation,
        ..
    } = &record.context;
    if *deployment_id != scope.deployment
        || *business_id != scope.business
        || *customer_id != scope.customer
        || *generation != u64::try_from(scope.generation).map_err(invalid)?
    {
        return Err(invalid("foreign evidence scope"));
    }
    let stream = stream_id(scope);
    let row = sqlx::query(
        "SELECT size,root,frontier,closed_through FROM oxsum.financial_evidence_streams \
        WHERE business_id=$1 AND customer_id=$2 AND stream_id=$3 FOR UPDATE",
    )
    .bind(scope.business)
    .bind(scope.customer)
    .bind(stream)
    .fetch_one(op.connection())
    .await?;
    let size: i64 = row.try_get("size")?;
    let closed: Option<time::Date> = row.try_get("closed_through")?;
    let on = time::Date::from_julian_day(
        2_440_588i32
            .checked_add(record.context.booking_day)
            .ok_or_else(|| invalid("date overflow"))?,
    )
    .map_err(invalid)?;
    let bytes = record.canonical_bytes().map_err(invalid)?;
    let digest = record.content_hash().map_err(invalid)?;
    let existing: Option<(Vec<u8>,Vec<u8>)> = sqlx::query_as("SELECT canonical_record,digest FROM oxsum.financial_evidence_records \
        WHERE business_id=$1 AND customer_id=$2 AND source_kind=$3 AND source_id=$4 AND action=$5 AND revision=$6")
        .bind(scope.business).bind(scope.customer).bind(&record.source.kind).bind(record.source.id).bind(&record.source.action)
        .bind(i64::try_from(record.source.revision).map_err(invalid)?).fetch_optional(op.connection()).await?;
    if let Some((old, old_hash)) = existing {
        if old != bytes || hash(old_hash)? != digest {
            return Err(invalid("conflicting financial evidence replay"));
        }
        return head_in(op, scope).await;
    }
    if closed.is_some_and(|closed| on <= closed) {
        return Err(invalid("financial period is sealed"));
    }
    if record.context.position != u64::try_from(size).map_err(invalid)? {
        return Err(invalid("non-dense evidence position"));
    }
    let frontier: Vec<u8> = row.try_get("frontier")?;
    let (chunks, remainder) = frontier.as_chunks::<33>();
    if !remainder.is_empty() {
        return Err(invalid("malformed evidence frontier"));
    }
    let mut parts = Vec::new();
    for chunk in chunks {
        parts.push((chunk[0], hash(chunk[1..].to_vec())?));
    }
    let mut accumulator =
        MerkleAccumulator::try_from_parts(parts, record.context.position).map_err(invalid)?;
    if accumulator.root() != hash(row.try_get("root")?)? {
        return Err(invalid("evidence frontier/root mismatch"));
    }
    let first_node = nodes::count(accumulator.size());
    let (_, written) = accumulator.push_recording(digest);
    sqlx::query("INSERT INTO oxsum.financial_evidence_records \
        (business_id,customer_id,stream_id,position,event_id,source_kind,source_id,action,revision,canonical_record,record_json,digest) \
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)")
        .bind(scope.business).bind(scope.customer).bind(stream).bind(size).bind(record.context.event_id)
        .bind(&record.source.kind).bind(record.source.id).bind(&record.source.action).bind(i64::try_from(record.source.revision).map_err(invalid)?)
        .bind(bytes).bind(serde_json::to_value(record).map_err(invalid)?).bind(digest.as_bytes().as_slice()).execute(op.connection()).await?;
    if !record.transactions.is_empty() {
        // Missing or foreign effects are integrity failures, enforced by the
        // compound FK. The effect identity is the deterministic transaction ID.
        // One array insert: a round trip per transaction was measurable queue
        // time under a hot customer's serialized guard (screening v9).
        let effect_ids: Vec<Uuid> = record
            .transactions
            .iter()
            .map(|tx| tx.transaction_id)
            .collect();
        let ordinals: Vec<i32> = (0..record.transactions.len())
            .map(|ordinal| i32::try_from(ordinal).map_err(invalid))
            .collect::<Result<_, _>>()?;
        sqlx::query("INSERT INTO oxsum.financial_evidence_effects (business_id,customer_id,event_id,effect_id,ordinal) \
            SELECT $1,$2,$3,effect_id,ordinal FROM unnest($4::uuid[], $5::int[]) AS u(effect_id, ordinal)")
            .bind(scope.business).bind(scope.customer).bind(record.context.event_id)
            .bind(&effect_ids).bind(&ordinals).execute(op.connection()).await?;
    }
    if !written.is_empty() {
        // The Merkle frontier grows logarithmically, but a round trip per node
        // still cost the hot settlement path several milliseconds once a
        // customer's tree deepened; one array insert keeps the write constant
        // (screening v9).
        let indices: Vec<i64> = (0..written.len())
            .map(|offset| {
                let index = first_node
                    .checked_add(offset as u64)
                    .ok_or_else(|| invalid("evidence node overflow"))?;
                i64::try_from(index).map_err(invalid)
            })
            .collect::<Result<_, _>>()?;
        let digests: Vec<Vec<u8>> = written
            .iter()
            .map(|node| node.as_bytes().as_slice().to_vec())
            .collect();
        sqlx::query("INSERT INTO oxsum.financial_evidence_nodes (stream_id,node_index,digest) \
            SELECT $1,node_index,digest FROM unnest($2::bigint[], $3::bytea[]) AS u(node_index, digest)")
            .bind(stream).bind(&indices).bind(&digests).execute(op.connection()).await?;
    }
    let mut frontier = Vec::new();
    for (level, digest) in accumulator.subtrees() {
        frontier.push(*level);
        frontier.extend_from_slice(digest.as_bytes());
    }
    sqlx::query("UPDATE oxsum.financial_evidence_streams SET size=$2,root=$3,frontier=$4 WHERE stream_id=$1")
        .bind(stream).bind(i64::try_from(accumulator.size()).map_err(invalid)?).bind(accumulator.root().as_bytes().as_slice()).bind(frontier)
        .execute(op.connection()).await?;
    Ok(accumulator.head())
}

#[cfg(test)]
pub(crate) async fn inclusion_in(
    op: &mut FinancialOp,
    scope: AccountingScope,
    position: u64,
    size: u64,
) -> Result<InclusionProof, WalletError> {
    inclusion_on(op.connection(), scope, position, size).await
}

pub(crate) async fn inclusion_on(
    connection: &mut PgConnection,
    scope: AccountingScope,
    position: u64,
    size: u64,
) -> Result<InclusionProof, WalletError> {
    check_prefix(connection, scope, size).await?;
    let plan = nodes::InclusionPlan::new(position, size).map_err(invalid)?;
    plan.assemble(&read_nodes(connection, scope, plan.nodes()).await?)
        .map_err(invalid)
}

pub(crate) async fn head_at_on(
    connection: &mut PgConnection,
    scope: AccountingScope,
    size: u64,
) -> Result<TreeHead, WalletError> {
    check_prefix(connection, scope, size).await?;
    let plan = nodes::RootPlan::new(size);
    let root = plan
        .assemble(&read_nodes(connection, scope, plan.nodes()).await?)
        .map_err(invalid)?;
    Ok(TreeHead { size, root })
}

pub(crate) async fn consistency_on(
    connection: &mut PgConnection,
    scope: AccountingScope,
    from: u64,
    to: u64,
) -> Result<ConsistencyProof, WalletError> {
    check_prefix(connection, scope, to).await?;
    let plan = nodes::ConsistencyPlan::new(from, to).map_err(invalid)?;
    plan.assemble(&read_nodes(connection, scope, plan.nodes()).await?)
        .map_err(invalid)
}

async fn check_prefix(
    connection: &mut PgConnection,
    scope: AccountingScope,
    size: u64,
) -> Result<(), WalletError> {
    if size > head_on(connection, scope).await?.size {
        return Err(invalid("proof prefix exceeds committed stream"));
    }
    Ok(())
}

async fn read_nodes(
    connection: &mut PgConnection,
    scope: AccountingScope,
    indices: &[u64],
) -> Result<Vec<Hash>, WalletError> {
    let indices = indices
        .iter()
        .map(|n| i64::try_from(*n).map_err(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    let rows:Vec<(i64,Vec<u8>)>=sqlx::query_as("SELECT node_index,digest FROM oxsum.financial_evidence_nodes WHERE stream_id=$1 AND node_index=ANY($2)")
        .bind(stream_id(scope)).bind(&indices).fetch_all(connection).await?;
    indices
        .iter()
        .map(|index| {
            rows.iter()
                .find(|(i, _)| i == index)
                .ok_or_else(|| invalid("missing proof node"))
                .and_then(|(_, b)| hash(b.clone()))
        })
        .collect()
}
