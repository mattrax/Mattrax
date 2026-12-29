//! `mttx domains`: the DNS records a tenant's domain needs and whether they are in place.
//! `mttx domains connect` sets them up through the DNS provider when it supports Domain Connect.

use lexopt::prelude::*;
use mttx_api::{
    DnsRecordPurpose, DnsRecordState, DnsRecordStatus, DnsRecordType, DomainPath, DomainStatus,
    DomainStatusQuery, DomainsView, TenantPath,
};
use mttx_config::Resolved;
use mttx_domain::Domain;

use crate::commands::{Kind, Node, print_help, selected_config, with_tenant};
use crate::error::{Error, Reported, Usage};
use crate::{prompt, signin};

pub const COMMAND: Node = Node {
    name: "domains",
    about: "Check and set up the DNS records a domain needs",
    usage: "mttx domains [status|connect] [<domain>]",
    kind: Kind::Group {
        children: &[STATUS, CONNECT],
        default: Some(&STATUS),
    },
};

const STATUS: Node = Node {
    name: "status",
    about: "Check a domain's DNS records (the default)",
    usage: "mttx domains [status] [<domain>] [--management-host <host>]",
    kind: Kind::Leaf(status),
};

const CONNECT: Node = Node {
    name: "connect",
    about: "Set up a domain's DNS records with your DNS provider",
    usage: "mttx domains connect [<domain>]",
    kind: Kind::Leaf(connect),
};

/// The domain and management host an action names. Returns None after
/// printing `--help`.
struct Target {
    domain: Option<String>,
    management_host: Option<String>,
}

fn parse_target(
    parser: &mut lexopt::Parser,
    action: &'static Node,
    management_host_allowed: bool,
) -> Result<Option<Target>, Error> {
    let mut domain = None;
    let mut management_host = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(None);
            }
            Long("management-host") if management_host_allowed => {
                management_host = Some(parser.value()?.string()?);
            }
            Value(value) => {
                if domain.is_some() {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                domain = Some(value.string()?);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    Ok(Some(Target {
        domain,
        management_host,
    }))
}

fn status(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(target) = parse_target(parser, action, true)? else {
        return Ok(());
    };
    let (_, resolved) = selected_config()?;
    let explicit = target.domain.as_deref().map(parse_domain).transpose()?;
    let domain = explicit.clone().or_else(|| configured_domain(&resolved));
    let management_host = target
        .management_host
        .as_deref()
        .map(parse_domain)
        .transpose()?;
    if domain.is_none() && management_host.is_some() {
        return Err(crate::error::msg(
            "--management-host needs a domain: pass <domain> or set tenant.domain in the configuration".to_owned(),
        ));
    }
    with_tenant(async |client, tenant| {
        let Some(domain) = &domain else {
            let view = client
                .get_domains(TenantPath {
                    tenant: tenant.clone(),
                })
                .await
                .map_err(crate::error::client)?;
            print_urls(&view);
            return match &view.domain {
                Some(status) => check(status, None),
                None => {
                    println!(
                        "No domain to check: set tenant.domain in the configuration or pass <domain>."
                    );
                    Ok(())
                }
            };
        };
        let status = client
            .get_domain_status(
                DomainPath {
                    tenant: tenant.clone(),
                    domain: domain.clone(),
                },
                DomainStatusQuery {
                    management_host: management_host.clone(),
                },
            )
            .await
            .map_err(crate::error::client)?;
        check(&status, explicit.as_deref())
    })
}

fn connect(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let Some(target) = parse_target(parser, action, false)? else {
        return Ok(());
    };
    let (_, resolved) = selected_config()?;
    let domain = domain_to_check(target.domain.as_deref(), &resolved)?;
    with_tenant(async |client, tenant| {
        let status = client
            .get_domain_status(
                DomainPath {
                    tenant: tenant.clone(),
                    domain: domain.clone(),
                },
                DomainStatusQuery::default(),
            )
            .await
            .map_err(crate::error::client)?;
        let Some(setup) = &status.domain_connect else {
            let pending = pending_records(&status.records);
            if pending.is_empty() {
                println!("All records for {domain} are in place. Nothing to add.");
                return Ok(());
            }
            println!(
                "Your DNS provider doesn't support automatic setup. Add these records by hand:"
            );
            println!();
            print_records(&pending);
            return Err(Reported(
                "add the records above, then run `mttx domains` to check them".to_owned(),
            )
            .into());
        };
        println!(
            "Add Mattrax's records to {domain} with {} at:",
            setup.provider_name
        );
        println!("  {}", setup.apply_url);
        if prompt::stdin_is_terminal() {
            signin::open_browser(&setup.apply_url);
        }
        println!("Then run `mttx domains` to check them.");
        Ok(())
    })
}

fn print_urls(view: &DomainsView) {
    println!("Management URL: {}", view.management_url);
    println!("Default management URL: {}", view.default_management_url);
    println!("Domain target: {}", view.target);
}

/// Prints a domain's records and fails when any is missing or different, so
/// scripts and agents can check the DNS. `explicit` is the domain the person
/// typed, if any, for the Domain Connect hint.
fn check(status: &DomainStatus, explicit: Option<&str>) -> Result<(), Error> {
    println!();
    println!("Domain: {}", status.domain);
    println!("Verified: {}", yes_no(status.verified));
    if status.trusted {
        println!(
            "Trusted: yes (the server vouches for this domain, so the _mattrax record isn't needed)"
        );
    } else {
        println!("Trusted: no");
    }
    println!();
    print_records(&status.records);
    if let Some(setup) = &status.domain_connect {
        let command = match explicit {
            Some(domain) => format!("mttx domains connect {domain}"),
            None => "mttx domains connect".to_owned(),
        };
        println!();
        println!(
            "Your DNS provider ({}) supports automatic setup: run `{command}`",
            setup.provider_name
        );
    }
    let unresolved = unresolved(&status.records);
    if unresolved == 0 {
        return Ok(());
    }
    Err(Reported(format!(
        "{unresolved} DNS record(s) missing or different; add or fix them and run `mttx domains` again"
    ))
    .into())
}

/// Prints one row per record, then the values the resolver found for any
/// record that has the wrong value.
fn print_records(records: &[DnsRecordStatus]) {
    if records.is_empty() {
        return;
    }
    let headers = ["STATUS", "TYPE", "NAME", "VALUE", "PURPOSE"];
    let rows = records
        .iter()
        .map(|record| {
            [
                state_label(record.status),
                record_type_label(record.record_type),
                record.name.as_str(),
                record.value.as_str(),
                purpose_label(record.purpose),
            ]
        })
        .collect::<Vec<_>>();
    let mut widths = headers.map(str::len);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.len());
        }
    }
    println!("{}", table_row(headers, widths));
    for (row, record) in rows.iter().zip(records) {
        println!("{}", table_row(*row, widths));
        if record.status == DnsRecordState::Mismatch && !record.found.is_empty() {
            println!("  found: {}", record.found.join(", "));
        }
    }
}

fn table_row(cells: [&str; 5], widths: [usize; 5]) -> String {
    cells
        .iter()
        .zip(widths)
        .map(|(cell, width)| format!("{cell:<width$}"))
        .collect::<Vec<_>>()
        .join("  ")
        .trim_end()
        .to_owned()
}

fn pending_records(records: &[DnsRecordStatus]) -> Vec<DnsRecordStatus> {
    records
        .iter()
        .filter(|record| record.status != DnsRecordState::Ok)
        .cloned()
        .collect()
}

/// The records that are missing or have the wrong value. Records whose
/// lookup failed don't count: they couldn't be checked.
fn unresolved(records: &[DnsRecordStatus]) -> usize {
    records
        .iter()
        .filter(|record| {
            matches!(
                record.status,
                DnsRecordState::Missing | DnsRecordState::Mismatch
            )
        })
        .count()
}

fn state_label(state: DnsRecordState) -> &'static str {
    match state {
        DnsRecordState::Ok => "ok",
        DnsRecordState::Missing => "missing",
        DnsRecordState::Mismatch => "different value",
        DnsRecordState::Unknown => "couldn't check",
    }
}

fn record_type_label(record_type: DnsRecordType) -> &'static str {
    match record_type {
        DnsRecordType::Txt => "TXT",
        DnsRecordType::Cname => "CNAME",
    }
}

fn purpose_label(purpose: DnsRecordPurpose) -> &'static str {
    match purpose {
        DnsRecordPurpose::Verification => "verification",
        DnsRecordPurpose::WindowsDiscovery => "windows-discovery",
        DnsRecordPurpose::AndroidDiscovery => "android-discovery",
        DnsRecordPurpose::Management => "management",
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn parse_domain(domain: &str) -> Result<String, Error> {
    Domain::parse(domain)
        .map(String::from)
        .map_err(|error| crate::error::msg(error.to_string()))
}

fn configured_domain(resolved: &Resolved) -> Option<String> {
    resolved
        .config
        .tenant
        .domain
        .as_ref()
        .map(|domain| domain.as_str().to_owned())
}

fn domain_to_check(explicit: Option<&str>, resolved: &Resolved) -> Result<String, Error> {
    match explicit {
        Some(domain) => parse_domain(domain),
        None => configured_domain(resolved).ok_or_else(|| {
            crate::error::msg(
                "no domain to check: pass <domain> or set tenant.domain in the configuration"
                    .to_owned(),
            )
        }),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]
mod tests {
    use mttx_api::{DnsRecordPurpose, DnsRecordState, DnsRecordStatus, DnsRecordType};

    use mttx_domain::Domain;

    use super::{pending_records, unresolved};

    fn record(status: DnsRecordState) -> DnsRecordStatus {
        DnsRecordStatus {
            name: "_mattrax.example.com".to_owned(),
            record_type: DnsRecordType::Txt,
            value: "mattrax-tenant=tnt_1".to_owned(),
            purpose: DnsRecordPurpose::Verification,
            status,
            found: Vec::new(),
        }
    }

    #[test]
    fn only_missing_or_different_records_fail_the_check() {
        assert_eq!(unresolved(&[record(DnsRecordState::Ok)]), 0);
        assert_eq!(unresolved(&[record(DnsRecordState::Unknown)]), 0);
        assert_eq!(
            unresolved(&[
                record(DnsRecordState::Ok),
                record(DnsRecordState::Missing),
                record(DnsRecordState::Mismatch),
            ]),
            2
        );
    }

    #[test]
    fn pending_lists_every_record_not_yet_ok() {
        let records = [
            record(DnsRecordState::Ok),
            record(DnsRecordState::Missing),
            record(DnsRecordState::Mismatch),
            record(DnsRecordState::Unknown),
        ];
        assert_eq!(pending_records(&records).len(), 3);
        assert!(pending_records(&records[..1]).is_empty());
    }

    #[test]
    fn domains_are_compared_without_case_or_trailing_dot() {
        assert_eq!(
            Domain::parse(" Example.COM. ").map(String::from),
            Ok("example.com".to_owned())
        );
    }
}
