//! Egress rules for provider destinations (docs/security.md, SSRF): the installation
//! settings that hold them, and the check when a provider is saved. The rules themselves
//! live in `lgw-provider-probe`, shared with the nodes (ADR-0035).

use serde::{Deserialize, Serialize};

pub use lgw_provider_probe::egress::AllowEntry;
use lgw_provider_probe::egress::{Net, Refusal, is_valid_target, resolve};
use lgw_provider_probe::request::AllowRule;

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InstallationSettings {
    #[serde(default)]
    pub egress_allowlist: Vec<AllowEntry>,
    /// Seconds a node may go without contact with the control plane before it stops
    /// serving (ADR-0031); `None` means no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_max_disconnected_seconds: Option<u64>,
    /// The address clients call for inference (ADR-0033). It does not reach the nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_url: Option<String>,
    /// Reverse proxies in front of the control plane, as CIDR networks (ADR-0040): only
    /// from them the client address is read from `client_address_header`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_proxies: Vec<String>,
    /// The header the trusted proxies write the client address in (ADR-0041).
    #[serde(default, skip_serializing_if = "ClientAddressHeader::is_default")]
    pub client_address_header: ClientAddressHeader,
    /// Whole months of usage events and hourly aggregates kept in the ledger; absent means
    /// [`DEFAULT_RETENTION_MONTHS`]. It does not reach the nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger_retention_months: Option<u16>,
}

/// Months of ledger kept when the installation does not choose.
pub const DEFAULT_RETENTION_MONTHS: u16 = 13;
/// Shortest retention: the spend of a weekly budget can start in the previous month.
pub const MIN_RETENTION_MONTHS: u16 = 2;
/// Longest retention: ten years.
pub const MAX_RETENTION_MONTHS: u16 = 120;

/// Where the trusted proxies write the client address (ADR-0041). Only this header is
/// read; the other is ignored even when present.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ClientAddressHeader {
    #[default]
    #[serde(rename = "x-forwarded-for")]
    XForwardedFor,
    #[serde(rename = "forwarded")]
    Forwarded,
}

impl ClientAddressHeader {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Shortest limit without contact: a few long polls of 30 seconds, with room for a
/// restart of the control plane.
pub const MIN_MAX_DISCONNECTED_SECONDS: u64 = 300;

impl InstallationSettings {
    /// Months of ledger the installation keeps.
    pub fn retention_months(&self) -> u16 {
        self.ledger_retention_months
            .unwrap_or(DEFAULT_RETENTION_MONTHS)
    }

    /// Checks the settings, and saves `gateway_url` in its normal form.
    pub fn validate_and_normalize(&mut self) -> ApiResult<()> {
        if self
            .ledger_retention_months
            .is_some_and(|m| !(MIN_RETENTION_MONTHS..=MAX_RETENTION_MONTHS).contains(&m))
        {
            return Err(ApiError::validation(
                "/ledger_retention_months",
                format!("from {MIN_RETENTION_MONTHS} to {MAX_RETENTION_MONTHS} whole months"),
            ));
        }
        if let Some(raw) = self.gateway_url.take() {
            self.gateway_url = Some(gateway_url(&raw)?);
        }
        if self
            .node_max_disconnected_seconds
            .is_some_and(|s| s < MIN_MAX_DISCONNECTED_SECONDS)
        {
            return Err(ApiError::validation(
                "/node_max_disconnected_seconds",
                "at least 300 seconds",
            ));
        }
        for (i, e) in self.egress_allowlist.iter().enumerate() {
            let pointer = format!("/egress_allowlist/{i}/cidr_or_host");
            if !is_valid_target(&e.cidr_or_host) {
                return Err(ApiError::validation(
                    &pointer,
                    "not an IP, a CIDR or a host name",
                ));
            }
            if e.ports.contains(&0) {
                return Err(ApiError::validation(
                    &format!("/egress_allowlist/{i}/ports"),
                    "ports start at 1",
                ));
            }
        }
        for (i, p) in self.trusted_proxies.iter().enumerate() {
            let net = Net::parse(p).ok_or_else(|| {
                ApiError::validation(
                    &format!("/trusted_proxies/{i}"),
                    "an IP address or a CIDR network",
                )
            })?;
            // 0.0.0.0/0 or ::/0 would make the control plane believe any client.
            if net.prefix_len() == 0 {
                return Err(ApiError::unprocessable(
                    "trusted_proxy_too_wide",
                    "A trusted proxy network cannot cover every address.",
                )
                .field(format!("/trusted_proxies/{i}"), "prefix length 0"));
            }
        }
        Ok(())
    }
}

/// `gateway_url` as saved: absolute `http` or `https` with a host, without credentials,
/// query or fragment, and without the trailing slash (paths are joined to it).
fn gateway_url(raw: &str) -> ApiResult<String> {
    let bad = |why: &str| ApiError::validation("/gateway_url", why);
    if raw.len() > 2048 {
        return Err(bad("at most 2048 characters"));
    }
    let url = url::Url::parse(raw).map_err(|_| bad("not a valid URL"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(bad("an http or https URL with a host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("no user name or password in the URL"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(bad("no query or fragment"));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

impl InstallationSettings {
    /// The entries that apply to `org_id`, as a node receives them with a test (ADR-0035).
    pub fn rules_for(&self, org_id: &str) -> Vec<AllowRule> {
        self.egress_allowlist
            .iter()
            .filter(|e| {
                e.organization_ids.is_empty() || e.organization_ids.iter().any(|o| o == org_id)
            })
            .map(|e| AllowRule {
                cidr_or_host: e.cidr_or_host.clone(),
                ports: e.ports.clone(),
            })
            .collect()
    }
}

/// Resolves `base_url` and checks every address. Errors are `422 egress_denied` with a
/// fixed message: never the remote content.
pub async fn check(settings: &InstallationSettings, org_id: &str, base_url: &str) -> ApiResult<()> {
    check_field(settings, org_id, base_url, "/base_url").await
}

/// [`check`] for an address that the request body has at `pointer`.
pub async fn check_field(
    settings: &InstallationSettings,
    org_id: &str,
    url: &str,
    pointer: &str,
) -> ApiResult<()> {
    match resolve(&settings.egress_allowlist, org_id, url).await {
        Ok(_) => Ok(()),
        Err(Refusal::Invalid(why)) => Err(ApiError::validation(pointer, why)),
        Err(Refusal::Unresolved(why) | Refusal::Denied(why)) => {
            Err(ApiError::unprocessable("egress_denied", why))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ledger_retention_is_two_to_a_hundred_and_twenty_months() {
        let check = |months: u16| {
            let mut s = InstallationSettings {
                ledger_retention_months: Some(months),
                ..Default::default()
            };
            s.validate_and_normalize().is_ok()
        };
        assert!(!check(1) && check(2) && check(120) && !check(121));
        assert_eq!(InstallationSettings::default().retention_months(), 13);
    }

    #[test]
    fn the_gateway_url_is_saved_in_its_normal_form() {
        let check = |raw: &str| {
            let mut s = InstallationSettings {
                gateway_url: Some(raw.into()),
                ..Default::default()
            };
            s.validate_and_normalize().map(|()| s.gateway_url.unwrap())
        };
        assert_eq!(
            check("http://127.0.0.1:9088").unwrap(),
            "http://127.0.0.1:9088"
        );
        assert_eq!(
            check("https://LLM.example.com/").unwrap(),
            "https://llm.example.com"
        );
        assert_eq!(
            check("https://example.com/llm/gateway/").unwrap(),
            "https://example.com/llm/gateway"
        );
        for bad in [
            "",
            "llm.example.com",
            "ftp://example.com",
            "https://user:pw@example.com",
            "https://example.com/?a=1",
            "https://example.com/#top",
        ] {
            let err = check(bad).unwrap_err();
            assert!(
                format!("{err:?}").contains("/gateway_url"),
                "{bad}: {err:?}"
            );
        }
        let mut none = InstallationSettings::default();
        assert!(none.validate_and_normalize().is_ok());
        assert_eq!(none.gateway_url, None);
    }

    #[test]
    fn a_node_receives_only_the_entries_of_the_organization() {
        let entry = |target: &str, orgs: &[&str]| AllowEntry {
            cidr_or_host: target.into(),
            ports: vec![11434],
            organization_ids: orgs.iter().map(|o| o.to_string()).collect(),
            note: Some("not sent".into()),
        };
        let s = InstallationSettings {
            egress_allowlist: vec![
                entry("10.0.0.0/8", &[]),
                entry("127.0.0.1", &["org_a"]),
                entry("192.168.1.10", &["org_b"]),
            ],
            ..Default::default()
        };
        let targets: Vec<_> = s
            .rules_for("org_a")
            .into_iter()
            .map(|r| (r.cidr_or_host, r.ports))
            .collect();
        assert_eq!(
            targets,
            [
                ("10.0.0.0/8".to_string(), vec![11434]),
                ("127.0.0.1".to_string(), vec![11434])
            ]
        );
    }

    #[tokio::test]
    async fn urls_with_credentials_or_odd_schemes_are_refused() {
        let s = InstallationSettings::default();
        assert!(check(&s, "org_a", "ftp://example.com").await.is_err());
        assert!(
            check(&s, "org_a", "http://user:pw@example.com")
                .await
                .is_err()
        );
        assert_eq!(
            check(&s, "org_a", "http://127.0.0.1:11434")
                .await
                .unwrap_err()
                .code,
            "egress_denied"
        );
    }
}
