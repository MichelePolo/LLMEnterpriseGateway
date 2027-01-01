//! Bootstrap parameters (the only configuration outside the Admin API, ADR-0006) and
//! the shape of the configuration snapshot distributed to data-plane nodes (ADR-0014).

use std::fmt;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

pub mod chat_token;
mod jws;
pub mod money;
pub mod secret_file;
pub mod secrets;
pub mod signed_receipt;
pub mod signing;
mod snapshot;
pub use snapshot::*;

/// A secret value whose `Debug` and `Display` never print the content.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Reads the value; keep the result out of logs.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Missing or malformed bootstrap parameter.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BootstrapError {
    #[error("missing environment variable {0}")]
    Missing(&'static str),
    #[error("invalid value for {name}: {reason}")]
    Invalid { name: &'static str, reason: String },
}

/// Source of variables, so tests do not touch the process environment.
pub trait Env {
    /// Value of a variable, if set and not empty.
    fn get(&self, name: &str) -> Option<String>;
}

/// The real process environment.
pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }
}

fn listen_addr(
    env: &dyn Env,
    name: &'static str,
    default: &str,
) -> Result<SocketAddr, BootstrapError> {
    let raw = env.get(name).unwrap_or_else(|| default.to_string());
    raw.parse()
        .map_err(|e: std::net::AddrParseError| BootstrapError::Invalid {
            name,
            reason: e.to_string(),
        })
}

fn http_url(env: &dyn Env, name: &'static str) -> Result<String, BootstrapError> {
    let raw = env.get(name).ok_or(BootstrapError::Missing(name))?;
    if raw.starts_with("http://") || raw.starts_with("https://") {
        Ok(raw.trim_end_matches('/').to_string())
    } else {
        Err(BootstrapError::Invalid {
            name,
            reason: "must start with http:// or https://".into(),
        })
    }
}

/// The corporate proxy the installation leaves its network through (ADR-0067), for both
/// processes. They belong to the host's network, so they come before any Admin API.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutboundParameters {
    /// `GATEWAY_OUTBOUND_PROXY`: `http://` or `https://`, without credentials.
    pub proxy: Option<String>,
    /// `GATEWAY_OUTBOUND_PROXY_AUTH`: `user:password`.
    pub auth: Option<Secret>,
    /// `GATEWAY_OUTBOUND_CA_FILE`: PEM certificates trusted besides the system's.
    pub ca_file: Option<std::path::PathBuf>,
}

impl OutboundParameters {
    /// Reads the parameters from `env`.
    pub fn from_env(env: &dyn Env) -> Self {
        Self {
            proxy: env.get("GATEWAY_OUTBOUND_PROXY"),
            auth: env.get("GATEWAY_OUTBOUND_PROXY_AUTH").map(Secret::new),
            ca_file: env.get("GATEWAY_OUTBOUND_CA_FILE").map(Into::into),
        }
    }

    /// The variables every other program takes its proxy from, when they are set and ours is
    /// not: the process ignores them, and whoever set them should know.
    pub fn ignored(&self, env: &dyn Env) -> Option<&'static str> {
        if self.proxy.is_some() {
            return None;
        }
        ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
            .into_iter()
            .find(|name| env.get(name).is_some())
    }
}

/// Bootstrap parameters of the `control-plane` process.
#[derive(Debug, Clone)]
pub struct ControlPlaneBootstrap {
    /// `GATEWAY_DATABASE_URL`: PostgreSQL 16+ (ADR-0010).
    pub database_url: Secret,
    /// `GATEWAY_MASTER_KEY`: master encryption key (or a KMS reference, later).
    pub master_key: Secret,
    /// `GATEWAY_PUBLIC_URL`: used for OIDC redirects and links.
    pub public_url: String,
    /// `GATEWAY_ADMIN_LISTEN` (default `0.0.0.0:8081`).
    pub listen: SocketAddr,
    /// `GATEWAY_SETUP_TOKEN_FILE`: where the one-time setup token is written instead of
    /// the log (ADR-0044). Without it the token goes to the log, as in development.
    pub setup_token_file: Option<std::path::PathBuf>,
}

impl ControlPlaneBootstrap {
    /// Reads the parameters from `env`.
    pub fn from_env(env: &dyn Env) -> Result<Self, BootstrapError> {
        Ok(Self {
            database_url: Secret::new(
                env.get("GATEWAY_DATABASE_URL")
                    .ok_or(BootstrapError::Missing("GATEWAY_DATABASE_URL"))?,
            ),
            master_key: Secret::new(
                env.get("GATEWAY_MASTER_KEY")
                    .ok_or(BootstrapError::Missing("GATEWAY_MASTER_KEY"))?,
            ),
            public_url: http_url(env, "GATEWAY_PUBLIC_URL")?,
            listen: listen_addr(env, "GATEWAY_ADMIN_LISTEN", "0.0.0.0:8081")?,
            setup_token_file: env.get("GATEWAY_SETUP_TOKEN_FILE").map(Into::into),
        })
    }
}

/// Bootstrap parameters of a `gateway` (data-plane) node. A node never reads the
/// database: it only needs to reach the control plane for snapshots.
#[derive(Debug, Clone)]
pub struct GatewayBootstrap {
    /// `GATEWAY_CONTROL_PLANE_URL`: where snapshots are pulled from. Without it the node
    /// serves the local snapshot file as it is (development).
    pub control_plane_url: Option<String>,
    /// `GATEWAY_NODE_TOKEN`: the node's credential towards the control plane (ADR-0020).
    pub node_token: Option<Secret>,
    /// `GATEWAY_SNAPSHOT_PUBLIC_KEY`: base64 Ed25519 key that verifies snapshots.
    pub snapshot_public_key: Option<String>,
    /// `GATEWAY_LISTEN` (default `0.0.0.0:8080`).
    pub listen: SocketAddr,
    /// `GATEWAY_SNAPSHOT_PATH`: the node's on-disk copy of the last snapshot (ADR-0014),
    /// with its signature next to it in `<path>.sig`.
    pub snapshot_path: Option<std::path::PathBuf>,
    /// `GATEWAY_SPOOL_DIR`: disk buffer of the usage events waiting for the control plane
    /// (ADR-0013). Default: `events/` next to the snapshot copy, else `./lgw-events`.
    pub spool_dir: std::path::PathBuf,
    /// `GATEWAY_COUNTER_STORE_URL`: shared counter store speaking the Redis protocol
    /// (Valkey, ADR-0011), as `redis://` or `rediss://`. Without it every node counts on
    /// its own, which is exact with one node.
    pub counter_store_url: Option<Secret>,
    /// `GATEWAY_SHUTDOWN_DELAY_SECONDS` (0-60, default 5): after the first SIGTERM or
    /// SIGINT the node reports not ready but keeps serving this long, so that the proxy in
    /// front moves new requests elsewhere before it stops accepting connections.
    pub shutdown_delay: std::time::Duration,
    /// `GATEWAY_BIFROST_URL`: this node's own Bifrost sidecar, in place of the address the
    /// snapshot gives every node. Two nodes on one host, as the two slots of an `lgw`
    /// installation (ADR-0043), each have their own.
    pub bifrost_url: Option<String>,
}

/// Default of `GATEWAY_SHUTDOWN_DELAY_SECONDS`: a proxy that checks readiness every
/// second, as the Caddy of `lgw` does, notices with margin.
pub const DEFAULT_SHUTDOWN_DELAY_SECONDS: u64 = 5;
/// Largest `GATEWAY_SHUTDOWN_DELAY_SECONDS`.
pub const MAX_SHUTDOWN_DELAY_SECONDS: u64 = 60;

impl GatewayBootstrap {
    /// Reads the parameters from `env`.
    pub fn from_env(env: &dyn Env) -> Result<Self, BootstrapError> {
        let control_plane_url = match env.get("GATEWAY_CONTROL_PLANE_URL") {
            Some(_) => Some(http_url(env, "GATEWAY_CONTROL_PLANE_URL")?),
            None => None,
        };
        let counter_store_url = match env.get("GATEWAY_COUNTER_STORE_URL") {
            Some(u) if u.starts_with("redis://") || u.starts_with("rediss://") => {
                Some(Secret::new(u))
            }
            Some(_) => {
                return Err(BootstrapError::Invalid {
                    name: "GATEWAY_COUNTER_STORE_URL",
                    reason: "must start with redis:// or rediss://".into(),
                });
            }
            None => None,
        };
        let shutdown_delay = match env.get("GATEWAY_SHUTDOWN_DELAY_SECONDS") {
            None => DEFAULT_SHUTDOWN_DELAY_SECONDS,
            Some(raw) => raw
                .parse::<u64>()
                .ok()
                .filter(|s| *s <= MAX_SHUTDOWN_DELAY_SECONDS)
                .ok_or_else(|| BootstrapError::Invalid {
                    name: "GATEWAY_SHUTDOWN_DELAY_SECONDS",
                    reason: format!(
                        "must be a whole number of seconds from 0 to {MAX_SHUTDOWN_DELAY_SECONDS}"
                    ),
                })?,
        };
        let bifrost_url = match env.get("GATEWAY_BIFROST_URL") {
            Some(_) => Some(http_url(env, "GATEWAY_BIFROST_URL")?),
            None => None,
        };
        Ok(Self {
            shutdown_delay: std::time::Duration::from_secs(shutdown_delay),
            bifrost_url,
            counter_store_url,
            control_plane_url,
            node_token: env.get("GATEWAY_NODE_TOKEN").map(Secret::new),
            snapshot_public_key: env.get("GATEWAY_SNAPSHOT_PUBLIC_KEY"),
            listen: listen_addr(env, "GATEWAY_LISTEN", "0.0.0.0:8080")?,
            snapshot_path: env.get("GATEWAY_SNAPSHOT_PATH").map(Into::into),
            spool_dir: match env.get("GATEWAY_SPOOL_DIR") {
                Some(d) => d.into(),
                None => env
                    .get("GATEWAY_SNAPSHOT_PATH")
                    .map(std::path::PathBuf::from)
                    .and_then(|p| p.parent().map(|d| d.join("events")))
                    .unwrap_or_else(|| "lgw-events".into()),
            },
        })
    }
}

/// Header of a configuration snapshot. The body (keys, routes, policies...) will be
/// specified with a JSON Schema before it is implemented.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotHeader {
    /// Monotonic version; nodes refuse a snapshot older than the one in use.
    pub version: u64,
    /// Hash of the body, also used as HTTP `ETag`.
    pub hash: String,
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    struct MapEnv(HashMap<&'static str, &'static str>);

    impl Env for MapEnv {
        fn get(&self, name: &str) -> Option<String> {
            self.0.get(name).map(|v| v.to_string())
        }
    }

    #[test]
    fn the_outbound_proxy_is_ours_and_not_the_one_of_the_environment() {
        let env = MapEnv(HashMap::from([("HTTPS_PROXY", "http://env:1")]));
        let none = OutboundParameters::from_env(&env);
        assert_eq!(none, OutboundParameters::default());
        assert_eq!(none.ignored(&env), Some("HTTPS_PROXY"));
        let env = MapEnv(HashMap::from([
            ("HTTPS_PROXY", "http://env:1"),
            ("GATEWAY_OUTBOUND_PROXY", "http://proxy.corp:3128"),
            ("GATEWAY_OUTBOUND_PROXY_AUTH", "user:hunter2"),
            ("GATEWAY_OUTBOUND_CA_FILE", "/run/ca.pem"),
        ]));
        let ours = OutboundParameters::from_env(&env);
        assert_eq!(ours.proxy.as_deref(), Some("http://proxy.corp:3128"));
        assert_eq!(ours.ignored(&env), None);
        assert!(!format!("{ours:?}").contains("hunter2"));
    }

    #[test]
    fn control_plane_requires_the_three_parameters() {
        let env = MapEnv(HashMap::from([("GATEWAY_DATABASE_URL", "postgres://x")]));
        assert_eq!(
            ControlPlaneBootstrap::from_env(&env).unwrap_err(),
            BootstrapError::Missing("GATEWAY_MASTER_KEY")
        );
    }

    #[test]
    fn control_plane_reads_values_and_hides_secrets() {
        let env = MapEnv(HashMap::from([
            ("GATEWAY_DATABASE_URL", "postgres://user:pw@db/gw"),
            ("GATEWAY_MASTER_KEY", "not-a-real-key"),
            ("GATEWAY_PUBLIC_URL", "https://gw.example.com/"),
        ]));
        let cfg = ControlPlaneBootstrap::from_env(&env).unwrap();
        assert_eq!(cfg.public_url, "https://gw.example.com");
        assert_eq!(cfg.listen.port(), 8081);
        assert!(cfg.setup_token_file.is_none());
        let printed = format!("{cfg:?}");
        assert!(!printed.contains("pw@db") && !printed.contains("not-a-real-key"));
    }

    #[test]
    fn public_url_must_be_http() {
        let env = MapEnv(HashMap::from([
            ("GATEWAY_DATABASE_URL", "postgres://x"),
            ("GATEWAY_MASTER_KEY", "k"),
            ("GATEWAY_PUBLIC_URL", "gw.example.com"),
        ]));
        assert!(matches!(
            ControlPlaneBootstrap::from_env(&env),
            Err(BootstrapError::Invalid {
                name: "GATEWAY_PUBLIC_URL",
                ..
            })
        ));
    }

    #[test]
    fn gateway_defaults() {
        let cfg = GatewayBootstrap::from_env(&MapEnv(HashMap::new())).unwrap();
        assert_eq!(cfg.listen.port(), 8080);
        assert!(cfg.control_plane_url.is_none());
        assert_eq!(cfg.spool_dir, std::path::PathBuf::from("lgw-events"));
        assert!(cfg.counter_store_url.is_none());
        assert_eq!(cfg.shutdown_delay, std::time::Duration::from_secs(5));
        assert!(cfg.bifrost_url.is_none());
        let own = GatewayBootstrap::from_env(&MapEnv(HashMap::from([(
            "GATEWAY_BIFROST_URL",
            "http://127.0.0.1:47191/",
        )])))
        .unwrap();
        assert_eq!(own.bifrost_url.as_deref(), Some("http://127.0.0.1:47191"));
        let wrong = GatewayBootstrap::from_env(&MapEnv(HashMap::from([(
            "GATEWAY_BIFROST_URL",
            "127.0.0.1:47191",
        )])));
        assert!(wrong.is_err());
        let bad = GatewayBootstrap::from_env(&MapEnv(HashMap::from([(
            "GATEWAY_COUNTER_STORE_URL",
            "valkey:6379",
        )])));
        assert!(bad.is_err());
        let near = GatewayBootstrap::from_env(&MapEnv(HashMap::from([(
            "GATEWAY_SNAPSHOT_PATH",
            "/var/lib/lgw/snapshot.json",
        )])))
        .unwrap();
        assert_eq!(
            near.spool_dir,
            std::path::PathBuf::from("/var/lib/lgw/events")
        );
    }

    #[test]
    fn the_shutdown_delay_is_whole_seconds_up_to_a_minute() {
        let delay = |v: &'static str| {
            GatewayBootstrap::from_env(&MapEnv(HashMap::from([(
                "GATEWAY_SHUTDOWN_DELAY_SECONDS",
                v,
            )])))
            .map(|c| c.shutdown_delay.as_secs())
        };
        assert_eq!(delay("0"), Ok(0));
        assert_eq!(delay("60"), Ok(60));
        for bad in ["61", "-1", "2.5", "5s"] {
            assert!(
                matches!(
                    delay(bad),
                    Err(BootstrapError::Invalid {
                        name: "GATEWAY_SHUTDOWN_DELAY_SECONDS",
                        ..
                    })
                ),
                "{bad}"
            );
        }
    }
}
