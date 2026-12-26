//! TXT and CNAME lookups for domain checks, over DNS-over-HTTPS through the egress seam.

use http::{HeaderValue, Method, header::ACCEPT};
use mttx_api::DnsRecordType;
use mttx_egress::{Policy, Request};
use serde::Deserialize;
use url::Url;

use crate::state::ApiState;

const TYPE_CNAME: u16 = 5;
const TYPE_TXT: u16 = 16;

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "Answer", default)]
    answers: Vec<Record>,
}

#[derive(Deserialize)]
struct Record {
    name: String,
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

/// The values of `record_type` records at `name`: TXT values without their quotes, CNAME
/// targets without their trailing dot. Answers for other names, such as the rest of a CNAME
/// chain, are left out.
pub async fn records(
    state: &ApiState,
    name: &str,
    record_type: DnsRecordType,
) -> Result<Vec<String>, String> {
    let (type_name, code) = match record_type {
        DnsRecordType::Txt => ("TXT", TYPE_TXT),
        DnsRecordType::Cname => ("CNAME", TYPE_CNAME),
    };
    let mut url = Url::parse(&state.settings.dns_url).map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("name", name)
        .append_pair("type", type_name);
    let mut request = Request::new(Method::GET, url);
    request
        .headers
        .insert(ACCEPT, HeaderValue::from_static("application/dns-json"));
    let response = state
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(|error| error.to_string())?;
    if !response.status.is_success() {
        return Err(format!("the resolver answered {}", response.status));
    }
    let answer: Answer =
        serde_json::from_slice(&response.body).map_err(|error| error.to_string())?;
    let wanted = name.trim_end_matches('.');
    Ok(answer
        .answers
        .into_iter()
        .filter(|record| {
            record.kind == code
                && record
                    .name
                    .trim_end_matches('.')
                    .eq_ignore_ascii_case(wanted)
        })
        .map(|record| match record_type {
            DnsRecordType::Txt => record.data.trim_matches('"').to_owned(),
            DnsRecordType::Cname => record.data.trim_end_matches('.').to_owned(),
        })
        .collect())
}
