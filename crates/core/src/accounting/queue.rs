//! Bounded customer serialization before a financial owner checks out SQL.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

struct Queue {
    // Retain the identity allocation, not the pool or connection credentials in
    // a string key. Clones of one pool share this Arc; independent pools do not.
    _pool_identity: Arc<PgConnectOptions>,
    capacity: Arc<Semaphore>,
    serial: Arc<Semaphore>,
}

type QueueMap = HashMap<(usize, Uuid), Weak<Queue>>;
static QUEUES: LazyLock<Mutex<QueueMap>> = LazyLock::new(Mutex::default);
const QUEUE_CAPACITY: usize = 256;
const QUEUE_WAIT: Duration = Duration::from_secs(5);

pub(super) struct CustomerPermit {
    pub(super) customer: Uuid,
    _queue: Arc<Queue>,
    _capacity: OwnedSemaphorePermit,
    _serial: OwnedSemaphorePermit,
}

pub(super) async fn acquire(pool: &PgPool, customer: Uuid) -> Result<CustomerPermit, sqlx::Error> {
    let queue = queue(pool, customer);
    let capacity = queue
        .capacity
        .clone()
        .try_acquire_owned()
        .map_err(|_| sqlx::Error::PoolTimedOut)?;
    let serial = tokio::time::timeout(QUEUE_WAIT, queue.serial.clone().acquire_owned())
        .await
        .map_err(|_| sqlx::Error::PoolTimedOut)?
        .map_err(|_| sqlx::Error::PoolClosed)?;
    Ok(CustomerPermit {
        customer,
        _queue: queue,
        _capacity: capacity,
        _serial: serial,
    })
}

fn queue(pool: &PgPool, customer: Uuid) -> Arc<Queue> {
    let identity = pool.connect_options();
    let key = (Arc::as_ptr(&identity) as usize, customer);
    {
        #[expect(
            clippy::expect_used,
            reason = "poisoned financial queue state must fail closed"
        )]
        let mut queues = QUEUES.lock().expect("customer queue mutex poisoned");
        queues.retain(|_, queue| queue.strong_count() > 0);
        if let Some(queue) = queues.get(&key).and_then(Weak::upgrade) {
            queue
        } else {
            let queue = Arc::new(Queue {
                _pool_identity: identity,
                capacity: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
                serial: Arc::new(Semaphore::new(1)),
            });
            queues.insert(key, Arc::downgrade(&queue));
            queue
        }
    }
}

pub(super) fn try_acquire(pool: &PgPool, customer: Uuid) -> Option<CustomerPermit> {
    let queue = queue(pool, customer);
    let capacity = queue.capacity.clone().try_acquire_owned().ok()?;
    let serial = queue.serial.clone().try_acquire_owned().ok()?;
    Some(CustomerPermit {
        customer,
        _queue: queue,
        _capacity: capacity,
        _serial: serial,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use sqlx::postgres::PgPoolOptions;
    use tokio::task::JoinSet;

    #[tokio::test]
    async fn full_queue_rejects_before_checkout_and_cancellation_returns_capacity() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://localhost/unused")
            .unwrap();
        let customer = Uuid::new_v4();
        let active = acquire(&pool, customer).await.unwrap();
        let mut waiting = JoinSet::new();
        for _ in 1..QUEUE_CAPACITY {
            let pool = pool.clone();
            waiting.spawn(async move { acquire(&pool, customer).await });
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            while active._queue.capacity.available_permits() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            acquire(&pool, customer).await,
            Err(sqlx::Error::PoolTimedOut)
        ));
        assert_eq!(pool.size(), 0);
        let quiet = acquire(&pool, Uuid::new_v4()).await.unwrap();
        drop(quiet);
        waiting.abort_all();
        while waiting.join_next().await.is_some() {}
        assert_eq!(
            active._queue.capacity.available_permits(),
            QUEUE_CAPACITY - 1
        );
        let weak = Arc::downgrade(&active._queue);
        drop(active);
        assert!(weak.upgrade().is_none());
        let replacement = acquire(&pool, customer).await.unwrap();
        assert_eq!(replacement.customer, customer);
        assert_eq!(pool.size(), 0);
    }

    #[tokio::test]
    async fn pool_clones_share_customer_queue_but_independent_pools_do_not() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://localhost/unused")
            .unwrap();
        let independent = PgPoolOptions::new()
            .connect_lazy("postgres://localhost/unused")
            .unwrap();
        let customer = Uuid::new_v4();
        let active = acquire(&pool, customer).await.unwrap();
        let separate = acquire(&independent, customer).await.unwrap();
        assert!(!Arc::ptr_eq(&active._queue, &separate._queue));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), acquire(&pool.clone(), customer))
                .await
                .is_err()
        );
        assert_eq!(
            active._queue.capacity.available_permits(),
            QUEUE_CAPACITY - 1
        );
        drop(active);
        acquire(&pool, customer).await.unwrap();
    }
}
