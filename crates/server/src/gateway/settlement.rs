//! Confirmation of the same durable operation after a settlement attempt.

use std::time::Duration;

use oxsum_core::{Db, OperationState, RequestOperation};
use uuid::Uuid;

/// Financial closure is distinct from protocol success and from an unknown write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Settled(i64),
    Pending,
    Failed(i64),
    Unknown,
}

impl Outcome {
    pub fn charge(self) -> Option<i64> {
        match self {
            Self::Settled(charge) | Self::Failed(charge) => Some(charge),
            Self::Pending | Self::Unknown => None,
        }
    }

    pub fn is_success(self) -> bool {
        matches!(self, Self::Settled(_))
    }
}

fn classify(operation: RequestOperation) -> Outcome {
    if !operation.state.is_terminal() {
        return Outcome::Pending;
    }
    let Some(charge) = operation.charged_minor.filter(|charge| *charge >= 0) else {
        return Outcome::Unknown;
    };
    if operation.completed_at.is_none() || operation.outcome_kind.is_none() {
        return Outcome::Unknown;
    }
    if operation.state == OperationState::Succeeded {
        Outcome::Settled(charge)
    } else {
        Outcome::Failed(charge)
    }
}

/// Read the operation committed atomically with its financial outcome. A lost
/// write acknowledgement and a raced recovery are resolved by this same read.
/// No write, inference retry, or guess based on the proposed charge occurs here.
pub(super) async fn confirm(db: &Db, organization: Uuid, operation: Option<Uuid>) -> Outcome {
    let Some(operation) = operation else {
        return Outcome::Unknown;
    };
    match tokio::time::timeout(
        Duration::from_secs(2),
        db.operation(organization, operation),
    )
    .await
    {
        Ok(Ok(Some(operation))) => classify(operation),
        _ => Outcome::Unknown,
    }
}
