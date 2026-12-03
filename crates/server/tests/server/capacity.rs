//! Reproducible D09 and endurance load on real listeners and scratch PostgreSQL.
#[path = "capacity/checkpoint.rs"]
mod checkpoint;
#[path = "capacity/harness.rs"]
mod harness;
#[path = "capacity/measurement.rs"]
mod measurement;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit sustained capacity measurement; scripts/soak.sh provisions an isolated database"]
async fn gateway_capacity_and_accounting() {
    harness::run().await;
}
