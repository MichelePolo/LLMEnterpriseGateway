//! Shared counter store (ADR-0011): the interface the limiter syncs with, and its
//! implementation over the Redis protocol (Valkey, Redis 8, managed services).
//!
//! The limiter never waits for the store on the request path: a background task pushes
//! what the node counted and reads back the totals of every node.

use async_trait::async_trait;

/// One increment: key, amount (0 only reads), seconds before the key expires.
pub type Add = (String, i64, u64);

#[async_trait]
pub trait CounterStore: Send + Sync {
    /// Adds every amount and returns the new totals, in order.
    async fn add(&self, ops: &[Add]) -> Result<Vec<i64>, String>;
    /// Current values of the keys, 0 for missing ones.
    async fn get(&self, keys: &[String]) -> Result<Vec<i64>, String>;
}

/// [`CounterStore`] over the Redis protocol.
pub struct Valkey {
    conn: redis::aio::ConnectionManager,
}

impl Valkey {
    /// Connects once; the manager reconnects by itself afterwards.
    pub async fn connect(url: &str) -> Result<Self, String> {
        let client = redis::Client::open(url).map_err(|e| e.to_string())?;
        let config = redis::aio::ConnectionManagerConfig::new()
            .set_connection_timeout(Some(std::time::Duration::from_secs(2)))
            .set_response_timeout(Some(std::time::Duration::from_secs(2)));
        let conn = client
            .get_connection_manager_with_config(config)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }
}

#[async_trait]
impl CounterStore for Valkey {
    async fn add(&self, ops: &[Add]) -> Result<Vec<i64>, String> {
        if ops.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        for (key, amount, ttl) in ops {
            pipe.cmd("INCRBY").arg(key).arg(*amount);
            pipe.cmd("EXPIRE").arg(key).arg(*ttl).ignore();
        }
        let mut conn = self.conn.clone();
        pipe.query_async(&mut conn).await.map_err(|e| e.to_string())
    }

    async fn get(&self, keys: &[String]) -> Result<Vec<i64>, String> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.conn.clone();
        let values: Vec<Option<i64>> = redis::cmd("MGET")
            .arg(keys)
            .query_async(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok(values.into_iter().map(Option::unwrap_or_default).collect())
    }
}

#[cfg(test)]
pub(crate) mod memory {
    //! An in-memory store shared by several limiters in tests, as Valkey is shared by
    //! several nodes.

    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[derive(Default)]
    pub struct Memory {
        values: Mutex<HashMap<String, i64>>,
        pub down: AtomicBool,
    }

    #[async_trait]
    impl CounterStore for Memory {
        async fn add(&self, ops: &[Add]) -> Result<Vec<i64>, String> {
            if self.down.load(Ordering::Relaxed) {
                return Err("down".into());
            }
            let mut v = self.values.lock().unwrap();
            Ok(ops
                .iter()
                .map(|(k, a, _)| {
                    let e = v.entry(k.clone()).or_default();
                    *e += a;
                    *e
                })
                .collect())
        }

        async fn get(&self, keys: &[String]) -> Result<Vec<i64>, String> {
            if self.down.load(Ordering::Relaxed) {
                return Err("down".into());
            }
            let v = self.values.lock().unwrap();
            Ok(keys
                .iter()
                .map(|k| v.get(k).copied().unwrap_or(0))
                .collect())
        }
    }
}
