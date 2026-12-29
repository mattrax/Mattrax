//! Domain Connect: the one-click setup a domain's DNS provider offers for Mattrax's tenant
//! template. Discovery is synchronous and stores nothing; any failure means no offer.

use http::{HeaderValue, Method, header::ACCEPT};
use mttx_api::{DnsRecordType, DomainConnect};
use mttx_domain::TenantId;
use mttx_egress::{Policy, Request};
use serde_json::Value;
use url::Url;

use crate::http::domains::dns;
use crate::net::hosts::normalise_host;
use crate::state::ApiState;

const PROVIDER_ID: &str = "mattrax.app";
const SERVICE_ID: &str = "tenant";

/// The Domain Connect offer for `domain`, if its DNS provider makes one for Mattrax's tenant
/// template. `target` and `management` are the hostnames the template's records point at.
pub async fn discover(
    state: &ApiState,
    domain: &str,
    tenant: &TenantId,
    target: &str,
    management: &str,
) -> Option<DomainConnect> {
    match offer(state, domain, tenant, target, management).await {
        Ok(connect) => Some(connect),
        Err(reason) => {
            tracing::debug!(%domain, %reason, "no Domain Connect offer");
            None
        }
    }
}

async fn offer(
    state: &ApiState,
    domain: &str,
    tenant: &TenantId,
    target: &str,
    management: &str,
) -> Result<DomainConnect, String> {
    let records = dns::records(
        state,
        &format!("_domainconnect.{domain}"),
        DnsRecordType::Txt,
    )
    .await?;
    let base = records
        .iter()
        .find_map(|value| api_base(value))
        .ok_or_else(|| "no Domain Connect host".to_owned())?;
    let settings_body = get(state, &settings_url(&base, domain)).await?;
    let settings = parse_settings(&settings_body)?;
    get(state, &template_url(&settings.api)).await?;
    Ok(DomainConnect {
        provider_name: settings.provider_name,
        apply_url: apply_url(&settings.sync_ux, domain, tenant, target, management)?,
    })
}

/// A provider's Domain Connect settings, with its API and sync origins.
#[derive(Debug, PartialEq, Eq)]
pub struct ProviderSettings {
    pub provider_name: String,
    pub sync_ux: String,
    pub api: String,
}

/// The API base a `_domainconnect` record names: a hostname, optionally followed by a path, with
/// no scheme, port, query, fragment or credentials. Returned as `host[/path]` without a trailing slash.
pub fn api_base(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('.');
    if value.contains("://") {
        return None;
    }
    let url = Url::parse(&format!("https://{value}")).ok()?;
    let host = url.host_str()?;
    if url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || normalise_host(host) != host
    {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    Some(format!("{host}{path}"))
}

fn settings_url(base: &str, domain: &str) -> String {
    format!("https://{base}/v2/{domain}/settings")
}

fn template_url(api: &str) -> String {
    format!("{api}/v2/domainTemplates/providers/{PROVIDER_ID}/services/{SERVICE_ID}")
}

/// The provider's settings from its `/v2/{domain}/settings` document. Both URLs must be `https`
/// origins; the display name is preferred over the provider's name.
pub fn parse_settings(document: &Value) -> Result<ProviderSettings, String> {
    let name = document
        .get("providerDisplayName")
        .and_then(Value::as_str)
        .or_else(|| document.get("providerName").and_then(Value::as_str))
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| "the settings name no provider".to_owned())?;
    Ok(ProviderSettings {
        provider_name: name.to_owned(),
        sync_ux: https_origin(document, "urlSyncUX")?,
        api: https_origin(document, "urlAPI")?,
    })
}

fn https_origin(document: &Value, key: &str) -> Result<String, String> {
    let value = document
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("the settings have no {key}"))?;
    let url = Url::parse(value).map_err(|error| format!("{key}: {error}"))?;
    if url.scheme() != "https" || url.query().is_some() || url.fragment().is_some() {
        return Err(format!("{key} is not an https origin"));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// The URL that applies Mattrax's tenant template to `domain`.
pub fn apply_url(
    sync_ux: &str,
    domain: &str,
    tenant: &TenantId,
    target: &str,
    management: &str,
) -> Result<String, String> {
    let mut url = Url::parse(&format!(
        "{sync_ux}/v2/domainTemplates/providers/{PROVIDER_ID}/services/{SERVICE_ID}/apply"
    ))
    .map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("domain", domain)
        .append_pair("tenant", tenant.as_str())
        .append_pair("target", target)
        .append_pair("management", management);
    Ok(url.into())
}

async fn get(state: &ApiState, url: &str) -> Result<Value, String> {
    let url = Url::parse(url).map_err(|error| error.to_string())?;
    let mut request = Request::new(Method::GET, url.clone());
    request
        .headers
        .insert(ACCEPT, HeaderValue::from_static("application/json"));
    let response = state
        .net
        .egress
        .send(Policy::Safe, request)
        .await
        .map_err(|error| error.to_string())?;
    if !response.status.is_success() {
        return Err(format!("{url} answered {}", response.status));
    }
    serde_json::from_slice(&response.body).map_err(|error| format!("{url}: {error}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tenant() -> TenantId {
        TenantId::parse("tnt_01JQ3V4Z8X2K6M9N0P5R7S1T3W").expect("a tenant ID")
    }

    #[tear_pbt::test]
    fn a_scheme_is_never_an_api_base(host: String) {
        assert_eq!(api_base(&format!("https://{host}")), None);
        assert_eq!(api_base(&format!("http://{host}")), None);
    }

    #[test]
    fn a_bare_host_is_an_api_base() {
        assert_eq!(
            api_base("api.dns.example.").as_deref(),
            Some("api.dns.example")
        );
        assert_eq!(
            api_base("api.dns.example/prefix/").as_deref(),
            Some("api.dns.example/prefix")
        );
        assert_eq!(api_base("api.dns.example:8443"), None);
        assert_eq!(api_base("user@api.dns.example"), None);
        assert_eq!(api_base("api.dns.example?x=1"), None);
    }

    #[test]
    fn the_display_name_is_preferred() {
        let settings = parse_settings(&json!({
            "providerName": "dns",
            "providerDisplayName": "Example DNS",
            "urlSyncUX": "https://sync.example/",
            "urlAPI": "https://api.example",
        }))
        .expect("settings");
        assert_eq!(settings.provider_name, "Example DNS");
        assert_eq!(settings.sync_ux, "https://sync.example");
        assert_eq!(settings.api, "https://api.example");
    }

    #[test]
    fn settings_need_https_origins() {
        let http = json!({
            "providerName": "dns",
            "urlSyncUX": "http://sync.example",
            "urlAPI": "https://api.example",
        });
        assert!(parse_settings(&http).is_err());
        let missing = json!({ "providerName": "dns", "urlSyncUX": "https://sync.example" });
        assert!(parse_settings(&missing).is_err());
    }

    #[tear_pbt::test]
    fn the_apply_url_round_trips_its_parameters(
        domain: String,
        target: String,
        management: String,
    ) {
        let url = apply_url(
            "https://sync.example",
            &domain,
            &tenant(),
            &target,
            &management,
        )
        .expect("apply URL");
        let url = Url::parse(&url).expect("a URL");
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("domain".to_owned(), domain),
                ("tenant".to_owned(), tenant().as_str().to_owned()),
                ("target".to_owned(), target),
                ("management".to_owned(), management),
            ]
        );
        assert_eq!(
            url.path(),
            "/v2/domainTemplates/providers/mattrax.app/services/tenant/apply"
        );
    }
}
