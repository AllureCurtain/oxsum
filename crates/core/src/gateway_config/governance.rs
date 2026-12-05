//! Persisted credential isolation and bounded catalog-probe observations.

use serde::Serialize;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::GatewayRoute;
use crate::{Db, WalletError};

/// One model/credential catalog observation, without provider payloads or secrets.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayProbe {
    /// Stable configured channel.
    pub channel_id: Uuid,
    /// Operator-visible channel name.
    pub channel: String,
    /// Credential identity, never its key.
    pub credential_id: Uuid,
    /// Configured supplier model.
    pub model: String,
    /// Healthy, quarantined, cooldown, backoff or unavailable.
    pub state: String,
    /// Provider HTTP status; absent on transport failure.
    pub status: Option<i32>,
    /// Whole catalog read latency in milliseconds.
    pub latency_ms: i64,
    /// Database observation time.
    #[serde(with = "time::serde::rfc3339")]
    pub checked_at: OffsetDateTime,
}

/// A durable bad-key alert remains visible until operator reactivation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAlert {
    /// Stable configured channel.
    pub channel_id: Uuid,
    /// Operator-visible channel name.
    pub channel: String,
    /// Isolated credential identity.
    pub credential_id: Uuid,
    /// Bounded classifier; no raw provider error.
    pub reason: String,
    /// Most recent isolation time.
    #[serde(with = "time::serde::rfc3339")]
    pub observed_at: OffsetDateTime,
}

impl Db {
    /// Apply one attributed outcome only while its credential and endpoint remain current.
    /// Never retries an inference or re-enables a credential. Success does not undo
    /// a concurrent cooldown. The trigger publishes the new exclusion to the proxy.
    pub async fn note_gateway_outcome(
        &self,
        route: &GatewayRoute,
        status: Option<u16>,
        latency_ms: i64,
        probe: bool,
    ) -> Result<(), WalletError> {
        let mut tx = self.pool().begin().await?;
        Self::note_gateway_outcome_in(&mut tx, route, status, latency_ms, probe).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Record operational health using an existing transaction, avoiding nested pool acquisition.
    pub async fn note_gateway_outcome_in(
        connection: &mut sqlx::PgConnection,
        route: &GatewayRoute,
        status: Option<u16>,
        latency_ms: i64,
        probe: bool,
    ) -> Result<(), WalletError> {
        let failures: Option<i32> = sqlx::query_scalar("SELECT cr.gateway_failures FROM oxsum.channel_credentials cr JOIN oxsum.channels c USING(channel_id) WHERE cr.credential_id=$1 AND cr.api_key_sealed=$2 AND c.base_url=$3 AND c.protocol=$4 AND cr.status='active' FOR UPDATE OF cr")
            .bind(route.credential_id).bind(&route.api_key_sealed).bind(&route.base_url).bind(&route.protocol).fetch_optional(&mut *connection).await?;
        let Some(failures) = failures else {
            return Ok(());
        };
        let (state, seconds) = match status {
            Some(200..=299) => ("healthy", 0_i32),
            Some(401..=403) => ("quarantined", 0),
            Some(429) => ("cooldown", 60),
            None | Some(500..=599) => (
                "backoff",
                5_i32.saturating_mul(1_i32 << failures.min(6)).min(300),
            ),
            _ => ("unavailable", 0),
        };
        if state == "quarantined" {
            let reason = format!("http_{}", status.unwrap_or(0));
            sqlx::query("UPDATE oxsum.channel_credentials SET status='disabled',last_error=$2,gateway_failures=LEAST(gateway_failures+1,1000),last_used_at=clock_timestamp() WHERE credential_id=$1").bind(route.credential_id).bind(&reason).execute(&mut *connection).await?;
            sqlx::query("INSERT INTO oxsum.gateway_alerts(credential_id,reason) VALUES($1,$2) ON CONFLICT(credential_id) DO UPDATE SET reason=EXCLUDED.reason,observed_at=clock_timestamp()").bind(route.credential_id).bind(&reason).execute(&mut *connection).await?;
        } else if seconds > 0 {
            sqlx::query("UPDATE oxsum.channel_credentials SET cooldown_until=GREATEST(cooldown_until,clock_timestamp()+make_interval(secs=>$2)),last_error=$3,gateway_failures=LEAST(gateway_failures+1,1000),last_used_at=clock_timestamp() WHERE credential_id=$1")
                .bind(route.credential_id).bind(f64::from(seconds)).bind(state).execute(&mut *connection).await?;
        } else if state == "healthy" {
            sqlx::query("UPDATE oxsum.channel_credentials SET gateway_failures=0,last_used_at=clock_timestamp() WHERE credential_id=$1").bind(route.credential_id).execute(&mut *connection).await?;
        }
        if probe {
            sqlx::query("INSERT INTO oxsum.gateway_probes(credential_id,model,state,status,latency_ms) VALUES($1,$2,$3,$4,$5) ON CONFLICT(credential_id,model) DO UPDATE SET state=EXCLUDED.state,status=EXCLUDED.status,latency_ms=EXCLUDED.latency_ms,checked_at=clock_timestamp()")
                .bind(route.credential_id).bind(&route.upstream_model).bind(state).bind(status.map(i32::from)).bind(latency_ms.max(0)).execute(&mut *connection).await?;
        }
        Ok(())
    }

    /// Most recent 500 model probe observations for the singleton Business.
    pub async fn gateway_probes(&self) -> Result<Vec<GatewayProbe>, WalletError> {
        sqlx::query("SELECT c.channel_id,c.name,cr.credential_id,p.* FROM oxsum.gateway_probes p JOIN oxsum.channel_credentials cr USING(credential_id) JOIN oxsum.channels c USING(channel_id) WHERE c.business_id=oxsum.default_business_id() ORDER BY p.checked_at DESC LIMIT 500")
            .fetch_all(self.pool()).await?.iter().map(|r| Ok(GatewayProbe {
                channel_id:r.try_get("channel_id")?,channel:r.try_get("name")?,credential_id:r.try_get("credential_id")?,model:r.try_get("model")?,state:r.try_get("state")?,status:r.try_get("status")?,latency_ms:r.try_get("latency_ms")?,checked_at:r.try_get("checked_at")?,
            })).collect()
    }

    /// Current disabled-key alerts, capped at 500 and free of provider diagnostics.
    pub async fn gateway_alerts(&self) -> Result<Vec<GatewayAlert>, WalletError> {
        sqlx::query("SELECT c.channel_id,c.name,cr.credential_id,a.reason,a.observed_at FROM oxsum.gateway_alerts a JOIN oxsum.channel_credentials cr USING(credential_id) JOIN oxsum.channels c USING(channel_id) WHERE c.business_id=oxsum.default_business_id() AND cr.status='disabled' ORDER BY a.observed_at DESC LIMIT 500")
            .fetch_all(self.pool()).await?.iter().map(|r| Ok(GatewayAlert {
                channel_id:r.try_get("channel_id")?,channel:r.try_get("name")?,credential_id:r.try_get("credential_id")?,reason:r.try_get("reason")?,observed_at:r.try_get("observed_at")?,
            })).collect()
    }
}
