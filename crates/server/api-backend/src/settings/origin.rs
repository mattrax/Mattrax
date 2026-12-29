//! Where the server is told a request's origin may come from: the trusted
//! proxies and the headers a trusted proxy sets, parsed from the environment.

use std::str::FromStr;

use http::HeaderName;
use mttx_domain::audit::IpNet;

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
