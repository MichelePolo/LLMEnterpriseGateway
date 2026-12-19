//! Shared counter store (ADR-0011): the interface the limiter talks to, and its
//! implementation over the Redis protocol (Valkey, Redis 8, managed services).
//!
//! Two kinds of exchange (ADR-0042):
//! - at admission the limiter asks once: a script checks the limits of the key's chain
//!   against the totals of every node, then counts the request and takes its leases;
//! - a background task pushes tokens and spend, reads the totals back, renews the leases
//!   of the requests in flight and removes those of the finished ones.

use async_trait::async_trait;

/// One increment: key, amount (0 only reads), seconds before the key expires.
pub type Add = (String, i64, u64);

/// A lease: the sorted set of a level and the member of one request in flight.
pub type Lease = (String, String);

/// How long a lease lives without being renewed: the slots of a dead node come back
/// after this long.
pub const LEASE_TTL_MS: u64 = 15_000;

/// One limit of a key's chain, as the admission script sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// A window of requests: refused if the total plus one passes the limit, otherwise
    /// counted. `ttl` is the seconds before the window expires in the store.
    Requests { key: String, limit: u64, ttl: u64 },
    /// A window of tokens: refused once the total reaches the limit. Never counted here:
    /// tokens are known when the response ends.
    Tokens { key: String, limit: u64 },
    /// Concurrent requests: refused when the live leases reach the limit, otherwise the
    /// request takes a lease.
    Concurrent { key: String, limit: u64 },
}

/// The answer of the store to an admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// The check that refused the request, by position; `None` if it was admitted. A
    /// refused request counts nothing and takes no lease.
    pub refused: Option<usize>,
    /// What the store holds for each check after the call: the total of a window, the
    /// live leases of a set.
    pub totals: Vec<u64>,
}

#[async_trait]
pub trait CounterStore: Send + Sync {
    /// Adds every amount and returns the new totals, in order.
    async fn add(&self, ops: &[Add]) -> Result<Vec<i64>, String>;
    /// Current values of the keys, 0 for missing ones.
    async fn get(&self, keys: &[String]) -> Result<Vec<i64>, String>;
    /// Checks every limit against what every node counted, then counts the request and
    /// takes `lease` in every set, all in one atomic step.
    async fn admit(&self, checks: &[Check], lease: &str) -> Result<Verdict, String>;
    /// Writes the leases again with a new expiry; a missing one is put back.
    async fn renew(&self, leases: &[Lease]) -> Result<(), String>;
    /// Removes the leases of finished requests.
    async fn release(&self, leases: &[Lease]) -> Result<(), String>;
}

/// The admission, atomic on the store. Expiries use the clock of the store, so the clocks
/// of the nodes do not matter.
///
/// `KEYS[i]` is one check. `ARGV`: lease, lease lifetime in ms, then for every check its
/// kind (`r` requests, `t` tokens, `c` concurrent), its limit and the seconds before a
/// window expires. Returns the position of the check that refused (0 if admitted) and
/// then what each key holds.
const ADMIT: &str = r"
local lease, ttl = ARGV[1], tonumber(ARGV[2])
local t = redis.call('TIME')
local now = t[1] * 1000 + math.floor(t[2] / 1000)
local n = #KEYS
local out = {0}
for i = 1, n do
  local kind, limit = ARGV[3 * i], tonumber(ARGV[3 * i + 1])
  local total
  if kind == 'c' then
    redis.call('ZREMRANGEBYSCORE', KEYS[i], '-inf', now)
    total = redis.call('ZCARD', KEYS[i])
    if out[1] == 0 and total >= limit then out[1] = i end
  else
    total = tonumber(redis.call('GET', KEYS[i]) or '0')
    if out[1] == 0 and kind == 'r' and total + 1 > limit then out[1] = i end
    if out[1] == 0 and kind == 't' and total >= limit then out[1] = i end
  end
  out[i + 1] = total
end
if out[1] == 0 then
  for i = 1, n do
    local kind = ARGV[3 * i]
    if kind == 'r' then
      out[i + 1] = redis.call('INCRBY', KEYS[i], 1)
      redis.call('EXPIRE', KEYS[i], tonumber(ARGV[3 * i + 2]))
    elseif kind == 'c' then
      redis.call('ZADD', KEYS[i], now + ttl, lease)
      redis.call('PEXPIRE', KEYS[i], ttl * 2)
      out[i + 1] = out[i + 1] + 1
    end
  end
end
return out
";

/// Renewal: `KEYS[i]` is a set and `ARGV[i + 1]` the lease to write in it; `ARGV[1]` is the
/// lease lifetime in ms.
const RENEW: &str = r"
local ttl = tonumber(ARGV[1])
local t = redis.call('TIME')
local expiry = t[1] * 1000 + math.floor(t[2] / 1000) + ttl
for i = 1, #KEYS do
  redis.call('ZADD', KEYS[i], expiry, ARGV[i + 1])
  redis.call('PEXPIRE', KEYS[i], ttl * 2)
end
return #KEYS
";

/// [`CounterStore`] over the Redis protocol.
pub struct Valkey {
    conn: redis::aio::ConnectionManager,
    admit: redis::Script,
    renew: redis::Script,
    lease_ttl_ms: u64,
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
        Ok(Self {
            conn,
            admit: redis::Script::new(ADMIT),
            renew: redis::Script::new(RENEW),
            lease_ttl_ms: LEASE_TTL_MS,
        })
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

    async fn admit(&self, checks: &[Check], lease: &str) -> Result<Verdict, String> {
        let mut call = self.admit.prepare_invoke();
        call.arg(lease).arg(self.lease_ttl_ms);
        for check in checks {
            let (key, kind, limit, ttl) = match check {
                Check::Requests { key, limit, ttl } => (key, "r", *limit, *ttl),
                Check::Tokens { key, limit } => (key, "t", *limit, 0),
                Check::Concurrent { key, limit } => (key, "c", *limit, 0),
            };
            call.key(key).arg(kind).arg(limit).arg(ttl);
        }
        let mut conn = self.conn.clone();
        let reply: Vec<i64> = call
            .invoke_async(&mut conn)
            .await
            .map_err(|e| e.to_string())?;
        let (first, totals) = reply
            .split_first()
            .filter(|(_, totals)| totals.len() == checks.len())
            .ok_or("the admission script answered with the wrong length")?;
        Ok(Verdict {
            refused: usize::try_from(*first).ok().and_then(|i| i.checked_sub(1)),
            totals: totals
                .iter()
                .map(|t| u64::try_from(*t).unwrap_or(0))
                .collect(),
        })
    }

    async fn renew(&self, leases: &[Lease]) -> Result<(), String> {
        if leases.is_empty() {
            return Ok(());
        }
        let mut call = self.renew.prepare_invoke();
        call.arg(self.lease_ttl_ms);
        for (set, lease) in leases {
            call.key(set).arg(lease);
        }
        let mut conn = self.conn.clone();
        call.invoke_async::<i64>(&mut conn)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    async fn release(&self, leases: &[Lease]) -> Result<(), String> {
        if leases.is_empty() {
            return Ok(());
        }
        let mut pipe = redis::pipe();
        for (set, lease) in leases {
            pipe.cmd("ZREM").arg(set).arg(lease).ignore();
        }
        let mut conn = self.conn.clone();
        pipe.query_async(&mut conn).await.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub(crate) mod memory {
    //! An in-memory store shared by several limiters in tests, as Valkey is shared by
    //! several nodes. It follows the scripts step by step: the contract tests below run
    //! on both.

    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

    use super::*;

    #[derive(Default)]
    struct Data {
        values: HashMap<String, i64>,
        /// Set → lease → expiry on the clock of the store, in ms.
        leases: HashMap<String, HashMap<String, i64>>,
    }

    pub struct Memory {
        data: Mutex<Data>,
        /// Every call fails.
        pub down: AtomicBool,
        /// An admission never answers.
        pub hang: AtomicBool,
        /// The clock of the store, in ms: tests move it to let leases expire.
        pub now_ms: AtomicI64,
        /// Admissions asked so far.
        pub admissions: AtomicU64,
        pub lease_ttl_ms: i64,
    }

    impl Default for Memory {
        fn default() -> Self {
            Self {
                data: Mutex::default(),
                down: AtomicBool::new(false),
                hang: AtomicBool::new(false),
                now_ms: AtomicI64::new(0),
                admissions: AtomicU64::new(0),
                lease_ttl_ms: i64::try_from(LEASE_TTL_MS).unwrap(),
            }
        }
    }

    impl Memory {
        fn up(&self) -> Result<(), String> {
            if self.down.load(Ordering::Relaxed) {
                Err("down".into())
            } else {
                Ok(())
            }
        }

        /// What a key holds: a counter, or the leases of a set, expired ones included.
        pub fn value(&self, key: &str) -> i64 {
            let data = self.data.lock().unwrap();
            data.values.get(key).copied().unwrap_or_else(|| {
                data.leases
                    .get(key)
                    .map_or(0, |set| i64::try_from(set.len()).unwrap())
            })
        }

        /// Loses everything, as a store restarted without persistence.
        pub fn flush(&self) {
            *self.data.lock().unwrap() = Data::default();
        }
    }

    #[async_trait]
    impl CounterStore for Memory {
        async fn add(&self, ops: &[Add]) -> Result<Vec<i64>, String> {
            self.up()?;
            let mut data = self.data.lock().unwrap();
            Ok(ops
                .iter()
                .map(|(k, a, _)| {
                    let e = data.values.entry(k.clone()).or_default();
                    *e += a;
                    *e
                })
                .collect())
        }

        async fn get(&self, keys: &[String]) -> Result<Vec<i64>, String> {
            self.up()?;
            let data = self.data.lock().unwrap();
            Ok(keys
                .iter()
                .map(|k| data.values.get(k).copied().unwrap_or(0))
                .collect())
        }

        async fn admit(&self, checks: &[Check], lease: &str) -> Result<Verdict, String> {
            self.admissions.fetch_add(1, Ordering::Relaxed);
            if self.hang.load(Ordering::Relaxed) {
                std::future::pending::<()>().await;
            }
            self.up()?;
            let now = self.now_ms.load(Ordering::Relaxed);
            let mut data = self.data.lock().unwrap();
            let mut refused = None;
            let mut totals = Vec::with_capacity(checks.len());
            for (i, check) in checks.iter().enumerate() {
                let (total, over) = match check {
                    Check::Requests { key, limit, .. } => {
                        let t = u64::try_from(data.values.get(key).copied().unwrap_or(0)).unwrap();
                        (t, t + 1 > *limit)
                    }
                    Check::Tokens { key, limit } => {
                        let t = u64::try_from(data.values.get(key).copied().unwrap_or(0)).unwrap();
                        (t, t >= *limit)
                    }
                    Check::Concurrent { key, limit } => {
                        let set = data.leases.entry(key.clone()).or_default();
                        set.retain(|_, expiry| *expiry > now);
                        let t = u64::try_from(set.len()).unwrap();
                        (t, t >= *limit)
                    }
                };
                if over && refused.is_none() {
                    refused = Some(i);
                }
                totals.push(total);
            }
            if refused.is_none() {
                for (check, total) in checks.iter().zip(totals.iter_mut()) {
                    match check {
                        Check::Requests { key, .. } => {
                            *data.values.entry(key.clone()).or_default() += 1;
                            *total += 1;
                        }
                        Check::Tokens { .. } => {}
                        Check::Concurrent { key, .. } => {
                            data.leases
                                .entry(key.clone())
                                .or_default()
                                .insert(lease.to_string(), now + self.lease_ttl_ms);
                            *total += 1;
                        }
                    }
                }
            }
            Ok(Verdict { refused, totals })
        }

        async fn renew(&self, leases: &[Lease]) -> Result<(), String> {
            self.up()?;
            let expiry = self.now_ms.load(Ordering::Relaxed) + self.lease_ttl_ms;
            let mut data = self.data.lock().unwrap();
            for (set, lease) in leases {
                data.leases
                    .entry(set.clone())
                    .or_default()
                    .insert(lease.clone(), expiry);
            }
            Ok(())
        }

        async fn release(&self, leases: &[Lease]) -> Result<(), String> {
            self.up()?;
            let mut data = self.data.lock().unwrap();
            for (set, lease) in leases {
                if let Some(s) = data.leases.get_mut(set) {
                    s.remove(lease);
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    //! The contract of the store, on the in-memory one always and on a real Valkey when
    //! `LGW_TEST_COUNTER_STORE_URL` is set (the CI sets it).

    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use super::memory::Memory;
    use super::*;

    /// Lease lifetime in these tests: short, so that a real store can let it pass.
    const TTL_MS: u64 = 1000;

    /// How time passes on the store under test.
    enum Clock<'a> {
        Moved(&'a Memory),
        Real,
    }

    impl Clock<'_> {
        async fn pass(&self, ms: u64) {
            match self {
                Clock::Moved(m) => {
                    m.now_ms
                        .fetch_add(i64::try_from(ms).unwrap(), Ordering::Relaxed);
                }
                Clock::Real => tokio::time::sleep(Duration::from_millis(ms)).await,
            }
        }
    }

    fn requests(key: &str, limit: u64) -> Check {
        Check::Requests {
            key: key.to_string(),
            limit,
            ttl: 30,
        }
    }

    fn concurrent(key: &str, limit: u64) -> Check {
        Check::Concurrent {
            key: key.to_string(),
            limit,
        }
    }

    async fn admitted(store: &dyn CounterStore, checks: &[Check], lease: &str) -> bool {
        store.admit(checks, lease).await.unwrap().refused.is_none()
    }

    async fn contract(store: &dyn CounterStore, clock: Clock<'_>, prefix: &str) {
        let (rl, tok, cc, cc2) = (
            format!("{prefix}:rl"),
            format!("{prefix}:tok"),
            format!("{prefix}:cc"),
            format!("{prefix}:cc2"),
        );

        // Requests: counted up to the limit, then refused without counting.
        let window = [requests(&rl, 2)];
        let first = store.admit(&window, "a").await.unwrap();
        assert_eq!((first.refused, first.totals.as_slice()), (None, &[1][..]));
        assert!(admitted(store, &window, "b").await);
        let third = store.admit(&window, "c").await.unwrap();
        assert_eq!(
            (third.refused, third.totals.as_slice()),
            (Some(0), &[2][..])
        );
        assert_eq!(store.get(std::slice::from_ref(&rl)).await.unwrap(), [2]);

        // Tokens: read, never counted; refused once the total reaches the limit.
        let tokens = [Check::Tokens {
            key: tok.clone(),
            limit: 100,
        }];
        let unknown = store.admit(&tokens, "a").await.unwrap();
        assert_eq!(
            (unknown.refused, unknown.totals.as_slice()),
            (None, &[0][..])
        );
        store.add(&[(tok.clone(), 100, 30)]).await.unwrap();
        let full = store.admit(&tokens, "a").await.unwrap();
        assert_eq!(
            (full.refused, full.totals.as_slice()),
            (Some(0), &[100][..])
        );

        // Concurrent requests: one lease each, up to the limit.
        let slots = [concurrent(&cc, 2)];
        assert!(admitted(store, &slots, "n1:1").await);
        let second = store.admit(&slots, "n1:2").await.unwrap();
        assert_eq!((second.refused, second.totals.as_slice()), (None, &[2][..]));
        let third = store.admit(&slots, "n2:1").await.unwrap();
        assert_eq!(
            (third.refused, third.totals.as_slice()),
            (Some(0), &[2][..])
        );

        // A release frees its slot at once.
        store
            .release(&[(cc.clone(), "n1:1".to_string())])
            .await
            .unwrap();
        assert!(admitted(store, &slots, "n2:1").await);

        // Everything is checked before anything is counted: a request refused by the
        // second check leaves the first as it was.
        let fresh = format!("{prefix}:rl2");
        let both = [requests(&fresh, 5), concurrent(&cc, 2)];
        let refused = store.admit(&both, "n2:2").await.unwrap();
        assert_eq!(
            (refused.refused, refused.totals.as_slice()),
            (Some(1), &[0, 2][..])
        );
        assert_eq!(store.get(std::slice::from_ref(&fresh)).await.unwrap(), [0]);

        // A renewed lease lives on, the others expire: the slots of a dead node come back.
        clock.pass(TTL_MS * 3 / 4).await;
        store
            .renew(&[(cc.clone(), "n2:1".to_string())])
            .await
            .unwrap();
        clock.pass(TTL_MS / 2).await;
        let after = store.admit(&slots, "n3:1").await.unwrap();
        assert_eq!((after.refused, after.totals.as_slice()), (None, &[2][..]));
        assert!(!admitted(store, &slots, "n3:2").await);

        // A renewal puts back a lease the store lost, and all of them expire in the end.
        let lost = [(cc2.clone(), "n1:9".to_string())];
        store.renew(&lost).await.unwrap();
        assert!(!admitted(store, &[concurrent(&cc2, 1)], "n2:9").await);
        clock.pass(TTL_MS + TTL_MS / 4).await;
        assert!(admitted(store, &[concurrent(&cc2, 1)], "n2:9").await);
        store
            .release(&[
                (cc2, "n2:9".to_string()),
                (cc.clone(), "n3:1".to_string()),
                (cc, "n2:1".to_string()),
            ])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_in_memory_store_follows_the_contract() {
        let mut store = Memory::default();
        store.lease_ttl_ms = i64::try_from(TTL_MS).unwrap();
        contract(&store, Clock::Moved(&store), "lgw:test").await;
    }

    #[tokio::test]
    async fn valkey_follows_the_contract() {
        let Ok(url) = std::env::var("LGW_TEST_COUNTER_STORE_URL") else {
            eprintln!("LGW_TEST_COUNTER_STORE_URL not set: skipping the test on a real store");
            return;
        };
        let mut store = Valkey::connect(&url).await.unwrap();
        store.lease_ttl_ms = TTL_MS;
        // Its own keys, so that runs do not meet; they expire by themselves.
        let prefix = format!("lgw:test:{}", uuid::Uuid::new_v4().simple());
        contract(&store, Clock::Real, &prefix).await;
    }

    #[tokio::test]
    async fn valkey_runs_the_scripts_again_after_the_store_forgets_them() {
        let Ok(url) = std::env::var("LGW_TEST_COUNTER_STORE_URL") else {
            return;
        };
        let store = Valkey::connect(&url).await.unwrap();
        let key = format!("lgw:test:{}:rl", uuid::Uuid::new_v4().simple());
        assert!(admitted(&store, &[requests(&key, 5)], "a").await);
        // A restarted store has no script loaded.
        let mut conn = store.conn.clone();
        redis::cmd("SCRIPT")
            .arg("FLUSH")
            .query_async::<()>(&mut conn)
            .await
            .unwrap();
        let again = store.admit(&[requests(&key, 5)], "a").await.unwrap();
        assert_eq!(again.totals, [2]);
        store
            .renew(&[(format!("{key}:cc"), "a".into())])
            .await
            .unwrap();
        store
            .release(&[(format!("{key}:cc"), "a".into())])
            .await
            .unwrap();
    }
}
