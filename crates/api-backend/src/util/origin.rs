//! Where a request came from: the client's address, its `User-Agent`, and where
//! a trusted proxy says the client is.
//!
//! A peer listed in `MATTRAX_TRUSTED_PROXIES` may say who the client is, in
//! `Forwarded` or `X-Forwarded-For`, and where the client is, in the headers
//! `MATTRAX_CLIENT_LOCATION_HEADERS` names. Any other peer is the client itself,
//! and nothing it sends in those headers is believed.

use std::net::{IpAddr, Ipv4Addr};
use std::str::FromStr;

use http::{HeaderMap, HeaderName, header};
use mttx_domain::audit::{IpAddress, IpNet, Location, RequestOrigin};

/// The longest location value kept, in characters.
pub const LOCATION_LIMIT: usize = 64;
/// The longest `User-Agent` kept, in characters.
pub const USER_AGENT_LIMIT: usize = 256;

/// What the server believes about a request's origin, from its environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OriginSettings {
    /// Peers whose forwarding and location headers are believed.
    pub trusted_proxies: Vec<IpNet>,
    /// The headers a trusted proxy sets to say where the client is.
    pub location_headers: LocationHeaders,
}

/// The headers a trusted proxy sets to say where the client is. Each is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocationHeaders {
    pub country: Option<HeaderName>,
    pub region: Option<HeaderName>,
    pub city: Option<HeaderName>,
}

/// The origin of a request that arrived from `peer` with `headers`. `None` when
/// there is no peer address.
///
/// An untrusted peer is the client, and its forwarding and location headers are
/// ignored. A trusted peer's `Forwarded`, or else `X-Forwarded-For`, is walked
/// from the nearest hop outwards, skipping trusted proxies: the first untrusted
/// hop is the client. The `User-Agent` is the client's own header, so it is read
/// for every peer.
pub fn client_origin(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    settings: &OriginSettings,
) -> Option<RequestOrigin> {
    let peer = peer?;
    let trusted = |addr: IpAddr| {
        settings
            .trusted_proxies
            .iter()
            .any(|net| net.contains(IpAddress::new(addr)))
    };
    let proxied = trusted(peer);
    let ip = proxied
        .then(|| forwarded_client(headers, trusted))
        .flatten()
        .unwrap_or(peer);
    Some(RequestOrigin {
        ip: IpAddress::new(ip),
        user_agent: text(headers, &header::USER_AGENT, USER_AGENT_LIMIT),
        location: proxied
            .then(|| location(headers, &settings.location_headers))
            .flatten(),
    })
}

/// The client a trusted proxy chain names, if any hop names one.
fn forwarded_client(headers: &HeaderMap, trusted: impl Fn(IpAddr) -> bool) -> Option<IpAddr> {
    let hops = if headers.contains_key("forwarded") {
        hops(headers, "forwarded", forwarded_element)
    } else {
        hops(headers, "x-forwarded-for", parse_address)
    };
    client_from_hops(&hops, trusted)
}

/// Walks hops from the nearest to the farthest. The first untrusted address is
/// the client. A hop that isn't an address stops the walk, and the last address
/// read is used. When every hop is trusted, that is the farthest one.
fn client_from_hops(hops: &[Option<IpAddr>], trusted: impl Fn(IpAddr) -> bool) -> Option<IpAddr> {
    let mut client = None;
    for hop in hops.iter().rev() {
        let Some(addr) = *hop else { break };
        client = Some(addr);
        if !trusted(addr) {
            break;
        }
    }
    client
}

/// The hops a header names, from the farthest to the nearest. A value that isn't
/// text is one hop that isn't an address.
fn hops(
    headers: &HeaderMap,
    name: &str,
    element: fn(&str) -> Option<IpAddr>,
) -> Vec<Option<IpAddr>> {
    headers
        .get_all(name)
        .iter()
        .flat_map(|value| match value.to_str() {
            Ok(text) => text.split(',').map(element).collect::<Vec<_>>(),
            Err(_) => vec![None],
        })
        .collect()
}

/// The address in one `Forwarded` element, from its `for=` parameter.
fn forwarded_element(element: &str) -> Option<IpAddr> {
    let node = element.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        key.trim().eq_ignore_ascii_case("for").then_some(value)
    })?;
    parse_address(node.trim().trim_matches('"'))
}

/// An IP address as a proxy writes it: bare, in brackets, or with a port.
fn parse_address(value: &str) -> Option<IpAddr> {
    let value = value.trim();
    if let Ok(addr) = value.parse::<IpAddr>() {
        return Some(addr);
    }
    if let Some(bracketed) = value.strip_prefix('[') {
        let (addr, rest) = bracketed.split_once(']')?;
        let port_ok = rest.is_empty() || rest.strip_prefix(':').is_some_and(is_port);
        return port_ok.then(|| addr.parse::<IpAddr>().ok()).flatten();
    }
    let (addr, port) = value.split_once(':')?;
    if !is_port(port) {
        return None;
    }
    addr.parse::<Ipv4Addr>().ok().map(IpAddr::V4)
}

fn is_port(value: &str) -> bool {
    value.parse::<u16>().is_ok()
}

/// A header's first value as text, trimmed and capped. Empty or non-text values are absent.
fn text(headers: &HeaderMap, name: &HeaderName, limit: usize) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?.trim();
    (!value.is_empty()).then(|| value.chars().take(limit).collect())
}

fn location(headers: &HeaderMap, names: &LocationHeaders) -> Option<Location> {
    let read = |name: &Option<HeaderName>| {
        name.as_ref()
            .and_then(|name| text(headers, name, LOCATION_LIMIT))
    };
    let location = Location {
        country: read(&names.country),
        region: read(&names.region),
        city: read(&names.city),
    };
    let any = location.country.is_some() || location.region.is_some() || location.city.is_some();
    any.then_some(location)
}

/// Parses `MATTRAX_CLIENT_LOCATION_HEADERS`, `country=Name,region=Name,city=Name`.
pub fn parse_location_headers(value: &str) -> Result<LocationHeaders, String> {
    let mut headers = LocationHeaders::default();
    for entry in value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let invalid = || {
            format!("entries must be country=, region= or city= then a header name, not '{entry}'")
        };
        let (key, name) = entry.split_once('=').ok_or_else(invalid)?;
        let name = HeaderName::from_str(name.trim()).map_err(|_| invalid())?;
        let key = key.trim();
        let slot = match key {
            "country" => &mut headers.country,
            "region" => &mut headers.region,
            "city" => &mut headers.city,
            _ => return Err(invalid()),
        };
        if slot.replace(name).is_some() {
            return Err(format!("sets {key} more than once"));
        }
    }
    Ok(headers)
}

/// Parses `MATTRAX_TRUSTED_PROXIES`: comma-separated IP addresses and CIDR ranges.
pub fn parse_trusted_proxies(value: &str) -> Result<Vec<IpNet>, String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            IpNet::parse(entry).map_err(|error| {
                format!("entries must be IP addresses or ranges, not '{entry}': {error}")
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use http::{HeaderName, HeaderValue};

    use super::*;

    const LOCATION_NAMES: [&str; 3] = ["cf-ipcountry", "x-region", "x-city"];

    fn settings() -> OriginSettings {
        OriginSettings {
            trusted_proxies: vec![
                IpNet::parse("10.0.0.0/8").expect("a range"),
                IpNet::parse("2001:db8::/32").expect("a range"),
            ],
            location_headers: parse_location_headers(
                "country=CF-IPCountry,region=X-Region,city=X-City",
            )
            .expect("valid location headers"),
        }
    }

    fn trusted_peer() -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(10, 9, 9, 9))
    }

    fn is_trusted(addr: IpAddr) -> bool {
        settings()
            .trusted_proxies
            .iter()
            .any(|net| net.contains(IpAddress::new(addr)))
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                headers.append(name, value);
            }
        }
        headers
    }

    fn client_of(peer: IpAddr, pairs: &[(&str, &str)]) -> Option<IpAddr> {
        client_origin(Some(peer), &headers(pairs), &settings()).map(|origin| origin.ip.addr())
    }

    #[tear_pbt::test]
    fn an_untrusted_peer_is_the_client_and_its_headers_say_nothing(
        peer: IpAddr,
        forwarded: String,
        xff: String,
        country: String,
        region: String,
        city: String,
    ) {
        if is_trusted(peer) {
            return;
        }
        let headers = headers(&[
            ("forwarded", &forwarded),
            ("x-forwarded-for", &xff),
            (LOCATION_NAMES[0], &country),
            (LOCATION_NAMES[1], &region),
            (LOCATION_NAMES[2], &city),
        ]);
        let origin = client_origin(Some(peer), &headers, &settings()).expect("a peer");
        assert_eq!(origin.ip.addr(), peer);
        assert_eq!(origin.location, None);
    }

    #[tear_pbt::test]
    fn a_trusted_peer_behind_only_trusted_hops_resolves_to_the_leftmost(hops: Vec<u8>) {
        let xff = hops
            .iter()
            .map(|last| format!("10.1.0.{last}"))
            .collect::<Vec<_>>()
            .join(", ");
        let expected = hops
            .first()
            .map(|last| IpAddr::V4(Ipv4Addr::new(10, 1, 0, *last)))
            .unwrap_or(trusted_peer());
        assert_eq!(
            client_of(trusted_peer(), &[("x-forwarded-for", &xff)]),
            Some(expected)
        );
    }

    #[tear_pbt::test]
    fn the_nearest_untrusted_hop_is_the_client(chain: Vec<(bool, u8)>) {
        let hops: Vec<IpAddr> = chain
            .iter()
            .map(|(trusted, last)| {
                if *trusted {
                    IpAddr::V4(Ipv4Addr::new(10, 1, 0, *last))
                } else {
                    IpAddr::V4(Ipv4Addr::new(203, 0, 113, *last))
                }
            })
            .collect();
        let xff = hops
            .iter()
            .map(IpAddr::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let nearest_untrusted = hops.iter().rev().find(|addr| !is_trusted(**addr));
        let expected = nearest_untrusted
            .or(hops.first())
            .copied()
            .unwrap_or(trusted_peer());
        assert_eq!(
            client_of(trusted_peer(), &[("x-forwarded-for", &xff)]),
            Some(expected)
        );
    }

    #[tear_pbt::test]
    fn forwarded_takes_precedence_over_x_forwarded_for(first: u8, second: u8) {
        let forwarded = format!("for=203.0.113.{first};proto=https");
        let xff = format!("198.51.100.{second}");
        let expected = IpAddr::V4(Ipv4Addr::new(203, 0, 113, first));
        assert_eq!(
            client_of(
                trusted_peer(),
                &[("forwarded", &forwarded), ("x-forwarded-for", &xff)]
            ),
            Some(expected)
        );
    }

    #[test]
    fn a_trusted_proxy_supplies_the_location() {
        let origin = client_origin(
            Some(trusted_peer()),
            &headers(&[("cf-ipcountry", " AU "), ("x-city", "")]),
            &settings(),
        )
        .expect("a peer");
        assert_eq!(
            origin.location,
            Some(Location {
                country: Some("AU".to_owned()),
                region: None,
                city: None,
            })
        );
    }

    #[test]
    fn forwarded_accepts_a_bracketed_ipv6_address_with_a_port() {
        let origin = client_origin(
            Some(trusted_peer()),
            &headers(&[("forwarded", "for=\"[2001:4860::8888]:4711\";proto=https")]),
            &settings(),
        )
        .expect("a peer");
        assert_eq!(
            origin.ip.addr(),
            "2001:4860::8888".parse::<IpAddr>().expect("an address")
        );
    }

    #[tear_pbt::test]
    fn arbitrary_headers_never_panic_and_stay_within_their_limits(
        peer: Option<IpAddr>,
        values: Vec<String>,
    ) {
        let names = [
            "forwarded",
            "x-forwarded-for",
            "user-agent",
            LOCATION_NAMES[0],
            LOCATION_NAMES[1],
            LOCATION_NAMES[2],
        ];
        let mut headers = HeaderMap::new();
        for (name, value) in names.iter().zip(&values) {
            if let Ok(value) = HeaderValue::from_str(value) {
                headers.append(*name, value);
            }
        }
        let Some(origin) = client_origin(peer, &headers, &settings()) else {
            assert_eq!(peer, None);
            return;
        };
        assert!(
            origin
                .user_agent
                .iter()
                .all(|ua| ua.chars().count() <= USER_AGENT_LIMIT)
        );
        let location = origin
            .location
            .into_iter()
            .flat_map(|location| [location.country, location.region, location.city]);
        for value in location.flatten() {
            assert!(value.chars().count() <= LOCATION_LIMIT);
            assert!(!value.is_empty());
            assert_eq!(value.trim(), value);
        }
    }
}
