//! Which hostname a request names, and the management origin devices use for a tenant.
//!
//! Pure: settings and names in, decisions out. Request gating, the TLS ask endpoint,
//! device URLs and domain checks all go through here.

use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Tenant, TenantId};

use crate::settings::{Settings, TENANT_PLACEHOLDER};

const TENANT_PREFIX: &str = "tnt_";
const LABEL_LENGTH: usize = 26;
const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const DEVICE_PATH_PREFIXES: [&str; 3] = ["/mdm/", "/EnrollmentServer/", "/.well-known/"];
const HEALTH_PATH: &str = "/api/v1/health";

/// The host a request names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKind {
    /// The server's public host.
    Public,
    /// A tenant's default management host.
    Tenant(TenantId),
    /// Any other host, normalised.
    Other(String),
}

/// The configuration's plain `tenant.management_host`, normalised.
pub(crate) fn management_host_of(config: &ResolvedConfig) -> Option<String> {
    config
        .tenant
        .management_host
        .as_ref()
        .and_then(|text| text.as_plain())
        .and_then(mttx_config_schema::normalise_hostname)
}

/// The hosts this server answers for and the management origins it hands out.
#[derive(Clone, Debug)]
pub struct Hosts {
    public_origin: String,
    public_host: String,
    management_template: Option<String>,
    management_suffix: Option<String>,
    domain_target: String,
    trusted_domains: Vec<String>,
}

impl Hosts {
    /// The hosts for a server's settings.
    pub fn from_settings(settings: &Settings) -> Self {
        let public_host = host_of(&settings.public_url).unwrap_or_default();
        let management_suffix = settings.management_url.as_deref().and_then(|template| {
            let host = host_of(&template.replace(TENANT_PLACEHOLDER, "tenant"))?;
            host.strip_prefix("tenant.").map(str::to_owned)
        });
        Self {
            public_origin: settings.public_url.clone(),
            domain_target: settings
                .domain_target
                .clone()
                .unwrap_or_else(|| public_host.clone()),
            public_host,
            management_template: settings.management_url.clone(),
            management_suffix,
            trusted_domains: settings.trusted_domains.clone(),
        }
    }

    /// Which host a request names: the public host, a tenant's default management
    /// host, or any other. Ignores case, a port and a trailing dot.
    pub fn classify(&self, host: &str) -> HostKind {
        let host = normalise_host(host);
        if host == self.public_host {
            return HostKind::Public;
        }
        match self.tenant_of_default_host(&host) {
            Some(tenant) => HostKind::Tenant(tenant),
            None => HostKind::Other(host),
        }
    }

    /// The origin of a tenant's default management host: the template filled in with
    /// its label, or the public origin when no template is set.
    pub fn default_management_origin(&self, tenant: &TenantId) -> String {
        match &self.management_template {
            Some(template) => template.replace(TENANT_PLACEHOLDER, &tenant_label(tenant)),
            None => self.public_origin.clone(),
        }
    }

    /// The origin devices use for a tenant: its custom management host when it has one,
    /// else its default.
    pub fn management_origin(&self, tenant: &Tenant) -> String {
        self.management_origin_for(&tenant.id, tenant.management_host.as_deref())
    }

    /// The origin a tenant's devices use once `management_host` is its management host:
    /// that host when set, else the tenant's default.
    pub fn management_origin_for(
        &self,
        tenant: &TenantId,
        management_host: Option<&str>,
    ) -> String {
        match management_host {
            Some(host) => format!("https://{host}"),
            None => self.default_management_origin(tenant),
        }
    }

    /// The hostname devices reach a tenant on: the given custom management host, or the host of
    /// the tenant's default management origin.
    pub fn management_hostname(&self, tenant: &TenantId, management_host: Option<&str>) -> String {
        match management_host {
            Some(host) => host.to_owned(),
            None => host_of(&self.default_management_origin(tenant)).unwrap_or_default(),
        }
    }

    /// The hostname custom hostnames point at with a CNAME.
    pub fn domain_target(&self) -> &str {
        &self.domain_target
    }

    /// Whether the operator vouches for a domain, so its `_mattrax.<domain>` record is not checked.
    pub fn is_trusted(&self, domain: &str) -> bool {
        mttx_config_schema::normalise_hostname(domain)
            .is_some_and(|domain| self.trusted_domains.contains(&domain))
    }

    fn tenant_of_default_host(&self, host: &str) -> Option<TenantId> {
        let suffix = self.management_suffix.as_deref()?;
        let label = host.strip_suffix(suffix)?.strip_suffix('.')?;
        parse_tenant_label(label)
    }
}

/// Whether a host serves a request path. A tenant's own host serves only device
/// routes and the health check; the public host and any other host serve everything.
pub fn allows_path(kind: &HostKind, path: &str) -> bool {
    match kind {
        HostKind::Tenant(_) => {
            path == HEALTH_PATH
                || DEVICE_PATH_PREFIXES
                    .iter()
                    .any(|prefix| path.starts_with(prefix))
        }
        HostKind::Public | HostKind::Other(_) => true,
    }
}

/// A tenant's management label: its ULID, lowercase, without the `tnt_` prefix.
pub fn tenant_label(tenant: &TenantId) -> String {
    tenant
        .as_str()
        .strip_prefix(TENANT_PREFIX)
        .unwrap_or(tenant.as_str())
        .to_ascii_lowercase()
}

/// The tenant a label names, if it is a tenant's label.
pub fn parse_tenant_label(label: &str) -> Option<TenantId> {
    let upper = label.to_ascii_uppercase();
    if upper.len() != LABEL_LENGTH || !upper.bytes().all(|byte| CROCKFORD.contains(&byte)) {
        return None;
    }
    TenantId::parse(format!("{TENANT_PREFIX}{upper}")).ok()
}

fn host_of(origin: &str) -> Option<String> {
    url::Url::parse(origin)
        .ok()?
        .host_str()
        .map(str::to_ascii_lowercase)
}

/// A host as a request names it, lowercase without a port or a trailing dot.
pub fn normalise_host(value: &str) -> String {
    let value = value.trim().to_ascii_lowercase();
    let host = match value.rsplit_once(':') {
        Some((host, port))
            if !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && (!host.contains(':') || host.ends_with(']')) =>
        {
            host
        }
        _ => value.as_str(),
    };
    host.strip_suffix('.').unwrap_or(host).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = "https://{tenant}.manage.example.test";

    fn hosts(template: Option<&str>) -> Hosts {
        let mut settings = Settings::for_tests("https://mattrax.example.test");
        settings.management_url = template.map(str::to_owned);
        Hosts::from_settings(&settings)
    }

    fn tenant(number: u128) -> TenantId {
        TenantId::parse(format!("{TENANT_PREFIX}{}", ulid::Ulid::from(number)))
            .unwrap_or_else(|_| unreachable!("every ULID is a valid tenant ID"))
    }

    fn default_host(hosts: &Hosts, tenant: &TenantId) -> String {
        hosts
            .default_management_origin(tenant)
            .trim_start_matches("https://")
            .to_owned()
    }

    #[tear_pbt::test]
    fn a_tenants_default_host_classifies_as_that_tenant(number: u128) {
        let hosts = hosts(Some(TEMPLATE));
        let tenant = tenant(number);
        assert_eq!(
            hosts.classify(&default_host(&hosts, &tenant)),
            HostKind::Tenant(tenant)
        );
    }

    #[tear_pbt::test]
    fn classification_ignores_case_a_port_and_a_trailing_dot(
        number: u128,
        port: u16,
        upper: bool,
        dot: bool,
    ) {
        let hosts = hosts(Some(TEMPLATE));
        let tenant = tenant(number);
        let host = default_host(&hosts, &tenant);
        let host = if upper {
            host.to_ascii_uppercase()
        } else {
            host
        };
        let dot = if dot { "." } else { "" };
        assert_eq!(
            hosts.classify(&format!("{host}{dot}:{port}")),
            HostKind::Tenant(tenant)
        );
    }

    #[tear_pbt::test]
    fn the_public_host_is_never_a_tenants_host(number: u128, upper: bool) {
        let hosts = hosts(Some(TEMPLATE));
        let public = if upper {
            "MATTRAX.EXAMPLE.TEST"
        } else {
            "mattrax.example.test"
        };
        let tenant = tenant(number);
        assert_eq!(hosts.classify(public), HostKind::Public);
        assert_ne!(
            hosts.classify(&default_host(&hosts, &tenant)),
            HostKind::Public
        );
    }

    #[tear_pbt::test]
    fn a_tenant_host_never_serves_the_api_or_the_web_ui(suffix: String) {
        let kind = HostKind::Tenant(tenant(0));
        let api = format!("/api/{suffix}");
        let ui = format!("/{suffix}");
        assert!(!allows_path(&kind, &api) || api == HEALTH_PATH);
        assert!(
            !allows_path(&kind, &ui)
                || DEVICE_PATH_PREFIXES
                    .iter()
                    .any(|prefix| ui.starts_with(prefix))
        );
    }

    #[tear_pbt::test]
    fn a_tenant_host_serves_its_device_routes(suffix: String) {
        let kind = HostKind::Tenant(tenant(0));
        assert!(allows_path(&kind, &format!("/mdm/{suffix}")));
        assert!(allows_path(&kind, &format!("/EnrollmentServer/{suffix}")));
        assert!(allows_path(&kind, &format!("/.well-known/{suffix}")));
    }

    #[tear_pbt::test]
    fn the_public_and_other_hosts_serve_every_path(path: String, host: String) {
        assert!(allows_path(&HostKind::Public, &path));
        assert!(allows_path(&HostKind::Other(normalise_host(&host)), &path));
    }

    #[tear_pbt::test]
    fn only_a_tenants_own_default_host_classifies_as_that_tenant(host: String) {
        let hosts = hosts(Some(TEMPLATE));
        if let HostKind::Tenant(tenant) = hosts.classify(&host) {
            assert_eq!(normalise_host(&host), default_host(&hosts, &tenant));
        }
    }

    #[tear_pbt::test]
    fn a_custom_management_host_is_the_tenants_origin(number: u128, label: u8) {
        let hosts = hosts(Some(TEMPLATE));
        let mut tenant = Tenant {
            id: tenant(number),
            name: String::new(),
            domain: Some("example.test".to_owned()),
            management_host: Some(format!("mdm{label}.example.test")),
            created_at: mttx_domain::Timestamp::from_unix_timestamp(0)
                .unwrap_or_else(|_| unreachable!("0 is a valid timestamp")),
            active_deployment: None,
            deleted_at: None,
            restore_by: None,
        };
        assert_eq!(
            hosts.management_origin(&tenant),
            format!("https://mdm{label}.example.test")
        );
        tenant.management_host = None;
        assert_eq!(
            hosts.management_origin(&tenant),
            format!("https://{}", default_host(&hosts, &tenant.id))
        );
    }

    #[test]
    fn a_template_has_the_tenant_as_its_whole_leftmost_label() {
        for template in [
            "https://manage.{tenant}.example.test",
            "https://{tenant}x.example.test",
            "https://{tenant}.{tenant}.example.test",
            "http://{tenant}.example.test",
            "https://{tenant}.example.test/path",
        ] {
            assert!(
                crate::settings::parse_management_template(template).is_err(),
                "{template} was accepted"
            );
        }
        assert_eq!(
            crate::settings::parse_management_template(" HTTPS://{tenant}.Manage.example.test/ "),
            Ok("https://{tenant}.manage.example.test".to_owned())
        );
    }
}
