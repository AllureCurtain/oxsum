//! Native conditions restrict selection to the exact routes admitted by ExtProc.
use std::collections::BTreeMap;
use std::io;

use oxsum_core::gateway_config::GatewayConfigSnapshot;
use serde_json::{Value, json};
use uuid::Uuid;

fn allowed(grant: &str) -> String {
    format!("request.headers['x-oxsum-admitted-routes'].contains('|{grant}|')")
}

/// Build weighted intervals; an ungranted target has no interval.
fn intervals(targets: &[(String, String, u64)]) -> Vec<Value> {
    let weights: Vec<_> = targets
        .iter()
        .map(|(_, grant, weight)| format!("({grant} ? {weight} : 0)"))
        .collect();
    let total = weights.join(" + ");
    let sample = format!("(int(request.headers['x-oxsum-route-seed']) % ({total}))");
    let mut cumulative = String::from("0");
    targets
        .iter()
        .zip(weights)
        .map(|((model, grant, _), weight)| {
            let upper = format!("{cumulative} + {weight}");
            let condition = json!({"when":format!("{grant} && {sample} >= ({cumulative}) && {sample} < ({upper})"),"model":model});
            cumulative = upper;
            condition
        })
        .collect()
}

pub(super) fn restrict_weights(
    models: &mut [Value],
    weighted: &BTreeMap<String, Vec<Value>>,
    snapshot: &GatewayConfigSnapshot,
) -> io::Result<()> {
    for (public, targets) in weighted {
        if targets.len() < 2 {
            continue;
        }
        let mut eligible = Vec::new();
        for target in targets {
            let pool = target["model"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing compiled pool name"))?;
            let grants: Vec<_> = snapshot
                .routes
                .iter()
                .filter(|route| {
                    route.public_model == *public
                        && format!(
                            "oxsum-pool-{}",
                            Uuid::new_v5(&route.channel_id, public.as_bytes()).simple()
                        ) == pool
                })
                .map(|route| allowed(&super::route_grant(route)))
                .collect();
            let weight = target["weight"]
                .as_u64()
                .ok_or_else(|| io::Error::other("missing compiled channel weight"))?;
            eligible.push((
                pool.to_owned(),
                format!("({})", grants.join(" || ")),
                weight,
            ));
        }
        let model = models
            .iter_mut()
            .find(|model| model["name"] == *public)
            .ok_or_else(|| io::Error::other("missing compiled public model"))?;
        model["routing"] = json!({"conditional":{"targets":intervals(&eligible)}});
    }
    Ok(())
}

/// v1.8.0 selects failover members before authorization. Keep native health
/// selection when every member is admitted; restricted subsets use conditional
/// priority groups and durable credential governance, with no POST replay.
pub(super) fn restrict_failovers(
    models: &mut Vec<Value>,
    grants: &BTreeMap<String, String>,
    namespace: &Uuid,
) -> io::Result<()> {
    let mut full_pools = Vec::new();
    for model in models.iter_mut() {
        let Some(targets) = model["routing"]["failover"]["targets"].as_array() else {
            continue;
        };
        if targets.len() < 2 {
            continue;
        }
        let mut priorities = BTreeMap::<u64, Vec<(String, String, u64)>>::new();
        let mut all = Vec::new();
        for target in targets {
            let name = target["model"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing compiled failover target"))?;
            let grant = grants
                .get(name)
                .ok_or_else(|| io::Error::other("missing compiled route grant"))?;
            let condition = allowed(grant);
            all.push(condition.clone());
            let priority = target["priority"]
                .as_u64()
                .ok_or_else(|| io::Error::other("missing compiled failover priority"))?;
            priorities
                .entry(priority)
                .or_default()
                .push((name.to_owned(), condition, 1));
        }
        let name = model["name"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing compiled failover name"))?;
        let full_name = format!(
            "oxsum-authorized-{}",
            Uuid::new_v5(namespace, name.as_bytes()).simple()
        );
        full_pools.push(json!({"name":full_name,"routing":model["routing"].clone()}));
        let mut conditions = vec![json!({"when":all.join(" && "),"model":full_name})];
        for targets in priorities.values() {
            conditions.extend(intervals(targets));
        }
        model["routing"] = json!({"conditional":{"targets":conditions}});
    }
    for pool in full_pools {
        if models.iter().any(|model| model["name"] == pool["name"]) {
            return Err(io::Error::other(
                "public model collides with an authorized pool",
            ));
        }
        models.push(pool);
    }
    Ok(())
}
