//! Domain routes: the tenant's management URL and the DNS records its domains need, with their
//! live status.

use std::sync::Arc;

use mttx_api::{
    DeploymentsRead, DnsRecordPurpose, DnsRecordState, DnsRecordStatus, DnsRecordType, DomainPath,
    DomainStatus, DomainStatusQuery, Domains, DomainsView, GET_DOMAIN_STATUS, GET_DOMAINS, Issue,
    Problem,
};
use mttx_config_schema::{ResolvedConfig, Text, normalise_hostname};
use mttx_domain::{Tenant, TenantId, WINDOWS_DISCOVERY_HOST_PREFIX};
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{TenantLayer, internal, problem_with, tenant_not_found};
use crate::dns;
use crate::domain_connect;
use crate::hosts::Hosts;
use crate::http_util::OrInternal as _;
use crate::state::ApiState;

pub fn domains(state: Arc<ApiState>) -> Group<Domains> {
    Group::<Domains>::new()
        .annotate(OpenAPI::Description(
            "Read the DNS records a tenant's domains need, with their live status.",
        ))
        .with(get_domains(Arc::clone(&state)))
        .with(get_domain_status(state))
}

/// A DNS record a domain needs, before its live status is looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequiredRecord {
    pub name: String,
    pub record_type: DnsRecordType,
    pub value: String,
    pub purpose: DnsRecordPurpose,
}

/// The DNS records `domain` needs for `tenant`, in the order they are shown. `management_host` is
/// the tenant's custom management host, if it has one.
pub fn required_records(
    tenant: &TenantId,
    domain: &str,
    management_host: Option<&str>,
    hosts: &Hosts,
) -> Vec<RequiredRecord> {
    let target = hosts.domain_target();
    let windows = format!("{WINDOWS_DISCOVERY_HOST_PREFIX}{domain}");
    let management = hosts.management_hostname(tenant, management_host);
    let mut records = Vec::new();
    if !hosts.is_trusted(domain) {
        records.push(RequiredRecord {
            name: format!("_mattrax.{domain}"),
            record_type: DnsRecordType::Txt,
            value: format!("mattrax-tenant={tenant}"),
            purpose: DnsRecordPurpose::Verification,
        });
    }
    records.push(cname(&windows, target, DnsRecordPurpose::WindowsDiscovery));
    records.push(cname(
        &format!("androidenrollment.{domain}"),
        &management,
        DnsRecordPurpose::AndroidDiscovery,
    ));
    if let Some(host) = management_host
        && host != windows
    {
        records.push(cname(host, target, DnsRecordPurpose::Management));
    }
    records
}

fn cname(name: &str, target: &str, purpose: DnsRecordPurpose) -> RequiredRecord {
    RequiredRecord {
        name: name.to_owned(),
        record_type: DnsRecordType::Cname,
        value: target.to_owned(),
        purpose,
    }
}

/// Judges one required record against what the resolver answered.
fn judge(
    record: RequiredRecord,
    tenant: &TenantId,
    lookup: Result<Vec<String>, String>,
) -> DnsRecordStatus {
    let (status, found) = match lookup {
        Ok(found) => {
            let status = if found.iter().any(|value| matches(&record, tenant, value)) {
                DnsRecordState::Ok
            } else if found.is_empty() {
                DnsRecordState::Missing
            } else {
                DnsRecordState::Mismatch
            };
            (status, found)
        }
        Err(error) => {
            tracing::warn!(name = %record.name, %error, "DNS lookup failed");
            (DnsRecordState::Unknown, Vec::new())
        }
    };
    DnsRecordStatus {
        name: record.name,
        record_type: record.record_type,
        value: record.value,
        purpose: record.purpose,
        status,
        found,
    }
}

fn matches(record: &RequiredRecord, tenant: &TenantId, value: &str) -> bool {
    match record.record_type {
        DnsRecordType::Txt => value.contains(tenant.as_str()),
        DnsRecordType::Cname => same_name(value, &record.value),
    }
}

fn same_name(left: &str, right: &str) -> bool {
    left.trim_end_matches('.')
        .eq_ignore_ascii_case(right.trim_end_matches('.'))
}

/// A domain's status for a tenant: its records judged against live DNS, and its Domain Connect offer.
async fn status(
    state: &ApiState,
    tenant: &Tenant,
    domain: &str,
    management_host: Option<&str>,
) -> DomainStatus {
    let hosts = state.hosts();
    let mut records = Vec::new();
    for record in required_records(&tenant.id, domain, management_host, hosts) {
        let lookup = dns::records(state, &record.name, record.record_type).await;
        records.push(judge(record, &tenant.id, lookup));
    }
    let management = hosts.management_hostname(&tenant.id, management_host);
    let domain_connect = domain_connect::discover(
        state,
        domain,
        &tenant.id,
        hosts.domain_target(),
        &management,
    )
    .await;
    DomainStatus {
        domain: domain.to_owned(),
        verified: tenant.domain.as_deref() == Some(domain),
        trusted: hosts.is_trusted(domain),
        records,
        domain_connect,
    }
}

/// The domain and custom management host an active configuration declares, normalised.
fn declared(config: &ResolvedConfig) -> (Option<String>, Option<String>) {
    let domain = config
        .tenant
        .domain
        .as_ref()
        .and_then(Text::as_plain)
        .and_then(normalise_hostname);
    let management_host = config
        .tenant
        .management_host
        .as_ref()
        .and_then(Text::as_plain)
        .and_then(normalise_hostname);
    (domain, management_host)
}

fn get_domains(state: Arc<ApiState>) -> Handled<Domains> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    GET_DOMAINS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let _caller: &mttx_api::TenantCaller = req.provided.get();
            let id = &req.path.tenant;
            let tenant = state
                .depot
                .tenant_get(id)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let active = state
                .active_config_and_version(id)
                .await
                .map_err(internal)?;
            let domain = match active.map(|(config, _)| declared(&config.config)) {
                Some((Some(domain), management_host)) => {
                    Some(status(&state, &tenant, &domain, management_host.as_deref()).await)
                }
                _ => None,
            };
            Ok(Responses::new(DomainsView {
                management_url: state.management_url(&tenant),
                default_management_url: state.hosts().default_management_origin(id),
                target: state.hosts().domain_target().to_owned(),
                domain,
            }))
        }
    })
}

fn get_domain_status(state: Arc<ApiState>) -> Handled<Domains> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    GET_DOMAIN_STATUS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let _caller: &mttx_api::TenantCaller = req.provided.get();
            let DomainPath { tenant: id, domain } = &req.path;
            let DomainStatusQuery { management_host } = req.query;
            let domain = normalise_hostname(domain).ok_or_else(|| {
                invalid_domain(
                    "/domain",
                    "the domain must be a hostname such as acme.example",
                )
            })?;
            let management_host = match management_host {
                Some(host) => {
                    let host = normalise_hostname(&host).ok_or_else(|| {
                        invalid_domain("/management_host", "management_host must be a hostname")
                    })?;
                    if host != domain && !host.ends_with(&format!(".{domain}")) {
                        return Err(invalid_domain(
                            "/management_host",
                            format!("management_host must be {domain} or a subdomain of it"),
                        ));
                    }
                    Some(host)
                }
                None => None,
            };
            let tenant = state
                .depot
                .tenant_get(id)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let active = state
                .active_config_and_version(id)
                .await
                .map_err(internal)?;
            let active = active
                .map(|(config, _)| declared(&config.config))
                .filter(|(active, _)| active.as_deref() == Some(domain.as_str()));
            let management_host =
                management_host.or_else(|| active.and_then(|(_, management)| management));
            Ok(Responses::new(
                status(&state, &tenant, &domain, management_host.as_deref()).await,
            ))
        }
    })
}

fn invalid_domain<L: ruse::ResponseSet>(pointer: &str, message: impl Into<String>) -> Errors<L> {
    problem_with(
        Problem::new(
            StatusCode::BAD_REQUEST,
            "invalid-domain",
            "the domain request is invalid",
        )
        .with_issues(vec![Issue {
            code: "invalid-domain".to_owned(),
            pointer: pointer.to_owned(),
            message: message.into(),
        }]),
        &[],
    )
}

#[cfg(test)]
mod tests {
    use mttx_api::DnsRecordPurpose::{
        AndroidDiscovery, Management, Verification, WindowsDiscovery,
    };

    use super::*;
    use crate::hosts::tenant_label;
    use crate::settings::Settings;

    const TEMPLATE: &str = "https://{tenant}.manage.example.test";

    fn hosts(trusted: bool) -> Hosts {
        let mut settings = Settings::for_tests("https://mattrax.example.test");
        settings.management_url = Some(TEMPLATE.to_owned());
        if trusted {
            settings.trusted_domains = vec!["acme.example".to_owned()];
        }
        Hosts::from_settings(&settings)
    }

    fn tenant(number: u128) -> TenantId {
        TenantId::parse(format!("tnt_{}", ulid::Ulid::from(number)))
            .unwrap_or_else(|_| unreachable!("every ULID is a valid tenant ID"))
    }

    fn custom(label: u8) -> String {
        format!("mdm{label}.acme.example")
    }

    #[tear_pbt::test]
    fn the_verification_record_is_required_exactly_when_the_domain_is_not_trusted(
        number: u128,
        trusted: bool,
        label: Option<u8>,
    ) {
        let management = label.map(custom);
        let records = required_records(
            &tenant(number),
            "acme.example",
            management.as_deref(),
            &hosts(trusted),
        );
        let verification = records.iter().any(|record| record.purpose == Verification);
        assert_eq!(verification, !trusted);
    }

    #[tear_pbt::test]
    fn the_management_record_is_required_exactly_for_a_custom_host_other_than_enterprise_enrollment(
        number: u128,
        label: u8,
        custom_host: bool,
        enterprise: bool,
    ) {
        let host = if enterprise {
            "enterpriseenrollment.acme.example".to_owned()
        } else {
            custom(label)
        };
        let records = required_records(
            &tenant(number),
            "acme.example",
            custom_host.then_some(host.as_str()),
            &hosts(false),
        );
        let management = records.iter().find(|record| record.purpose == Management);
        assert_eq!(management.is_some(), custom_host && !enterprise);
        if let Some(record) = management {
            assert_eq!(record.name, host);
            assert_eq!(record.value, "mattrax.example.test");
        }
    }

    #[tear_pbt::test]
    fn every_record_is_the_domain_or_under_it(number: u128, label: Option<u8>, trusted: bool) {
        let management = label.map(custom);
        let records = required_records(
            &tenant(number),
            "acme.example",
            management.as_deref(),
            &hosts(trusted),
        );
        for record in records {
            assert!(
                record.name == "acme.example" || record.name.ends_with(".acme.example"),
                "{} is outside the domain",
                record.name
            );
        }
    }

    #[tear_pbt::test]
    fn android_discovery_points_at_the_tenants_management_host(number: u128, label: Option<u8>) {
        let tenant = tenant(number);
        let management = label.map(custom);
        let records = required_records(
            &tenant,
            "acme.example",
            management.as_deref(),
            &hosts(false),
        );
        let android = records
            .iter()
            .find(|record| record.purpose == AndroidDiscovery)
            .expect("an Android discovery record");
        let expected = match &management {
            Some(host) => host.clone(),
            None => format!("{}.manage.example.test", tenant_label(&tenant)),
        };
        assert_eq!(android.name, "androidenrollment.acme.example");
        assert_eq!(android.value, expected);
    }

    fn txt(value: &str) -> RequiredRecord {
        RequiredRecord {
            name: "_mattrax.acme.example".to_owned(),
            record_type: DnsRecordType::Txt,
            value: format!("mattrax-tenant={value}"),
            purpose: Verification,
        }
    }

    #[test]
    fn a_lookup_is_judged_ok_missing_mismatched_or_unknown() {
        let id = tenant(7);
        let verification = txt(id.as_str());
        let found = |values: &[&str]| -> Result<Vec<String>, String> {
            Ok(values.iter().map(|value| (*value).to_owned()).collect())
        };
        assert_eq!(
            judge(
                verification.clone(),
                &id,
                found(&["other", &format!("mattrax-tenant={id}")])
            )
            .status,
            DnsRecordState::Ok
        );
        assert_eq!(
            judge(verification.clone(), &id, found(&[])).status,
            DnsRecordState::Missing
        );
        assert_eq!(
            judge(
                verification.clone(),
                &id,
                found(&["mattrax-tenant=tnt_other"])
            )
            .status,
            DnsRecordState::Mismatch
        );
        assert_eq!(
            judge(verification, &id, Err("no resolver".to_owned())).status,
            DnsRecordState::Unknown
        );
    }

    #[test]
    fn a_cname_is_ok_when_a_value_is_the_target_ignoring_case_and_a_trailing_dot() {
        let id = tenant(7);
        let record = cname(
            "enterpriseenrollment.acme.example",
            "Mattrax.Example.Test",
            WindowsDiscovery,
        );
        let status = judge(record, &id, Ok(vec!["mattrax.example.test.".to_owned()]));
        assert_eq!(status.status, DnsRecordState::Ok);
        assert_eq!(status.found, vec!["mattrax.example.test.".to_owned()]);
    }
}
