//! Engine lifecycle, immutable chart bindings and native available controls.

use cala_ledger::account::NewAccount;
use cala_ledger::job::{JobSvcConfig, Jobs};
use cala_ledger::journal::NewJournal;
use cala_ledger::migrate::IncludeMigrations;
use cala_ledger::tx_template::Params;
use cala_ledger::velocity::{NewBalanceLimit, NewLimit, NewVelocityControl, NewVelocityLimit};
use cala_ledger::{CalaLedger, CalaLedgerConfig, DebitOrCredit};
use oxsum_verify::accounting::{Owner, Purpose};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

use super::{AccountingScope, FinancialOp, chart, templates};
use crate::{WalletError, financial_evidence};

/// Cala is the sole money authority behind this scoped adapter.
#[derive(Clone)]
pub(crate) struct Accounting {
    pub(super) ledger: CalaLedger,
    pub(crate) pool: PgPool,
    _lifetime: Arc<RuntimeLifetime>,
}

// Cala's joinable subscriber keeps Jobs, whose initializer keeps the outbox.
// The last adapter owner explicitly breaks that process-local cycle. Cloning a
// facade must not stop listeners still used by another customer.
struct RuntimeLifetime(CalaLedger);
impl Drop for RuntimeLifetime {
    fn drop(&mut self) {
        self.0.outbox().release_joinable_registrations();
    }
}

pub(super) fn fault(error: impl std::fmt::Display) -> WalletError {
    WalletError::Misconfigured(format!("accounting integrity: {error}"))
}
pub(super) fn control_id() -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_URL, b"oxsum/available-control/v1")
}
pub(super) fn limit_id() -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_URL, b"oxsum/available-limit/v1")
}

impl Accounting {
    pub(crate) async fn migrate_engine(pool: &PgPool) -> Result<(), WalletError> {
        let mut migrations = sqlx::migrate::Migrator::DEFAULT;
        migrations.include_cala_migrations();
        migrations.run(pool).await.map_err(fault)
    }

    async fn init_engine(pool: &PgPool) -> Result<(CalaLedger, Jobs), WalletError> {
        let mut jobs = Jobs::init(
            JobSvcConfig::builder()
                .pool(pool.clone())
                .exec_migrations(false)
                .build()
                .map_err(fault)?,
        )
        .await
        .map_err(fault)?;
        let ledger = CalaLedger::init(
            CalaLedgerConfig::builder()
                .pool(pool.clone())
                .exec_migrations(false)
                .build()
                .map_err(fault)?,
            &mut jobs,
        )
        .await
        .map_err(fault)?;
        Ok((ledger, jobs))
    }

    fn from_ledger(ledger: CalaLedger, pool: &PgPool) -> Self {
        Self {
            _lifetime: Arc::new(RuntimeLifetime(ledger.clone())),
            ledger,
            pool: pool.clone(),
        }
    }

    /// Migration-role initializer. It refuses legacy namespaces before engine DDL.
    pub(crate) async fn initialize(pool: &PgPool) -> Result<(Self, Jobs), WalletError> {
        let legacy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE left(nspname,7)='ledger_')",
        )
        .fetch_one(pool)
        .await?;
        if legacy {
            return Err(fault(
                "legacy ledger layout requires a fresh candidate database",
            ));
        }
        Self::migrate_engine(pool).await?;
        let (ledger, jobs) = Self::init_engine(pool).await?;
        let adapter = Self::from_ledger(ledger, pool);
        let mut op = FinancialOp::begin(pool).await?;
        let business: Uuid = sqlx::query_scalar(
            "SELECT business_id FROM oxsum.businesses WHERE singleton FOR UPDATE",
        )
        .fetch_one(op.connection())
        .await?;
        let existing:Option<(Uuid,Uuid,i64,String)>=sqlx::query_as("SELECT deployment_id,journal_id,generation,readiness FROM oxsum.accounting_runtime WHERE business_id=$1").bind(business).fetch_optional(op.connection()).await?;
        let (deployment, journal, generation) = match existing {
            Some((deployment, journal, generation, readiness)) if readiness == "ready" => {
                (deployment, journal, generation)
            }
            Some(_) => return Err(fault("accounting runtime is not ready")),
            None => {
                let deployment = Uuid::new_v4();
                let journal = Uuid::new_v5(&deployment, b"business/credits/v1");
                sqlx::query("INSERT INTO oxsum.accounting_runtime (business_id,deployment_id,generation,journal_id,engine_version,layout_version,binary_generation,unit,readiness) VALUES ($1,$2,1,$3,'cala/0.37.0',1,1,'OXSUM_CREDIT_MINOR','initializing')").bind(business).bind(deployment).bind(journal).execute(op.connection()).await?;
                (deployment, journal, 1)
            }
        };
        let journal_entity = adapter
            .ledger
            .journals()
            .ensure_in_op(
                op.engine_op(),
                NewJournal::builder()
                    .id(journal)
                    .name("oxsum Business credits")
                    .build(),
            )
            .await
            .map_err(fault)?
            .into_inner();
        if Uuid::from(journal_entity.id()) != journal {
            return Err(fault("journal identity mismatch"));
        }
        for action in templates::ACTIONS {
            let (new, expected) = action.build()?;
            let found = adapter
                .ledger
                .tx_templates()
                .ensure_in_op(op.engine_op(), new)
                .await
                .map_err(fault)?
                .into_inner();
            if serde_json::to_value(found.values()).map_err(fault)?
                != serde_json::to_value(expected).map_err(fault)?
            {
                return Err(fault("installed template differs from the versioned code"));
            }
        }
        adapter.ledger.velocities().ensure_limit_in_op(op.engine_op(),NewVelocityLimit::builder().id(limit_id()).name("oxsum available credits v1").description("No negative settled plus pending credit; source reservation checks remain mandatory")
            .window(vec![]).limit(NewLimit::builder().balance(vec![NewBalanceLimit::builder().layer("PENDING").amount("decimal('0')").enforcement_direction("DEBIT").always_active().build().map_err(fault)?]).build().map_err(fault)?).build().map_err(fault)?).await.map_err(fault)?;
        adapter
            .ledger
            .velocities()
            .ensure_control_in_op(
                op.engine_op(),
                NewVelocityControl::builder()
                    .id(control_id())
                    .name("oxsum spendable pools v1")
                    .description("Installed before any funding")
                    .build()
                    .map_err(fault)?,
            )
            .await
            .map_err(fault)?;
        adapter
            .ledger
            .velocities()
            .ensure_limit_added_to_control_in_op(
                op.engine_op(),
                control_id().into(),
                limit_id().into(),
            )
            .await
            .map_err(fault)?;
        sqlx::query("UPDATE oxsum.accounting_runtime SET readiness='ready' WHERE business_id=$1 AND deployment_id=$2 AND generation=$3").bind(business).bind(deployment).bind(generation).execute(op.connection()).await?;
        Self::validate_runtime_in(op.connection()).await?;
        op.commit().await?;
        Ok((adapter, jobs))
    }

    /// Runtime-role connection. Migration and provisioning privileges are separate.
    pub(crate) async fn connect(pool: &PgPool, jobs: &mut Jobs) -> Result<Self, WalletError> {
        {
            let mut connection = pool.acquire().await?;
            Self::validate_runtime_in(&mut connection).await?;
        }
        let ledger = CalaLedger::init(
            CalaLedgerConfig::builder()
                .pool(pool.clone())
                .exec_migrations(false)
                .build()
                .map_err(fault)?,
            jobs,
        )
        .await
        .map_err(fault)?;
        let adapter = Self::from_ledger(ledger, pool);
        Ok(adapter)
    }

    /// Bind the complete chart, installing controls before returning any account.
    pub(crate) fn provision_in<'a>(
        &'a self,
        op: &'a mut FinancialOp,
        scope: AccountingScope,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), WalletError>> + Send + 'a>>
    {
        Box::pin(async move {
            op.lock_customer(scope).await?;
            for definition in &chart::CHART {
                let account = Self::account(scope, definition.purpose);
                let stored:Option<Uuid>=sqlx::query_scalar("SELECT account_id FROM oxsum.accounting_accounts WHERE business_id=$1 AND customer_id=$2 AND purpose=$3 AND unit='OXSUM_CREDIT_MINOR'").bind(scope.business).bind(scope.customer).bind(definition.code).fetch_optional(op.connection()).await?;
                if let Some(stored) = stored {
                    if stored != account {
                        return Err(fault("immutable account binding mismatch"));
                    }
                    self.validate_account_in(op.connection(), scope, definition)
                        .await?;
                    continue;
                }
                self.ledger
                    .accounts()
                    .create_in_op(
                        op.engine_op(),
                        NewAccount::builder()
                            .id(account)
                            .code(format!(
                                "{}/{}/{}",
                                scope.business, scope.customer, definition.code
                            ))
                            .name(definition.code)
                            .normal_balance_type(definition.normal)
                            .build(),
                    )
                    .await
                    .map_err(fault)?;
                if definition.spendable {
                    self.ledger
                        .velocities()
                        .attach_control_to_account_in_op(
                            op.engine_op(),
                            control_id().into(),
                            account.into(),
                            Params::new(),
                        )
                        .await
                        .map_err(fault)?;
                }
                sqlx::query("INSERT INTO oxsum.accounting_accounts (business_id,customer_id,purpose,unit,account_id,journal_id,owner_kind,normal_balance) VALUES ($1,$2,$3,'OXSUM_CREDIT_MINOR',$4,$5,$6,$7)")
                .bind(scope.business).bind(scope.customer).bind(definition.code).bind(account).bind(scope.journal)
                .bind(if definition.purpose.owner()==Owner::Customer {"customer"} else {"business"})
                .bind(if definition.normal==DebitOrCredit::Debit {"debit"} else {"credit"}).execute(op.connection()).await?;
            }
            financial_evidence::ensure_stream_in(op, scope).await?;
            Ok(())
        })
    }

    pub(crate) fn account(scope: AccountingScope, purpose: Purpose) -> Uuid {
        scope.effect_id(
            "account",
            scope.customer,
            &format!("purpose/{}", purpose as u8),
            1,
        )
    }
}
