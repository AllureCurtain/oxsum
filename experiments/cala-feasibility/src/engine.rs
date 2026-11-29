//! Cala setup, fixed templates and scoped account bindings.
use anyhow::{Context, Result, ensure};
use cala_ledger::account::NewAccount;
use cala_ledger::es_entity::AtomicOperation;
use cala_ledger::job::{JobSvcConfig, Jobs};
use cala_ledger::journal::NewJournal;
use cala_ledger::tx_template::{
    NewParamDefinition, NewTxTemplate, NewTxTemplateEntry, NewTxTemplateTransaction, ParamDataType,
    Params,
};
use cala_ledger::velocity::{NewBalanceLimit, NewLimit, NewVelocityControl, NewVelocityLimit};
use cala_ledger::{CalaLedger, CalaLedgerConfig, DebitOrCredit};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

pub(crate) const SCALE: i64 = 1_000_000;
pub(crate) const CURRENCY: &str = "XTS";
pub(crate) fn id(name: &str) -> Uuid {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("oxsum/cala-feasibility/v1/{name}").as_bytes(),
    )
}
pub(crate) fn journal() -> Uuid {
    id("business/credits")
}
pub(crate) fn business() -> Uuid {
    id("business")
}
pub(crate) fn customer(n: u32) -> Uuid {
    id(&format!("customer/{n}"))
}
pub(crate) fn account(customer: Uuid, purpose: &str) -> Uuid {
    id(&format!("{customer}/{purpose}"))
}

pub(crate) async fn init(pool: &PgPool) -> Result<(CalaLedger, Jobs)> {
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await?;
    ensure!(
        database.starts_with("oxsum_cala_"),
        "refusing a non-experiment database"
    );
    let mut jobs = Jobs::init(JobSvcConfig::builder().pool(pool.clone()).build()?).await?;
    let ledger = CalaLedger::init(
        CalaLedgerConfig::builder()
            .pool(pool.clone())
            .exec_migrations(true)
            .build()?,
        &mut jobs,
    )
    .await?;
    sqlx::raw_sql(include_str!("../migration.sql"))
        .execute(pool)
        .await?;
    let mut op = ledger.begin_operation().await?;
    ledger
        .journals()
        .ensure_in_op(
            &mut op,
            NewJournal::builder()
                .id(journal())
                .name("oxsum experimental credit minor units")
                .build(),
        )
        .await?;
    for (code, lines) in [
        (
            "fund-v1",
            vec![
                ("funding", "SETTLED", "DEBIT", "units"),
                ("wallet", "SETTLED", "CREDIT", "units"),
            ],
        ),
        (
            "reserve-v1",
            vec![
                ("wallet", "PENDING", "DEBIT", "units"),
                ("revenue", "PENDING", "CREDIT", "units"),
            ],
        ),
        (
            "close-v1",
            vec![
                ("revenue", "PENDING", "DEBIT", "units"),
                ("wallet", "PENDING", "CREDIT", "units"),
                ("wallet", "SETTLED", "DEBIT", "charge"),
                ("revenue", "SETTLED", "CREDIT", "charge"),
            ],
        ),
        (
            "refund-v1",
            vec![
                ("revenue", "SETTLED", "DEBIT", "units"),
                ("wallet", "SETTLED", "CREDIT", "units"),
            ],
        ),
    ] {
        let mut params = Vec::new();
        for name in ["wallet", "funding", "revenue"] {
            params.push(
                NewParamDefinition::builder()
                    .name(name)
                    .r#type(ParamDataType::Uuid)
                    .build()?,
            );
        }
        for name in ["units", "charge"] {
            params.push(
                NewParamDefinition::builder()
                    .name(name)
                    .r#type(ParamDataType::Decimal)
                    .build()?,
            );
        }
        let mut entries = Vec::new();
        for (i, (purpose, layer, direction, amount)) in lines.iter().enumerate() {
            entries.push(
                NewTxTemplateEntry::builder()
                    .entry_type(format!("'{code}-{i}'"))
                    .account_id(format!("params.{purpose}"))
                    .layer(*layer)
                    .direction(*direction)
                    .units(format!("params.{amount}"))
                    .currency(format!("'{CURRENCY}'"))
                    .condition(format!("params.{amount} != decimal('0')"))
                    .build()?,
            );
        }
        ledger
            .tx_templates()
            .ensure_in_op(
                &mut op,
                NewTxTemplate::builder()
                    .id(id(code))
                    .code(code)
                    .params(params)
                    .transaction(
                        NewTxTemplateTransaction::builder()
                            .effective("date()")
                            .journal_id(format!("uuid('{}')", journal()))
                            .build()?,
                    )
                    .entries(entries)
                    .build(),
            )
            .await?;
    }
    ledger
        .velocities()
        .ensure_limit_in_op(
            &mut op,
            NewVelocityLimit::builder()
                .id(id("limit"))
                .name("No negative available credit")
                .description(
                    "All funding and pending effects participate; installed before funding",
                )
                .window(vec![])
                .limit(
                    NewLimit::builder()
                        .balance(vec![
                            NewBalanceLimit::builder()
                                .layer("PENDING")
                                .amount("decimal('0')")
                                .enforcement_direction("DEBIT")
                                .always_active()
                                .build()?,
                        ])
                        .build()?,
                )
                .build()?,
        )
        .await?;
    ledger
        .velocities()
        .ensure_control_in_op(
            &mut op,
            NewVelocityControl::builder()
                .id(id("control"))
                .name("Funded reservations")
                .description("No overdraft")
                .build()?,
        )
        .await?;
    ledger
        .velocities()
        .ensure_limit_added_to_control_in_op(&mut op, id("control").into(), id("limit").into())
        .await?;
    op.commit().await?;
    jobs.start_poll().await?;
    Ok((ledger, jobs))
}

pub(crate) async fn provision(ledger: &CalaLedger, customer: Uuid, amount: i64) -> Result<()> {
    ensure!(amount > 0, "positive funding required");
    let mut op = ledger.begin_operation().await?;
    for purpose in ["wallet", "funding", "revenue"] {
        ledger
            .accounts()
            .create_in_op(
                &mut op,
                NewAccount::builder()
                    .id(account(customer, purpose))
                    .name(format!("{customer}/{purpose}"))
                    .code(format!("{customer}/{purpose}"))
                    .normal_balance_type(if purpose == "funding" {
                        DebitOrCredit::Debit
                    } else {
                        DebitOrCredit::Credit
                    })
                    .build(),
            )
            .await?;
    }
    sqlx::query("INSERT INTO cf_customers (id, business, journal, wallet, funding, revenue) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(customer).bind(business()).bind(journal()).bind(account(customer,"wallet")).bind(account(customer,"funding")).bind(account(customer,"revenue"))
        .execute(op.as_executor()).await?;
    ledger
        .velocities()
        .attach_control_to_account_in_op(
            &mut op,
            id("control").into(),
            account(customer, "wallet").into(),
            Params::new(),
        )
        .await?;
    post(
        ledger,
        &mut op,
        customer,
        id(&format!("fund/{customer}")),
        "fund-v1",
        amount,
        0,
    )
    .await?;
    for slot in 0..10 {
        let token = format!("cala-fixture/{customer}/{slot}");
        sqlx::query("INSERT INTO cf_api_keys(digest,customer,slot) VALUES ($1,$2,$3)")
            .bind(crate::proof::digest(token.as_bytes()))
            .bind(customer)
            .bind(slot)
            .execute(op.as_executor())
            .await?;
    }
    op.commit().await?;
    Ok(())
}

pub(crate) async fn scope(
    op: &mut impl AtomicOperation,
    customer: Uuid,
    supplied_journal: Uuid,
    accounts: &[Uuid],
) -> Result<()> {
    ensure!(supplied_journal == journal(), "wrong journal");
    let row: (Uuid, Uuid, Uuid) = sqlx::query_as("SELECT wallet, funding, revenue FROM cf_customers WHERE id=$1 AND business=$2 AND journal=$3")
        .bind(customer).bind(business()).bind(supplied_journal).fetch_one(op.as_executor()).await.context("unknown customer")?;
    ensure!(
        accounts.iter().all(|a| [row.0, row.1, row.2].contains(a)),
        "foreign account"
    );
    Ok(())
}

pub(crate) async fn post(
    ledger: &CalaLedger,
    op: &mut impl AtomicOperation,
    customer: Uuid,
    tx_id: Uuid,
    template: &str,
    amount: i64,
    charge: i64,
) -> Result<()> {
    ensure!(amount >= 0 && charge >= 0, "negative amount");
    scope(
        op,
        customer,
        journal(),
        &[
            account(customer, "wallet"),
            account(customer, "funding"),
            account(customer, "revenue"),
        ],
    )
    .await?;
    if amount == 0 && charge == 0 {
        return Ok(());
    }
    let mut params = Params::new();
    for purpose in ["wallet", "funding", "revenue"] {
        params.insert(purpose, account(customer, purpose));
    }
    params.insert("units", Decimal::from(amount));
    params.insert("charge", Decimal::from(charge));
    ledger
        .post_transaction_in_op(op, tx_id.into(), template, params)
        .await?;
    Ok(())
}

pub(crate) async fn balance(ledger: &CalaLedger, customer: Uuid) -> Result<(i64, i64)> {
    let b = ledger
        .balances()
        .find(
            journal().into(),
            account(customer, "wallet"),
            CURRENCY.parse()?,
        )
        .await?;
    Ok((
        minor(b.settled())?,
        minor(b.available(cala_ledger::Layer::Pending))?,
    ))
}
pub(crate) fn minor(value: Decimal) -> Result<i64> {
    ensure!(value.fract().is_zero(), "fractional minor units");
    use rust_decimal::prelude::ToPrimitive;
    value.to_i64().context("amount overflow")
}
