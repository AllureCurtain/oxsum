//! Regression tests for the binary's shared service drain.
#![allow(clippy::unwrap_used)]

use std::future;
use std::task::Poll;

use tokio::sync::oneshot;

#[tokio::test]
async fn completed_sync_waits_for_http_and_processor_drain() {
    let (http_done, http) = oneshot::channel();
    let (processor_done, processor) = oneshot::channel();
    let services = super::drain_services(
        async {
            http.await.unwrap();
            Ok(())
        },
        async {
            processor.await.unwrap();
            Ok(())
        },
        async { Ok(()) },
        future::pending(),
    );
    tokio::pin!(services);
    assert!(matches!(futures_util::poll!(&mut services), Poll::Pending));
    http_done.send(()).unwrap();
    assert!(matches!(futures_util::poll!(&mut services), Poll::Pending));
    processor_done.send(()).unwrap();
    services.await.unwrap();
}

#[tokio::test]
async fn deadline_bounds_a_service_that_does_not_drain() {
    super::drain_services(
        future::pending(),
        future::pending(),
        async { Ok(()) },
        async {},
    )
    .await
    .unwrap();
}
