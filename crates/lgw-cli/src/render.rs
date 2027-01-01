//! The files of an installation (ADR-0043): `compose.yaml`, the Caddyfile and the
//! environment files of the services. Pure functions of the state, the images and the
//! secrets, so that the same installation always gives the same files.
//!
//! - Caddy, the control plane and the nodes use the host network and talk on 127.0.0.1.
//! - PostgreSQL, Bifrost and Valkey stay on the compose network, with their ports
//!   published on 127.0.0.1 only.
//! - Secrets reach the containers through environment files and mounted files, never
//!   through a command line.

use serde_json::{Map, Value, json};

use crate::cli::Tls;
use crate::dir::{Secret, Slot, State};
use crate::outbound;

/// Where the node of a slot keeps its snapshot copy and event buffer, in the container
/// (the `GATEWAY_SNAPSHOT_PATH` of the gateway image).
const NODE_DATA: &str = "/var/lib/lgw";
/// Where the control plane writes the setup token, in the container.
pub const SETUP_TOKEN: &str = "/run/lgw/setup-token";
/// How long a node may take to finish the requests in progress when it is stopped:
/// a stream of a coding agent can last minutes.
const NODE_STOP_GRACE: &str = "15m";
/// The admin API of Caddy: a socket in its container, reached only with `docker exec`.
/// `lgw reload` and `upgrade` use it to reload Caddy without a restart (ADR-0048).
pub const CADDY_ADMIN_SOCKET: &str = "/run/caddy-admin.sock";
/// The copies of certificate and key with `--tls files`, in the installation directory,
/// and where Caddy sees them. A directory, not two files: a bind-mounted file stays the
/// inode it was, and a renewal by rename would never reach Caddy (ADR-0048).
pub const TLS_COPIES: &str = "tls";
const CADDY_TLS: &str = "/etc/caddy-tls";
/// Where the containers find the authority of `--outbound-ca`.
const OUTBOUND_CA: &str = "/etc/lgw/outbound-ca.pem";
/// An address nobody has (RFC 5737). Before its first download Bifrost looks up the name in
/// the local DNS, even with a proxy; the connection is made by the proxy, with the name.
const NO_ADDRESS: &str = "192.0.2.1";
/// The Bifrost configuration: direct keys only, nothing stored, no request log.
const BIFROST_CONFIG: &str = include_str!("../../../deploy/local/bifrost-config.json");

/// ADR-0059. Keep the unmodified file byte-for-byte without explicit opt-in.
/// Bifrost v2.9.1 has a separate content switch on the OTEL profile.
pub fn bifrost_config(state: &State) -> String {
    let Some(endpoint) = &state.options.otel_traces_endpoint else {
        return BIFROST_CONFIG.to_owned();
    };
    let mut config: Value = serde_json::from_str(BIFROST_CONFIG).expect("embedded Bifrost JSON");
    // The local stack uses the same content exclusions, with a different transport.
    let mut plugin: Value = serde_json::from_str(include_str!("bifrost-otel-plugin.json"))
        .expect("embedded Bifrost plugin");
    plugin["config"]["collector_url"] = json!(endpoint.as_str());
    config["plugins"] = json!([plugin]);
    format!(
        "{}\n",
        serde_json::to_string_pretty(&config).expect("JSON value")
    )
}

/// The secrets the files carry.
pub struct Secrets<'a> {
    pub master_key: &'a Secret,
    pub database_url: &'a Secret,
    pub bifrost_admin_password: &'a Secret,
    pub bifrost_setup_token: &'a Secret,
    pub valkey_password: Option<&'a Secret>,
    pub outbound_auth: Option<&'a Secret>,
}

/// The services of the installation, in the order `status` shows them.
pub fn services(state: &State) -> Vec<&'static str> {
    let mut names = vec![
        "caddy",
        "control-plane",
        "gateway-a",
        "bifrost-a",
        "gateway-b",
        "bifrost-b",
    ];
    if !state.options.external_database {
        names.push("postgres");
    }
    if state.options.valkey {
        names.push("valkey");
    }
    names
}

/// The internal port of a service on 127.0.0.1, when it has one.
pub fn port(state: &State, service: &str) -> Option<u16> {
    let p = &state.ports;
    match service {
        "control-plane" => Some(p.control_plane),
        "gateway-a" => Some(p.gateway_a),
        "gateway-b" => Some(p.gateway_b),
        "bifrost-a" => Some(p.bifrost_a),
        "bifrost-b" => Some(p.bifrost_b),
        "postgres" => p.postgres,
        "valkey" => p.valkey,
        _ => None,
    }
}

pub fn gateway_service(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "gateway-a",
        Slot::B => "gateway-b",
    }
}

pub fn bifrost_service(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "bifrost-a",
        Slot::B => "bifrost-b",
    }
}

fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// Gives `service` the authority of the network, if there is one. The label makes compose
/// recreate the container when the content changes: a mounted file stays the one it was.
fn with_authority(state: &State, mut service: Value) -> Value {
    let Some(sha256) = &state.options.outbound.ca_sha256 else {
        return service;
    };
    let volumes = service["volumes"].as_array_mut();
    volumes
        .expect("every service here has volumes")
        .push(json!({
            "type": "bind",
            "source": "./secrets/outbound-ca.pem",
            "target": OUTBOUND_CA,
            "read_only": true,
            "bind": {"create_host_path": false},
        }));
    service["labels"] = json!({ "lgw.outbound-ca": sha256 });
    service
}

pub fn compose(state: &State) -> String {
    let images = &state.images;
    let mut services = Map::new();
    if !state.options.external_database {
        let port = state.ports.postgres.unwrap_or_default();
        services.insert(
            "postgres".into(),
            json!({
                "image": images.postgres,
                "restart": "unless-stopped",
                "env_file": ["secrets/postgres.env"],
                "ports": [format!("{}:5432", local(port))],
                "volumes": ["postgres-data:/var/lib/postgresql/data"],
                "healthcheck": {
                    "test": ["CMD-SHELL", "pg_isready -U gateway -d gateway"],
                    "interval": "5s",
                    "retries": 12,
                },
            }),
        );
    }
    services.insert(
        "control-plane".into(),
        with_authority(
            state,
            json!({
                "image": images.control_plane,
                "restart": "unless-stopped",
                "network_mode": "host",
                "user": state.container_user,
                "env_file": ["secrets/control-plane.env"],
                "volumes": ["./run:/run/lgw"],
            }),
        ),
    );
    for slot in [Slot::A, Slot::B] {
        // Each slot with the images of its own node: during an upgrade they differ.
        let node = state.slots.get(slot);
        let profile = format!("slot-{}", slot.as_str());
        // Stateless, configured only by bifrost-config.json (ADR-0034). Its data
        // directory is a tmpfs, so every start begins from the file again: without it the
        // image's VOLUME would keep a config store across recreations.
        let mut bifrost = json!({
            "image": node.bifrost,
            "restart": "unless-stopped",
            "profiles": [profile],
            "env_file": ["secrets/bifrost.env"],
            "ports": [format!("{}:8080", local(state.ports.bifrost(slot)))],
            "volumes": ["./bifrost-config.json:/app/data/config.json:ro"],
            "tmpfs": ["/app/data:mode=1777,size=256m"],
        });
        if state.options.outbound.proxy.is_some() {
            bifrost["extra_hosts"] = json!([format!("{}:{NO_ADDRESS}", outbound::BIFROST_CATALOG)]);
        }
        services.insert(bifrost_service(slot).into(), with_authority(state, bifrost));
        services.insert(
            gateway_service(slot).into(),
            with_authority(
                state,
                json!({
                    "image": node.gateway,
                    "restart": "unless-stopped",
                    "profiles": [profile],
                    "network_mode": "host",
                    "user": state.container_user,
                    "env_file": [format!("secrets/gateway-{}.env", slot.as_str())],
                    "volumes": [format!("./data/gateway-{}:{NODE_DATA}", slot.as_str())],
                    "stop_grace_period": NODE_STOP_GRACE,
                }),
            ),
        );
    }
    // The directory of the certificates is there in every TLS mode, empty but with
    // `files`: a change of mode does not change the compose, and Caddy is reloaded, not
    // recreated (ADR-0048). lgw creates the directory: compose would create it as root.
    let caddy_volumes = vec![
        json!("./caddy:/etc/caddy:ro"),
        json!({
            "type": "bind",
            "source": format!("./secrets/{TLS_COPIES}"),
            "target": CADDY_TLS,
            "read_only": true,
            "bind": {"create_host_path": false},
        }),
        json!("caddy-data:/data"),
        json!("caddy-config:/config"),
    ];
    let mut caddy = json!({
        "image": images.caddy,
        "restart": "unless-stopped",
        "network_mode": "host",
        "volumes": caddy_volumes,
    });
    // For ACME, which the Caddyfile has no proxy for. In every TLS mode: a change of mode
    // only reloads Caddy.
    if !state.options.outbound.is_default() {
        caddy["env_file"] = json!(["secrets/caddy.env"]);
    }
    services.insert("caddy".into(), with_authority(state, caddy));
    let mut volumes = Map::new();
    if !state.options.external_database {
        volumes.insert("postgres-data".into(), json!({}));
    }
    volumes.insert("caddy-data".into(), json!({}));
    volumes.insert("caddy-config".into(), json!({}));
    if state.options.valkey {
        let port = state.ports.valkey.unwrap_or_default();
        services.insert(
            "valkey".into(),
            json!({
                "image": images.valkey,
                "restart": "unless-stopped",
                "command": ["valkey-server", "/usr/local/etc/valkey/valkey.conf"],
                "ports": [format!("{}:6379", local(port))],
                "volumes": [
                    "./secrets/valkey.conf:/usr/local/etc/valkey/valkey.conf:ro",
                    "valkey-data:/data",
                ],
            }),
        );
        volumes.insert("valkey-data".into(), json!({}));
    }
    let document = json!({
        "name": state.project,
        "services": services,
        "volumes": volumes,
    });
    let mut out = String::from(
        "# Written by lgw (docs/spec/lgw.md): every change here is lost at the next\n\
         # install or upgrade. Secrets are in secrets/, never in this file.\n",
    );
    yaml(&document, 0, &mut out);
    out
}

/// Block-style YAML of a JSON value, keys in order. Strings are always quoted the JSON
/// way, which YAML reads the same, so no value can change meaning (`no`, `0123`, `:`).
fn yaml(value: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match value {
        Value::Object(map) => {
            // Sorted, whatever the order of the map: the same state always gives the same
            // bytes, which is how `install` sees that nothing changed.
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by_key(|(key, _)| *key);
            for (key, v) in entries {
                match v {
                    Value::Object(m) if m.is_empty() => {
                        out.push_str(&format!("{pad}{key}: {{}}\n"))
                    }
                    Value::Array(a) if a.is_empty() => out.push_str(&format!("{pad}{key}: []\n")),
                    Value::Object(_) | Value::Array(_) => {
                        out.push_str(&format!("{pad}{key}:\n"));
                        yaml(v, indent + 2, out);
                    }
                    _ => out.push_str(&format!("{pad}{key}: {}\n", scalar(v))),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(_) => {
                        let mut inner = String::new();
                        yaml(item, indent + 2, &mut inner);
                        out.push_str(&format!("{pad}- {}", &inner[indent + 2..]));
                    }
                    _ => out.push_str(&format!("{pad}- {}\n", scalar(item))),
                }
            }
        }
        _ => out.push_str(&format!("{pad}{}\n", scalar(value))),
    }
}

fn scalar(value: &Value) -> String {
    value.to_string()
}

/// The Caddyfile. `/v1/*`, the inference API, and `/mcp/*`, the MCP servers (ADR-0064), go
/// to the node of a ready slot; the rest (console, Admin API, distribution) to the control
/// plane.
///
/// Caddy does not decide whom to trust (ADR-0047): it puts the address that connects to
/// it at the end of `X-Forwarded-For` and of `Forwarded`, and the control plane reads the
/// chain with the trusted proxies of the installation settings. "Trusting" every address
/// makes Caddy append to `X-Forwarded-For` instead of replacing it; Caddy's own idea of
/// the client (`{client_ip}`) is used nowhere. `X-Forwarded-Host` and `-Proto` written by
/// a client are dropped, and Caddy sets its own, as it does for an untrusted caller.
pub fn caddyfile(state: &State) -> String {
    let o = &state.options;
    // The active health checks log every failure: with one slot stopped, a line a
    // second. `lgw status` shows the readiness of the slots instead.
    let mut global = vec![
        format!("\tadmin unix/{CADDY_ADMIN_SOCKET}"),
        "\tservers {\n\t\ttrusted_proxies static 0.0.0.0/0 ::/0\n\t}".to_string(),
        "\tlog {\n\t\texclude http.handlers.reverse_proxy.health_checker.active\n\t}".to_string(),
    ];
    if let Some(email) = &o.acme_email {
        global.push(format!("\temail {email}"));
    }
    let url = url::Url::parse(&o.public_url).expect("the public URL was validated");
    let host = url.host_str().unwrap_or("localhost");
    let site = match o.tls {
        Tls::Off => format!("http://:{}", url.port().unwrap_or(80)),
        Tls::Acme | Tls::Files => match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        },
    };
    let tls = match o.tls {
        Tls::Files => format!("\ttls {CADDY_TLS}/cert.pem {CADDY_TLS}/key.pem\n"),
        _ => String::new(),
    };
    let p = &state.ports;
    format!(
        "# Written by lgw (docs/spec/lgw.md): every change here is lost at the next\n\
         # install or upgrade.\n\
         {{\n{global}\n}}\n\
         \n\
         {site} {{\n\
         {tls}\
         \t# The caller goes at the end of the chains; the control plane decides (ADR-0047).\n\
         \trequest_header -X-Forwarded-Host\n\
         \trequest_header -X-Forwarded-Proto\n\
         \t@caller_v4 remote_ip 0.0.0.0/0\n\
         \trequest_header @caller_v4 +Forwarded \"for={{remote_host}}\"\n\
         \t@caller_v6 remote_ip ::/0\n\
         \trequest_header @caller_v6 +Forwarded `for=\"[{{remote_host}}]\"`\n\
         \t@node path /v1/* /mcp/*\n\
         \thandle @node {{\n\
         \t\t# Both slots: only the ready one gets requests (ADR-0043).\n\
         \t\treverse_proxy {gw_a} {gw_b} {{\n\
         \t\t\tlb_policy first\n\
         \t\t\tlb_try_duration 5s\n\
         \t\t\thealth_uri /readyz\n\
         \t\t\thealth_interval 1s\n\
         \t\t\tflush_interval -1\n\
         \t\t}}\n\
         \t}}\n\
         \thandle {{\n\
         \t\treverse_proxy {cp}\n\
         \t}}\n\
         }}\n",
        global = global.join("\n"),
        gw_a = local(p.gateway_a),
        gw_b = local(p.gateway_b),
        cp = local(p.control_plane),
    )
}

/// An environment file for compose. Values go in single quotes, which compose reads
/// literally: a `$` in a password is not expanded.
fn env_file(pairs: &[(&str, &str)]) -> String {
    let mut out = String::from("# Written by lgw. Secrets: mode 600, never shown.\n");
    for (key, value) in pairs {
        debug_assert!(!value.contains('\'') && !value.contains('\n'));
        out.push_str(&format!("{key}='{value}'\n"));
    }
    out
}

/// Whether compose can carry `value` in an environment file unchanged.
pub fn fits_env_file(value: &str) -> bool {
    !value.contains('\'') && !value.contains('\n') && !value.contains('\r')
}

pub fn postgres_env(password: &Secret) -> String {
    env_file(&[
        ("POSTGRES_USER", "gateway"),
        ("POSTGRES_PASSWORD", password.expose()),
        ("POSTGRES_DB", "gateway"),
    ])
}

/// The URL of the PostgreSQL of the compose, for the control plane on the host network.
pub fn internal_database_url(state: &State, password: &Secret) -> Secret {
    Secret::new(format!(
        "postgres://gateway:{}@127.0.0.1:{}/gateway",
        password.expose(),
        state.ports.postgres.unwrap_or_default()
    ))
}

pub fn control_plane_env(state: &State, secrets: &Secrets) -> String {
    let listen = local(state.ports.control_plane);
    // The snapshot names one Bifrost for every node; each node then uses its own
    // (GATEWAY_BIFROST_URL of the node, docs/spec/configuration.md).
    let bifrost = format!("http://{}", local(state.ports.bifrost_a));
    let mut pairs = vec![
        ("GATEWAY_DATABASE_URL", secrets.database_url.expose()),
        ("GATEWAY_MASTER_KEY", secrets.master_key.expose()),
        ("GATEWAY_PUBLIC_URL", &state.options.public_url),
        ("GATEWAY_ADMIN_LISTEN", &listen),
        ("GATEWAY_SETUP_TOKEN_FILE", SETUP_TOKEN),
        ("GATEWAY_BIFROST_URL", &bifrost),
    ];
    pairs.extend(own_outbound(state, secrets));
    env_file(&pairs)
}

/// The way out of the control plane and of the nodes: parameters of their own, so that a
/// variable left in an environment never moves their traffic (ADR-0067).
fn own_outbound<'a>(state: &'a State, secrets: &Secrets<'a>) -> Vec<(&'static str, &'a str)> {
    let outbound = &state.options.outbound;
    let mut pairs = Vec::new();
    if let Some(proxy) = &outbound.proxy {
        pairs.push(("GATEWAY_OUTBOUND_PROXY", proxy.as_str()));
        if let Some(auth) = secrets.outbound_auth {
            pairs.push(("GATEWAY_OUTBOUND_PROXY_AUTH", auth.expose()));
        }
    }
    if outbound.ca_sha256.is_some() {
        pairs.push(("GATEWAY_OUTBOUND_CA_FILE", OUTBOUND_CA));
    }
    pairs
}

/// The way out of Bifrost and Caddy, which take it from the usual variables. Both are
/// written in Go: the file adds to the authorities of the system, and loopback addresses
/// never go through the proxy.
fn usual_outbound(state: &State, secrets: &Secrets) -> Vec<(&'static str, Secret)> {
    let outbound = &state.options.outbound;
    let mut pairs = Vec::new();
    if let Some(proxy) = &outbound.proxy {
        let proxy = outbound::with_credentials(proxy, secrets.outbound_auth);
        pairs.push(("HTTPS_PROXY", proxy));
    }
    if let Some(host) = &outbound.direct_collector {
        pairs.push(("NO_PROXY", Secret::new(host.clone())));
    }
    if outbound.ca_sha256.is_some() {
        pairs.push(("SSL_CERT_FILE", Secret::new(OUTBOUND_CA.to_string())));
    }
    pairs
}

pub fn caddy_env(state: &State, secrets: &Secrets) -> String {
    let outbound = usual_outbound(state, secrets);
    let pairs: Vec<_> = outbound.iter().map(|(k, v)| (*k, v.expose())).collect();
    env_file(&pairs)
}

pub fn bifrost_env(state: &State, secrets: &Secrets) -> String {
    let outbound = usual_outbound(state, secrets);
    let mut pairs = vec![
        ("APP_PORT", "8080"),
        ("BIFROST_SETUP_TOKEN", secrets.bifrost_setup_token.expose()),
        ("LGW_BIFROST_ADMIN_USER", "admin"),
        (
            "LGW_BIFROST_ADMIN_PASSWORD",
            secrets.bifrost_admin_password.expose(),
        ),
    ];
    pairs.extend(outbound.iter().map(|(k, v)| (*k, v.expose())));
    env_file(&pairs)
}

pub fn valkey_conf(password: &Secret) -> String {
    format!(
        "# Written by lgw. Only the nodes of this installation use it.\nrequirepass {}\n",
        password.expose()
    )
}

pub fn gateway_env(
    state: &State,
    slot: Slot,
    node_token: &Secret,
    signing_key: &str,
    secrets: &Secrets,
) -> String {
    let listen = local(state.ports.gateway(slot));
    let control_plane = format!("http://{}", local(state.ports.control_plane));
    let bifrost = format!("http://{}", local(state.ports.bifrost(slot)));
    let counters = secrets.valkey_password.map(|pw| {
        format!(
            "redis://:{}@{}",
            pw.expose(),
            local(state.ports.valkey.unwrap_or_default())
        )
    });
    let mut pairs = vec![
        ("GATEWAY_LISTEN", listen.as_str()),
        ("GATEWAY_CONTROL_PLANE_URL", control_plane.as_str()),
        ("GATEWAY_NODE_TOKEN", node_token.expose()),
        ("GATEWAY_SNAPSHOT_PUBLIC_KEY", signing_key),
        ("GATEWAY_BIFROST_URL", bifrost.as_str()),
    ];
    if let Some(endpoint) = &state.options.otel_traces_endpoint {
        pairs.push(("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", endpoint.as_str()));
    }
    if let Some(url) = &counters {
        pairs.push(("GATEWAY_COUNTER_STORE_URL", url));
    }
    pairs.extend(own_outbound(state, secrets));
    env_file(&pairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dir::sample_state;

    #[test]
    fn yaml_quotes_every_string_and_nests_lists_of_objects() {
        let mut out = String::new();
        yaml(
            &json!({"a": {"b": ["no", 1, true]}, "c": [{"d": "x:y", "e": false}], "f": {}}),
            0,
            &mut out,
        );
        assert_eq!(
            out,
            "a:\n  b:\n    - \"no\"\n    - 1\n    - true\nc:\n  - d: \"x:y\"\n    e: false\nf: {}\n"
        );
    }

    #[test]
    fn the_compose_puts_the_slots_in_profiles_and_secrets_in_files() {
        let state = sample_state(47081);
        let text = compose(&state);
        for needle in [
            "name: \"lgw\"",
            "  gateway-a:\n",
            "      - \"slot-a\"",
            "      - \"127.0.0.1:47084:8080\"",
            "      - \"./data/gateway-b:/var/lib/lgw\"",
            "    stop_grace_period: \"15m\"",
            "    user: \"65532:65532\"",
            "      - \"secrets/control-plane.env\"",
            "      - \"127.0.0.1:47086:5432\"",
            "  postgres-data: {}",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in\n{text}");
        }
        assert!(!text.contains("valkey"), "no Valkey without --valkey");
        assert!(
            !text.contains("POSTGRES_PASSWORD"),
            "secrets stay in the env files"
        );
    }

    #[test]
    fn options_add_valkey_tls_files_or_drop_postgres() {
        let mut state = sample_state(47081);
        state.options.valkey = true;
        state.ports.valkey = Some(47087);
        state.options.external_database = true;
        state.ports.postgres = None;
        state.options.tls = Tls::Files;
        state.options.tls_cert = Some("/etc/ssl/gw cert.pem".into());
        state.options.tls_key = Some("/etc/ssl/gw.key".into());
        let text = compose(&state);
        assert!(text.contains("  valkey:\n"));
        assert!(text.contains("\"127.0.0.1:47087:6379\""));
        // The copies, never the files of the person: their path is only in state.json.
        assert!(
            text.contains(
                "        source: \"./secrets/tls\"\n        target: \"/etc/caddy-tls\"\n"
            ),
            "{text}"
        );
        assert!(!text.contains("/etc/ssl/gw"), "{text}");
        assert!(!text.contains("postgres"));
        assert_eq!(
            services(&state),
            [
                "caddy",
                "control-plane",
                "gateway-a",
                "bifrost-a",
                "gateway-b",
                "bifrost-b",
                "valkey"
            ]
        );
    }

    #[test]
    fn caddy_serves_the_public_url_in_each_tls_mode() {
        let mut state = sample_state(47081);
        let off = caddyfile(&state);
        assert!(off.contains("\nhttp://:47080 {\n"), "{off}");
        assert!(off.contains("reverse_proxy 127.0.0.1:47082 127.0.0.1:47083 {"));
        assert!(off.contains("\t\treverse_proxy 127.0.0.1:47081\n"));
        // Both APIs of the clients go to the node: without its line, `/mcp/{name}` would
        // answer from the control plane.
        assert!(off.contains("\t@node path /v1/* /mcp/*\n\thandle @node {\n"));
        assert!(
            off.contains("\tadmin unix//run/caddy-admin.sock\n"),
            "{off}"
        );
        assert!(off.contains("\t\texclude http.handlers.reverse_proxy.health_checker.active\n"));

        state.options.tls = Tls::Acme;
        state.options.public_url = "https://gw.example.com".into();
        state.options.acme_email = Some("ops@example.com".into());
        let acme = caddyfile(&state);
        assert!(acme.contains("\ngw.example.com {\n"), "{acme}");
        assert!(acme.contains("\temail ops@example.com\n"));
        assert!(!acme.contains("\ttls "));

        state.options.tls = Tls::Files;
        state.options.public_url = "https://192.0.2.10:8443".into();
        state.options.acme_email = None;
        let files = caddyfile(&state);
        assert!(
            files.contains(
                "\n192.0.2.10:8443 {\n\ttls /etc/caddy-tls/cert.pem /etc/caddy-tls/key.pem\n"
            ),
            "{files}"
        );
    }

    #[test]
    fn caddy_passes_the_caller_at_the_end_of_both_chains() {
        // ADR-0047: Caddy appends to X-Forwarded-For (it "trusts" everyone) and adds a
        // Forwarded line with the caller, IPv6 in quotes and brackets as RFC 7239 wants;
        // the forwarded host and scheme are Caddy's own.
        let caddy = caddyfile(&sample_state(47081));
        for line in [
            "\tservers {\n\t\ttrusted_proxies static 0.0.0.0/0 ::/0\n\t}\n",
            "\trequest_header -X-Forwarded-Host\n",
            "\trequest_header -X-Forwarded-Proto\n",
            "\t@caller_v4 remote_ip 0.0.0.0/0\n\trequest_header @caller_v4 +Forwarded \"for={remote_host}\"\n",
            "\t@caller_v6 remote_ip ::/0\n\trequest_header @caller_v6 +Forwarded `for=\"[{remote_host}]\"`\n",
        ] {
            assert!(caddy.contains(line), "{line:?} in\n{caddy}");
        }
        let site = caddy.find("\nhttp://:47080 {").unwrap();
        let header = caddy.find("\trequest_header -X-Forwarded-Host").unwrap();
        assert!(site < header && header < caddy.find("\thandle @node").unwrap());
    }

    #[test]
    fn environment_files_quote_values_and_name_each_slot() {
        let state = sample_state(47081);
        let (mk, db, bp, bt, vk) = (
            Secret::new("m".repeat(64)),
            Secret::new("postgres://gateway:p$w@127.0.0.1:47086/gateway".into()),
            Secret::new("b".into()),
            Secret::new("t".into()),
            Secret::new("v".into()),
        );
        let secrets = Secrets {
            master_key: &mk,
            database_url: &db,
            bifrost_admin_password: &bp,
            bifrost_setup_token: &bt,
            valkey_password: None,
            outbound_auth: None,
        };
        let cp = control_plane_env(&state, &secrets);
        assert!(
            cp.contains("GATEWAY_DATABASE_URL='postgres://gateway:p$w@127.0.0.1:47086/gateway'\n")
        );
        assert!(cp.contains("GATEWAY_ADMIN_LISTEN='127.0.0.1:47081'\n"));
        assert!(cp.contains("GATEWAY_SETUP_TOKEN_FILE='/run/lgw/setup-token'\n"));
        let node = Secret::new("lgw_node_x".into());
        let b = gateway_env(&state, Slot::B, &node, "PUBKEY", &secrets);
        assert!(b.contains("GATEWAY_LISTEN='127.0.0.1:47083'\n"));
        assert!(b.contains("GATEWAY_BIFROST_URL='http://127.0.0.1:47085'\n"));
        assert!(!b.contains("COUNTER_STORE"));
        let with_valkey = Secrets {
            valkey_password: Some(&vk),
            ..secrets
        };
        let mut state = state;
        state.ports.valkey = Some(47087);
        let a = gateway_env(&state, Slot::A, &node, "PUBKEY", &with_valkey);
        assert!(a.contains("GATEWAY_COUNTER_STORE_URL='redis://:v@127.0.0.1:47087'\n"));
        assert!(fits_env_file("postgres://u:p$x@h/d") && !fits_env_file("a'b"));
    }

    #[test]
    fn every_provider_of_bifrost_can_go_through_a_proxy() {
        // Without the line Bifrost ignores HTTPS_PROXY and connects directly.
        let config: Value = serde_json::from_str(BIFROST_CONFIG).unwrap();
        let providers = config["providers"].as_object().unwrap();
        assert!(!providers.is_empty());
        for (name, provider) in providers {
            assert_eq!(
                provider["proxy_config"],
                json!({"type": "environment"}),
                "{name}"
            );
        }
    }

    #[test]
    fn the_proxy_reaches_every_service_that_leaves_the_network() {
        let keys: Vec<Secret> = ["m", "postgres://db", "b", "t", "us@er:p$w"]
            .map(|s| Secret::new(s.into()))
            .into();
        let secrets = Secrets {
            master_key: &keys[0],
            database_url: &keys[1],
            bifrost_admin_password: &keys[2],
            bifrost_setup_token: &keys[3],
            valkey_password: None,
            outbound_auth: Some(&keys[4]),
        };
        let mut state = sample_state(47081);
        let before = compose(&state);
        for absent in ["outbound", "extra_hosts", "caddy.env"] {
            assert!(!before.contains(absent), "{absent}");
        }
        state.options.outbound = outbound::Outbound {
            proxy: Some("http://proxy.corp:3128".into()),
            auth: true,
            ca_sha256: Some("abc".into()),
            direct_collector: Some("otel.corp".into()),
        };
        let text = compose(&state);
        assert_eq!(
            text.matches("lgw.outbound-ca: \"abc\"").count(),
            6,
            "{text}"
        );
        assert_eq!(text.matches("\"/etc/lgw/outbound-ca.pem\"").count(), 6);
        assert_eq!(text.matches("\"getbifrost.ai:192.0.2.1\"").count(), 2);
        assert!(text.contains("\"secrets/caddy.env\""));
        assert!(!text.contains("p$w") && !text.contains("proxy.corp"));

        let node = gateway_env(&state, Slot::A, &keys[3], "KEY", &secrets);
        for ours in [control_plane_env(&state, &secrets), node] {
            for line in [
                "GATEWAY_OUTBOUND_PROXY='http://proxy.corp:3128'\n",
                "GATEWAY_OUTBOUND_PROXY_AUTH='us@er:p$w'\n",
                "GATEWAY_OUTBOUND_CA_FILE='/etc/lgw/outbound-ca.pem'\n",
            ] {
                assert!(ours.contains(line), "{line} in {ours}");
            }
            assert!(!ours.contains("HTTPS_PROXY"));
        }
        for usual in [bifrost_env(&state, &secrets), caddy_env(&state, &secrets)] {
            for line in [
                "HTTPS_PROXY='http://us%40er:p%24w@proxy.corp:3128'\n",
                "NO_PROXY='otel.corp'\n",
                "SSL_CERT_FILE='/etc/lgw/outbound-ca.pem'\n",
            ] {
                assert!(usual.contains(line), "{line} in {usual}");
            }
        }
    }
}
