//! TXT lookups for domain verification, over DNS-over-HTTPS through the egress seam.

use http::{HeaderValue, Method, header::ACCEPT};
use mttx_egress::{Policy, Request};
use serde::Deserialize;
use url::Url;

use crate::state::ApiState;

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "Answer", default)]
    answers: Vec<Record>,
}

#[derive(Deserialize)]
struct Record {
    data: String,
}

/// The TXT record values at `name`, with the quotes DNS-over-HTTPS puts around them removed.
pub async fn txt_records(state: &ApiState, name: &str) -> Result<Vec<String>, String> {
    let mut url = Url::parse(&state.settings.dns_url).map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("name", name)
        .append_pair("type", "TXT");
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
    Ok(answer
        .answers
        .into_iter()
        .map(|record| record.data.trim_matches('"').to_owned())
        .collect())
}
