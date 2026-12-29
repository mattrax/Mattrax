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

fn query(record_type: DnsRecordType) -> (&'static str, u16) {
    match record_type {
        DnsRecordType::Txt => ("TXT", TYPE_TXT),
        DnsRecordType::Cname => ("CNAME", TYPE_CNAME),
    }
}

fn parse_records(
    body: &[u8],
    name: &str,
    record_type: DnsRecordType,
) -> Result<Vec<String>, String> {
    let (_, code) = query(record_type);
    let answer: Answer = serde_json::from_slice(body).map_err(|error| error.to_string())?;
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

/// The values of `record_type` records at `name`: TXT values without their quotes, CNAME
/// targets without their trailing dot. Answers for other names, such as the rest of a CNAME
/// chain, are left out.
pub async fn records(
    state: &ApiState,
    name: &str,
    record_type: DnsRecordType,
) -> Result<Vec<String>, String> {
    let (type_name, _) = query(record_type);
    let mut url = Url::parse(&state.server.settings.dns_url).map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("name", name)
        .append_pair("type", type_name);
    let mut request = Request::new(Method::GET, url);
    request
        .headers
        .insert(ACCEPT, HeaderValue::from_static("application/dns-json"));
    let response = state
        .net
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(|error| error.to_string())?;
    if !response.status.is_success() {
        return Err(format!("the resolver answered {}", response.status));
    }
    parse_records(&response.body, name, record_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(records: &[(&str, u16, &str)]) -> Vec<u8> {
        let answers: Vec<_> = records
            .iter()
            .map(|(name, kind, data)| serde_json::json!({ "name": name, "type": kind, "data": data }))
            .collect();
        serde_json::to_vec(&serde_json::json!({ "Answer": answers })).expect("valid DNS JSON")
    }

    #[tear_pbt::test]
    fn answers_for_other_names_or_types_are_ignored(label: u8, other_label: u8) {
        let name = format!("_mattrax.wanted{label}.example");
        let other = format!("_mattrax.other{other_label}.example.");
        let json = body(&[
            (&name, TYPE_TXT, "\"wanted\""),
            (&other, TYPE_TXT, "\"other\""),
            (&name, TYPE_CNAME, "ignored.example."),
        ]);
        let records = parse_records(&json, &name, DnsRecordType::Txt).expect("valid DNS JSON");
        assert_eq!(records, vec!["wanted".to_owned()]);
    }

    #[tear_pbt::test]
    fn names_compare_ignoring_case_and_trailing_dot(upper: bool) {
        let name = "enterpriseenrollment.acme.example";
        let answered = if upper {
            "ENTERPRISEENROLLMENT.ACME.EXAMPLE."
        } else {
            name
        };
        let json = body(&[(answered, TYPE_CNAME, "target.example.")]);
        let records = parse_records(&json, name, DnsRecordType::Cname).expect("valid DNS JSON");
        assert_eq!(records, vec!["target.example".to_owned()]);
    }

    #[test]
    fn query_names_and_codes_match_the_record_type() {
        assert_eq!(query(DnsRecordType::Txt), ("TXT", TYPE_TXT));
        assert_eq!(query(DnsRecordType::Cname), ("CNAME", TYPE_CNAME));
    }
}
