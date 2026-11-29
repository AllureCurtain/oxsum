//! Minimal pre-accounting identity fixture for historical additive schema tests.
#![allow(dead_code)]
use oxsum_core::Db;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub struct Identity {
    pub organization: Uuid,
    pub tenant: String,
    pub key: Uuid,
    pub secret: String,
}
pub async fn insert(db: &Db) -> Identity {
    let user = Uuid::new_v4();
    let organization = Uuid::new_v4();
    let tenant = organization.simple().to_string();
    let key = Uuid::new_v4();
    let secret = format!("oxs_{}", Uuid::new_v4().simple());
    let mut tx = db.pool().begin().await.unwrap();
    sqlx::query("INSERT INTO oxsum.users(user_id,email,email_normalized,password_hash) VALUES($1,$2,$2,'historical-unused-password')")
        .bind(user).bind(format!("{user}@example.com")).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO oxsum.organizations(organization_id,name,tenant_id,kind) VALUES($1,'Historical customer',$2,'personal')")
        .bind(organization).bind(&tenant).execute(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO oxsum.memberships(organization_id,user_id,role) VALUES($1,$2,'owner')",
    )
    .bind(organization)
    .bind(user)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("INSERT INTO oxsum.api_keys(key_id,organization_id,prefix,secret_hash,created_by) VALUES($1,$2,'oxs_fixture',$3,$4)")
        .bind(key).bind(organization).bind(Sha256::digest(secret.as_bytes()).to_vec()).bind(user).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    Identity {
        organization,
        tenant,
        key,
        secret,
    }
}
