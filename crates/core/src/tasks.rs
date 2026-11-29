//! The async task relay's core half (issue #503): one row per submitted task,
//! the billing-side record of a long-running upstream job.
//!
//! A task is a turn on a minutes timescale: `POST /v1/tasks` freezes an upper
//! bound and relays `{baseUrl}/tasks`, a `poll-tasks` periodic pass asks
//! `{baseUrl}/tasks/{id}` on the caller's behalf, and the terminal answer
//! settles the hold — `succeeded` against the result's usage, `failed` and
//! `cancelled` at zero — and enqueues `task.succeeded`/`task.failed` to the
//! organization's subscribed webhook endpoints. The ledger side needs nothing
//! new: the hold is an ordinary `req-<task id>:hold` the same sweeper watches.
//!
//! The caller's `GET` is a row read, never a second upstream call — upstream
//! is asked only inside the poll pass, so a hundred clients polling one task
//! cost one upstream question each tick.

use sqlx::Row;
use std::str::FromStr;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::billing::{MeteredSettlement, SettlementKind};
use crate::db::Db;
use crate::error::WalletError;
use crate::operations::OperationState;
use crate::tenants::Tenants;
use crate::usage::{CostBasis, CountsProvenance, UsageRecord, UsageRow};
use crate::wallet::settlement_key_for;

/// A task's billing class — what the submission declared. `custom` covers
/// every kind the enum does not name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    /// An image render or edit.
    Image,
    /// A video generation.
    Video,
    /// A batch of upstream work.
    Batch,
    /// Anything else — the billing rules name their own dimensions.
    Custom,
}

impl TaskKind {
    /// The spelling `tasks.kind` stores.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Batch => "batch",
            Self::Custom => "custom",
        }
    }

    /// Reads a stored kind back; an unknown one is a row this build cannot
    /// interpret and is refused rather than guessed.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] on an unknown kind.
    pub fn parse(stored: &str) -> Result<Self, WalletError> {
        stored.parse()
    }
}

impl FromStr for TaskKind {
    type Err = WalletError;

    fn from_str(stored: &str) -> Result<Self, Self::Err> {
        Ok(match stored {
            "image" => Self::Image,
            "video" => Self::Video,
            "batch" => Self::Batch,
            "custom" => Self::Custom,
            other => {
                return Err(WalletError::InvalidInput(format!(
                    "unknown task kind {other:?}"
                )));
            }
        })
    }
}

/// Where a task is in its life — `submitted` and `running` are open,
/// everything else is terminal and means the hold already settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Upstream accepted the submission; the first poll has not run.
    Submitted,
    /// Upstream accepted the job and reports it mid-flight.
    Running,
    /// Terminal: upstream reported success and the result's usage settled.
    Succeeded,
    /// Terminal: upstream reported failure; the hold released at zero.
    Failed,
    /// Terminal: the caller cancelled, or upstream did; the hold released.
    Cancelled,
}

impl TaskState {
    /// The spelling `tasks.state` stores.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Submitted => "submitted",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Reads a stored state back.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] on an unknown state.
    pub fn parse(stored: &str) -> Result<Self, WalletError> {
        stored.parse()
    }

    /// Whether the state is terminal — settled, no more polls.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

impl FromStr for TaskState {
    type Err = WalletError;

    fn from_str(stored: &str) -> Result<Self, Self::Err> {
        Ok(match stored {
            "submitted" => Self::Submitted,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            other => {
                return Err(WalletError::InvalidInput(format!(
                    "unknown task state {other:?}"
                )));
            }
        })
    }
}

/// One task row as the relay keeps it.
#[derive(Debug, Clone)]
pub struct Task {
    /// oxsum's own id — the client polls and cancels by it.
    pub task_id: Uuid,
    /// The organization that submitted, for the poll's ownership check.
    pub organization_id: Uuid,
    /// The key that submitted — the usage record's payer.
    pub key_id: Option<Uuid>,
    /// The channel that accepted the submission.
    pub channel_id: Uuid,
    /// The channel's name — what the settlement and the upstream URL name.
    pub channel: String,
    /// Upstream's own id for the job.
    pub external_task_id: String,
    /// The task's billing class.
    pub kind: TaskKind,
    /// Where the task is in its life.
    pub state: TaskState,
    /// The hold's idempotency key — `req-<task id>:hold` — the settle derives from.
    pub hold_key: String,
    /// What the submission froze, in minor units.
    pub freeze_minor: i64,
    /// What the terminal settle charged; `None` while the task is open.
    pub charged_minor: Option<i64>,
    /// The public model name the task priced under.
    pub model: String,
    /// Upstream's answer body on success.
    pub result_json: Option<serde_json::Value>,
    /// The reported failure on `failed`/`cancelled`.
    pub error_json: Option<serde_json::Value>,
    /// The usage report the terminal answer carried.
    pub usage_json: Option<serde_json::Value>,
    /// When the submission wrote the row.
    pub submitted_at: OffsetDateTime,
    /// When the state went terminal.
    pub completed_at: Option<OffsetDateTime>,
}

/// A task's submission input, as the route hands it down.
#[derive(Debug)]
pub struct NewTask {
    /// oxsum's task id — minted by the route so the hold key derives before
    /// the row exists.
    pub task_id: Uuid,
    /// The organization that submitted the task.
    pub organization_id: Uuid,
    /// The key that submitted — the usage record's payer.
    pub key_id: Option<Uuid>,
    /// The channel that accepted the submission.
    pub channel_id: Uuid,
    /// The channel's name, denormalized onto the row so a settle never
    /// re-asks the directory.
    pub channel: String,
    /// Upstream's own id for the job.
    pub external_task_id: String,
    /// The task's billing class.
    pub kind: TaskKind,
    /// `req-<task id>:hold`.
    pub hold_key: String,
    /// What the submission froze, in minor units.
    pub freeze_minor: i64,
    /// The public model name the task priced under.
    pub model: String,
}

const TASK_COLS: &str = "t.task_id, t.organization_id, t.key_id, t.channel_id, \
     c.name AS channel, t.external_task_id, t.kind, t.state, t.hold_key, \
     t.freeze_minor, t.charged_minor, t.model, t.result_json, t.error_json, \
     t.usage_json, t.submitted_at, t.completed_at";

const TASK_JOIN: &str = "FROM oxsum.tasks t JOIN oxsum.channels c USING (channel_id)";

fn task_from_row(row: &sqlx::postgres::PgRow) -> Result<Task, WalletError> {
    Ok(Task {
        task_id: row.try_get("task_id")?,
        organization_id: row.try_get("organization_id")?,
        key_id: row.try_get("key_id")?,
        channel_id: row.try_get("channel_id")?,
        channel: row.try_get("channel")?,
        external_task_id: row.try_get("external_task_id")?,
        kind: TaskKind::parse(&row.try_get::<String, _>("kind")?)?,
        state: TaskState::parse(&row.try_get::<String, _>("state")?)?,
        hold_key: row.try_get("hold_key")?,
        freeze_minor: row.try_get("freeze_minor")?,
        charged_minor: row.try_get("charged_minor")?,
        model: row.try_get("model")?,
        result_json: row.try_get("result_json")?,
        error_json: row.try_get("error_json")?,
        usage_json: row.try_get("usage_json")?,
        submitted_at: row.try_get("submitted_at")?,
        completed_at: row.try_get("completed_at")?,
    })
}

/// What the poll pass reads: the original endpoint and credential snapshot.
pub struct TaskPollTarget {
    /// The task row.
    pub task: Task,
    /// The endpoint and sealed credential captured at submission, absent for
    /// a row written before endpoints were snapshotted.
    pub endpoint: Option<TaskProviderEndpoint>,
}

/// Immutable connection captured with the selected credential at submission.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskProviderEndpoint {
    /// The provider's base URL the submit and poll paths append to.
    pub base_url: String,
    /// The wire protocol the provider speaks, e.g. `openai`.
    pub protocol: String,
    /// The egress policy the connection must satisfy.
    pub destination_policy: crate::ProviderDestinationPolicy,
    /// The sealed credential used for the call, if the credential is held
    /// per channel rather than per pool entry.
    pub api_key_sealed: Option<String>,
}
impl std::fmt::Debug for TaskProviderEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TaskProviderEndpoint([redacted])")
    }
}

/// The `task.succeeded` webhook event type.
pub const TASK_SUCCEEDED: &str = "task.succeeded";
/// The `task.failed` webhook event type.
pub const TASK_FAILED: &str = "task.failed";

impl Db {
    /// Resolve a retained task submission after the HTTP cache misses.
    /// A dispatched task with no confirmed response must never be sent again.
    pub async fn task_submission_replay(
        &self,
        organization: Uuid,
        key: Uuid,
        idempotency_key: &str,
        fingerprint: &str,
    ) -> Result<Option<Task>, WalletError> {
        let row: Option<(Uuid,String,String)> = sqlx::query_as(
            "SELECT operation_id,request_fingerprint,state FROM oxsum.task_submissions WHERE organization_id=$1 AND key_id=$2 AND idempotency_key=$3 AND state<>'refused'",
        ).bind(organization).bind(key).bind(idempotency_key).fetch_optional(self.pool()).await?;
        let Some((operation, original, state)) = row else {
            return Ok(None);
        };
        if original != fingerprint {
            return Err(WalletError::InvalidInput(
                "task idempotency intent differs".into(),
            ));
        }
        if state == "accepted" {
            return self
                .task(organization, operation)
                .await?
                .map(Some)
                .ok_or_else(|| WalletError::Misconfigured("accepted task is missing".into()));
        }
        Err(WalletError::Conflict(
            "task dispatch is pending or unknown; it cannot be repeated".into(),
        ))
    }

    /// Commit the dispatch fence and attempt before any provider network action.
    pub async fn begin_task_dispatch(
        &self,
        organization: Uuid,
        operation: Uuid,
        channel: &str,
        credential: Uuid,
    ) -> Result<Uuid, WalletError> {
        let mut tx = crate::FinancialOp::for_customer(self.pool(), organization).await?;
        tx.lock_organization(organization).await?;
        let state: String = sqlx::query_scalar("SELECT state FROM oxsum.task_submissions WHERE organization_id=$1 AND operation_id=$2 FOR UPDATE")
            .bind(organization).bind(operation).fetch_one(tx.connection()).await?;
        if state != "admitted" {
            return Err(WalletError::Conflict("task already dispatched".into()));
        }
        let attempt: Uuid = sqlx::query_scalar("INSERT INTO oxsum.request_attempts (operation_id,channel,credential_id) VALUES ($1,$2,$3) RETURNING attempt_id")
            .bind(operation).bind(channel).bind(credential).fetch_one(tx.connection()).await?;
        sqlx::query("UPDATE oxsum.task_submissions SET state='dispatched',attempt_id=$2 WHERE operation_id=$1")
            .bind(operation).bind(attempt).execute(tx.connection()).await?;
        tx.commit().await?;
        Ok(attempt)
    }

    /// Confirm the accepted external identity, task and operation in one commit.
    pub async fn accept_task_submission(
        &self,
        task: &NewTask,
        endpoint: &TaskProviderEndpoint,
        attempt: Uuid,
    ) -> Result<Task, WalletError> {
        let mut tx = crate::FinancialOp::for_customer(self.pool(), task.organization_id).await?;
        tx.lock_organization(task.organization_id).await?;
        let touched = sqlx::query("UPDATE oxsum.task_submissions SET state='accepted' WHERE operation_id=$1 AND organization_id=$2 AND attempt_id=$3 AND state='dispatched'")
            .bind(task.task_id).bind(task.organization_id).bind(attempt).execute(tx.connection()).await?;
        if touched.rows_affected() != 1 {
            return Err(WalletError::Conflict(
                "task dispatch confirmation differs".into(),
            ));
        }
        self.insert_task_in(&mut tx, task, Some(endpoint)).await?;
        sqlx::query("UPDATE oxsum.request_attempts SET external_id=$2,status='answered',completed_at=now() WHERE attempt_id=$1 AND operation_id=$3 AND status='started'")
            .bind(attempt).bind(&task.external_task_id).bind(task.task_id).execute(tx.connection()).await?;
        let touched = sqlx::query("UPDATE oxsum.request_operations SET state='running',lease_owner='task-settle',leased_until=now()+interval '60 seconds',updated_at=now() WHERE operation_id=$1 AND state='leased' AND lease_owner='task-submit'")
            .bind(task.task_id).execute(tx.connection()).await?;
        if touched.rows_affected() != 1 {
            return Err(WalletError::Conflict(
                "task operation no longer owns its reservation".into(),
            ));
        }
        tx.commit().await?;
        self.task(task.organization_id, task.task_id)
            .await?
            .ok_or_else(|| {
                WalletError::Misconfigured("accepted task could not be confirmed".into())
            })
    }

    /// Release an untrackable submit together with its operation and watch.
    /// Unknown dispatch remains durably fenced even after the hold is released.
    pub async fn release_task_submission(
        &self,
        wallet: &crate::Wallet,
        operation: Uuid,
        unknown: bool,
        on: Date,
    ) -> Result<(), WalletError> {
        let organization = Uuid::parse_str(wallet.tenant_id()).map_err(crate::error::invalid)?;
        let source: (Uuid,String) = sqlx::query_as("SELECT s.key_id,o.hold_key FROM oxsum.task_submissions s JOIN oxsum.request_operations o USING(operation_id) WHERE s.organization_id=$1 AND s.operation_id=$2")
            .bind(organization).bind(operation).fetch_one(self.pool()).await?;
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_key_settlement_in(&mut tx, source.0).await?;
        wallet.lock_append_in(&mut tx).await?;
        let state: String = sqlx::query_scalar(
            "SELECT state FROM oxsum.task_submissions WHERE operation_id=$1 FOR UPDATE",
        )
        .bind(operation)
        .fetch_one(tx.connection())
        .await?;
        if matches!(state.as_str(), "refused" | "unknown") {
            let closed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.request_operations WHERE operation_id=$1 AND state='failed' AND charged_minor=0)")
                .bind(operation).fetch_one(tx.connection()).await?;
            if closed {
                return Ok(());
            }
            return Err(WalletError::Misconfigured(
                "task refusal has no financial closure".into(),
            ));
        }
        if !matches!(state.as_str(), "admitted" | "dispatched") {
            return Err(WalletError::Conflict(
                "accepted task requires terminal settlement".into(),
            ));
        }
        let reason = if unknown {
            "task submission outcome unknown"
        } else {
            "task submission refused"
        };
        wallet.settle_in(&mut tx, &source.1, reason, 0, on).await?;
        if self
            .settle_operation_in(
                &mut tx,
                operation,
                "task-submit",
                OperationState::Failed,
                0,
                if unknown {
                    "submit_unknown"
                } else {
                    "submit_refused"
                },
            )
            .await?
            != crate::OperationSettle::Settled
        {
            return Err(WalletError::Conflict("task submission cannot close".into()));
        }
        sqlx::query("UPDATE oxsum.task_submissions SET state=$2 WHERE operation_id=$1")
            .bind(operation)
            .bind(if unknown { "unknown" } else { "refused" })
            .execute(tx.connection())
            .await?;
        if !unknown {
            sqlx::query("UPDATE oxsum.request_attempts SET status='refused',completed_at=now() WHERE operation_id=$1 AND status='started'")
                .bind(operation).execute(tx.connection()).await?;
        }
        self.clear_open_hold_in(&mut tx, &source.1).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Confirm terminal task state only when its accounting closure is durable.
    /// A failed read or inconsistent source never counts as a successful completion.
    pub async fn confirm_task_closure(
        &self,
        tenants: &Tenants,
        task: &Task,
    ) -> Result<bool, WalletError> {
        if !task.state.is_terminal() {
            return Ok(false);
        }
        let wallet = tenants
            .get(&crate::orgs::tenant_id_for(task.organization_id))
            .await?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        let state: Option<(String,Option<i64>)> = sqlx::query_as("SELECT state,charged_minor FROM oxsum.request_operations WHERE operation_id=$1 AND organization_id=$2")
            .bind(task.task_id).bind(task.organization_id).fetch_optional(tx.connection()).await?;
        let Some((state, amount)) = state else {
            return Ok(false);
        };
        let state_matches = state == task.state.as_str()
            || (task.state == TaskState::Failed && state == "timed_out" && amount == Some(0));
        if !state_matches || amount != task.charged_minor {
            return Ok(false);
        }
        let matches_task: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.tasks WHERE task_id=$1 AND organization_id=$2 AND state=$3 AND charged_minor=$4 AND hold_key=$5)")
            .bind(task.task_id).bind(task.organization_id).bind(task.state.as_str()).bind(task.charged_minor).bind(&task.hold_key)
            .fetch_one(tx.connection()).await?;
        if !matches_task {
            return Ok(false);
        }
        let watch: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.open_holds WHERE hold_key=$1)")
                .bind(&task.hold_key)
                .fetch_one(tx.connection())
                .await?;
        if watch {
            return Ok(false);
        }
        let event = crate::ledger_source::entry_in(
            tx.connection(),
            wallet.tenant_id(),
            wallet.event_id_for(&settlement_key_for(&task.hold_key)),
        )
        .await?;
        Ok(event.is_some_and(|event| {
            task.charged_minor
                .is_some_and(|amount| wallet.receipt_charge_matches(&event.entry, amount))
        }))
    }

    /// Writes the task row a submission creates — after the hold landed and
    /// upstream answered with `external_task_id`. The row goes in `submitted`;
    /// the first poll moves it.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn insert_task(&self, task: &NewTask) -> Result<Task, WalletError> {
        let endpoint: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('baseUrl',c.base_url,'protocol',c.protocol,'destinationPolicy',COALESCE(c.settings->'destinationPolicy','{\"network\":\"public\",\"allowedIps\":[]}'::jsonb),'apiKeySealed',(SELECT cr.api_key_sealed FROM oxsum.channel_credentials cr WHERE cr.channel_id=c.channel_id AND cr.status='active' ORDER BY cr.position LIMIT 1)) FROM oxsum.channels c WHERE channel_id=$1"
        ).bind(task.channel_id).fetch_optional(self.pool()).await?;
        let endpoint: Option<TaskProviderEndpoint> = endpoint
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| WalletError::Misconfigured("invalid stored provider endpoint".into()))?;
        self.insert_task_with_endpoint(task, endpoint.as_ref())
            .await
    }

    /// Writes the task row with an explicit endpoint snapshot, for callers
    /// that already captured the connection (the submit relay) instead of
    /// re-reading the channel directory.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn insert_task_with_endpoint(
        &self,
        task: &NewTask,
        endpoint: Option<&TaskProviderEndpoint>,
    ) -> Result<Task, WalletError> {
        let mut tx = crate::FinancialOp::for_customer(self.pool(), task.organization_id).await?;
        tx.lock_organization(task.organization_id).await?;
        self.insert_task_in(&mut tx, task, endpoint).await?;
        tx.commit().await?;
        self.task(task.organization_id, task.task_id)
            .await?
            .ok_or_else(|| WalletError::InvalidInput("the task row was not written".into()))
    }

    async fn insert_task_in(
        &self,
        tx: &mut crate::FinancialOp,
        task: &NewTask,
        endpoint: Option<&TaskProviderEndpoint>,
    ) -> Result<(), WalletError> {
        sqlx::query(
            "INSERT INTO oxsum.tasks \
             (task_id, organization_id, key_id, channel_id, external_task_id, \
              kind, state, hold_key, freeze_minor, model, provider_endpoint) \
             VALUES ($1, $2, $3, $4, $5, $6, 'submitted', $7, $8, $9, $10)",
        )
        .bind(task.task_id)
        .bind(task.organization_id)
        .bind(task.key_id)
        .bind(task.channel_id)
        .bind(&task.external_task_id)
        .bind(task.kind.as_str())
        .bind(&task.hold_key)
        .bind(task.freeze_minor)
        .bind(&task.model)
        .bind(
            endpoint
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| WalletError::Misconfigured("invalid provider endpoint".into()))?,
        )
        .execute(tx.connection())
        .await?;
        Ok(())
    }

    /// Reads one task — the caller's poll's row, owned by `organization_id`.
    /// `None` covers both absent and foreign: a task's existence is not an
    /// oracle for another organization's keys.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn task(
        &self,
        organization_id: Uuid,
        task_id: Uuid,
    ) -> Result<Option<Task>, WalletError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLS} {TASK_JOIN} \
             WHERE t.task_id = $1 AND t.organization_id = $2"
        )))
        .bind(task_id)
        .bind(organization_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| task_from_row(&row)).transpose()
    }

    /// Only the submitting consumption key can poll or cancel its task.
    pub async fn task_for_key(
        &self,
        organization_id: Uuid,
        key_id: Uuid,
        task_id: Uuid,
    ) -> Result<Option<Task>, WalletError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLS} {TASK_JOIN} \
             WHERE t.task_id = $1 AND t.organization_id = $2 AND t.key_id = $3"
        )))
        .bind(task_id)
        .bind(organization_id)
        .bind(key_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| task_from_row(&row)).transpose()
    }

    /// Open tasks with their original endpoint, policy and sealed credential.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn open_task_poll_targets(
        &self,
        limit: i64,
    ) -> Result<Vec<TaskPollTarget>, WalletError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLS}, t.provider_endpoint \
             {TASK_JOIN} \
             WHERE t.state IN ('submitted', 'running') \
             ORDER BY t.submitted_at LIMIT $1"
        )))
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        let mut targets = Vec::with_capacity(rows.len());
        for row in &rows {
            targets.push(TaskPollTarget {
                task: task_from_row(row)?,
                endpoint: row
                    .try_get::<Option<serde_json::Value>, _>("provider_endpoint")?
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|_| {
                        WalletError::Misconfigured("invalid stored task endpoint".into())
                    })?,
            });
        }
        Ok(targets)
    }

    /// Reads the endpoint snapshot stored on a task, or `None` when the task
    /// has no captured connection.
    ///
    /// # Errors
    ///
    /// Storage failures and a malformed stored snapshot surface as
    /// [`WalletError`].
    pub async fn task_provider_endpoint(
        &self,
        task_id: Uuid,
    ) -> Result<Option<TaskProviderEndpoint>, WalletError> {
        let stored: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT provider_endpoint FROM oxsum.tasks WHERE task_id=$1")
                .bind(task_id)
                .fetch_optional(self.pool())
                .await?
                .flatten();
        stored
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| WalletError::Misconfigured("invalid stored task endpoint".into()))
    }

    /// The tenant a hold's watch row names — the task-submit failure path's
    /// way back to the wallet a hold was taken on, when the caller's own
    /// organization is not the read it has.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn tenant_of_hold(&self, hold_key: &str) -> Result<Option<String>, WalletError> {
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.open_holds WHERE hold_key = $1")
            .bind(hold_key)
            .fetch_optional(self.pool())
            .await
            .map_err(WalletError::from)
    }

    /// The poll pass's write for a non-terminal state: `submitted` →
    /// `running`. A terminal state is never written through here —
    /// [`settle_task`] owns the transition that bills.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn note_task_running(&self, task_id: Uuid) -> Result<(), WalletError> {
        self.heartbeat_task(task_id, true).await?;
        Ok(())
    }

    /// Renew an accepted task after a valid nonterminal provider poll. A sweeper
    /// that already claimed the operation cannot be displaced or resurrected.
    pub async fn heartbeat_task(&self, task_id: Uuid, running: bool) -> Result<bool, WalletError> {
        let source: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT organization_id,key_id FROM oxsum.tasks WHERE task_id=$1 AND state IN ('submitted','running')",
        ).bind(task_id).fetch_optional(self.pool()).await?;
        let Some((customer, key)) = source else {
            return Ok(false);
        };
        let tenant = self.organization_by_id(customer).await?.tenant_id;
        let wallet = crate::Wallet::open_existing(self.pool().clone(), &tenant).await?;
        let mut tx = wallet.begin_financial().await?;
        if let Some(key) = key {
            wallet.lock_key_settlement_in(&mut tx, key).await?;
        }
        wallet.lock_append_in(&mut tx).await?;
        let changed = sqlx::query("UPDATE oxsum.request_operations SET leased_until=now()+interval '60 seconds',updated_at=now() WHERE operation_id=$1 AND organization_id=$2 AND lease_owner='task-settle' AND state IN ('leased','running')")
            .bind(task_id).bind(customer).execute(tx.connection()).await?;
        if changed.rows_affected() != 1 {
            return Ok(false);
        }
        let hold: Option<String> = sqlx::query_scalar("UPDATE oxsum.tasks SET state=CASE WHEN $2 THEN 'running' ELSE state END WHERE task_id=$1 AND state IN ('submitted','running') RETURNING hold_key")
            .bind(task_id).bind(running).fetch_optional(tx.connection()).await?;
        let Some(hold) = hold else {
            return Ok(false);
        };
        sqlx::query(
            "UPDATE oxsum.open_holds SET opened_at=now() WHERE hold_key=$1 AND tenant_id=$2",
        )
        .bind(hold)
        .bind(tenant)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        Ok(true)
    }
}

/// What a terminal settle produces — the charge it recorded and the entry it
/// wrote, so the caller can report them.
pub struct TaskSettlement {
    /// The settled charge in minor units — zero on `failed`/`cancelled`.
    pub charged_minor: i64,
    /// The settlement's kind.
    pub kind: SettlementKind,
    /// The entry the settle wrote — the bill the charge lands on.
    pub settlement_id: Uuid,
}

/// What the terminal answer carried — everything `settle_task` needs beyond
/// the task row itself.
pub struct TaskOutcome {
    /// The terminal state upstream (or a cancel) reported.
    pub state: TaskState,
    /// The normalized usage the terminal answer reported, `None` when it did not.
    pub usage: Option<UsageRecord>,
    /// Upstream's answer body on success.
    pub result_json: Option<serde_json::Value>,
    /// The reported failure on `failed`/`cancelled`.
    pub error_json: Option<serde_json::Value>,
    /// The `usage` object verbatim, for the row's record.
    pub usage_json: Option<serde_json::Value>,
}

/// Settles a task's hold on its terminal state: `succeeded` prices the
/// result's usage against the channel's price (capped at the freeze when the
/// report overshoots it), `failed`/`cancelled` release at zero. The financial
/// effect, operation/task terminal states, usage, watch and durable webhook
/// commit together. A raced second settlement observes the closed source.
///
/// `usage` is the terminal answer's `usage` field already normalized, `None`
/// when upstream reported none — a reportless success prices a zero-count
/// record against the price's `cost_per_request`, the task-shaped equivalent
/// of a reportless turn's estimate.
///
/// # Errors
///
/// [`WalletError::Conflict`] when the hold was settled by another writer —
/// the sweeper, or a raced cancel; [`WalletError::InvalidInput`] when the
/// channel's price row is missing; storage failures surface as
/// [`WalletError`].
pub async fn settle_task(
    db: &Db,
    tenants: &Tenants,
    task: &Task,
    organization_id: Uuid,
    outcome: &TaskOutcome,
    on: Date,
) -> Result<TaskSettlement, WalletError> {
    debug_assert!(outcome.state.is_terminal());
    let tenant_id = crate::orgs::tenant_id_for(organization_id);
    let wallet = tenants.get(&tenant_id).await?;

    // Settlement can only price the retained admission. A missing watch or
    // pinned discount is an integrity failure, never a reason to use current terms.
    let pinned = db
        .open_hold(&task.hold_key)
        .await?
        .ok_or_else(|| WalletError::Conflict("task reservation is no longer open".into()))?
        .price_version;
    let priced = crate::channels::price_row(db.pool(), &task.channel, &task.model, Some(pinned))
        .await?
        .ok_or_else(|| WalletError::Misconfigured("task admission price is missing".into()))?;
    let discount_percent: Option<i32> = sqlx::query_scalar(
        "SELECT discount_percent FROM oxsum.task_submissions WHERE organization_id=$1 AND operation_id=$2 AND state='accepted'",
    ).bind(organization_id).bind(task.task_id).fetch_one(db.pool()).await?;
    let discount_percent = discount_percent.map(i64::from);

    // The charge and the kind: succeeded bills the usage (a reportless
    // success prices a zero-count record, so `costPerRequest`-only prices
    // still charge their flat rate); failed/cancelled charge nothing — the
    // hold releases whole.
    let (kind, charged, settled_usage, itemized_lines, itemized_rule) = match outcome.state {
        TaskState::Succeeded => {
            let record = outcome.usage.clone().unwrap_or_default();
            let itemized = priced.price.itemize(&record, true)?;
            let cost = match discount_percent {
                Some(percent) => itemized.discounted_minor(percent)?,
                None => itemized.total_minor()?,
            };
            if cost > task.freeze_minor {
                (
                    SettlementKind::Capped,
                    task.freeze_minor,
                    record,
                    itemized.lines,
                    itemized.matched_rule,
                )
            } else {
                (
                    SettlementKind::Usage,
                    cost,
                    record,
                    itemized.lines,
                    itemized.matched_rule,
                )
            }
        }
        TaskState::Failed | TaskState::Cancelled => (
            SettlementKind::Released,
            0,
            UsageRecord::default(),
            Vec::new(),
            None,
        ),
        _ => unreachable!("settle_task is terminal-only"),
    };

    let request_id = task.task_id.to_string();
    let description = MeteredSettlement {
        request: &request_id,
        service: "tasks",
        channel: &task.channel,
        model: &task.model,
        price_version: priced.version,
        kind,
        usage: &settled_usage,
        lines: &itemized_lines,
        matched_rule: itemized_rule.as_ref(),
        discount_percent,
        charged,
        freeze: task.freeze_minor,
    }
    .description()?;

    let operation_state = match outcome.state {
        TaskState::Succeeded => OperationState::Succeeded,
        TaskState::Failed => OperationState::Failed,
        TaskState::Cancelled => OperationState::Cancelled,
        _ => unreachable!("settle_task is terminal-only"),
    };
    let settlement_id = *wallet
        .event_id_for(&settlement_key_for(&task.hold_key))
        .as_uuid();

    // The platform's cost for the task's usage (issue #604): a succeeded task
    // is a real attempt whose usage the price's `upstream` block can price —
    // never a fabricated zero; a failed or cancelled task ran no billable work,
    // so its cost is untracked rather than zero.
    let upstream_cost_minor = match outcome.state {
        TaskState::Succeeded => priced
            .price
            .upstream_cost(&settled_usage, true)
            .unwrap_or_else(|error| {
                tracing::error!(%error, task = %task.task_id,
                    "pricing the task's upstream cost failed; the row records untracked");
                None
            }),
        _ => None,
    };
    let cost_basis = match outcome.state {
        TaskState::Succeeded if upstream_cost_minor.is_some() => CostBasis::RealAttempt,
        _ => CostBasis::Missing,
    };

    let row = UsageRow {
        request_id: request_id.clone(),
        tenant_id: tenant_id.clone(),
        key_id: task.key_id,
        mandate_id: None,
        model: task.model.clone(),
        channel: task.channel.clone(),
        price_version: priced.version,
        kind,
        entry_id: settlement_id,
        status: "settled".to_owned(),
        failure_reason: outcome
            .error_json
            .as_ref()
            .and_then(|e| e.get("message").and_then(|m| m.as_str()).map(str::to_owned)),
        usage: settled_usage.clone(),
        counts: match outcome.state {
            TaskState::Succeeded => CountsProvenance::Provider {
                input: settled_usage.input_tokens,
                output: settled_usage.output_tokens,
            },
            _ => CountsProvenance::Local {
                input: 0,
                output: Some(0),
            },
        },
        charged_minor: charged,
        freeze_minor: task.freeze_minor,
        upstream_cost_minor,
        cost_basis,
        upstream_attempts: 0,
    };
    // Customer ownership precedes task/operation rows. Settlement, usage,
    // terminal state, watch and durable notifications share the final commit.
    let mut tx = wallet.begin_financial().await?;
    if let Some(key) = task.key_id {
        wallet.lock_key_settlement_in(&mut tx, key).await?;
    }
    wallet.lock_append_in(&mut tx).await?;
    wallet.require_customer(organization_id)?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT state FROM oxsum.tasks WHERE task_id=$1 AND organization_id=$2 FOR UPDATE",
    )
    .bind(task.task_id)
    .bind(organization_id)
    .fetch_optional(tx.connection())
    .await?;
    if !matches!(current.as_deref(), Some("submitted" | "running")) {
        return Err(WalletError::Conflict(
            "task is already terminal or absent".into(),
        ));
    }
    wallet
        .settle_in(&mut tx, &task.hold_key, &description, charged, on)
        .await?;
    if db
        .settle_operation_in(
            &mut tx,
            task.task_id,
            "task-settle",
            operation_state,
            charged,
            kind.as_str(),
        )
        .await?
        != crate::OperationSettle::Settled
    {
        return Err(WalletError::Conflict("task operation cannot close".into()));
    }
    let available = Some(wallet.available_in(tx.connection()).await?);
    sqlx::query(
        "UPDATE oxsum.tasks \
         SET state = $2, charged_minor = $3, result_json = $4, error_json = $5, \
             usage_json = $6, completed_at = now() \
         WHERE task_id = $1",
    )
    .bind(task.task_id)
    .bind(outcome.state.as_str())
    .bind(charged)
    .bind(&outcome.result_json)
    .bind(&outcome.error_json)
    .bind(&outcome.usage_json)
    .execute(tx.connection())
    .await?;
    db.record_usage_in(&mut tx, &row, available).await?;
    if let Some(event) = match outcome.state {
        TaskState::Succeeded => Some(TASK_SUCCEEDED),
        TaskState::Failed => Some(TASK_FAILED),
        _ => None,
    } {
        Db::enqueue_event(
            &mut tx,
            organization_id,
            event,
            serde_json::json!({
                "taskId": task.task_id,
                "kind": task.kind.as_str(),
                "model": task.model,
                "chargedMinor": charged,
            }),
        )
        .await?;
    }
    db.clear_open_hold_in(&mut tx, &task.hold_key).await?;
    if let Err(error) = tx.commit().await {
        // A lost acknowledgement cannot justify another settlement or provider
        // request. Only the original durable task/effect can confirm this result.
        let confirmed = match db.task(organization_id, task.task_id).await {
            Ok(Some(current))
                if current.state == outcome.state && current.charged_minor == Some(charged) =>
            {
                matches!(db.confirm_task_closure(tenants, &current).await, Ok(true))
            }
            _ => false,
        };
        if !confirmed {
            return Err(error.into());
        }
    }

    Ok(TaskSettlement {
        charged_minor: charged,
        kind,
        settlement_id,
    })
}
