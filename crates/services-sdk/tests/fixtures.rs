#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods,
    reason = "test code reads its fixtures from disk"
)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use mttx_domain::Entropy;
use mttx_services_sdk::signing::verify_auth;
use mttx_services_sdk::{
    Account, ApnsSignReply, AuthorizeReply, CloudInbound, CloudRequest, Empty, Handshake,
    HelloReply, Outcome, PublishedEntry, RequestFrame, ResponseFrame, ServerInbound, ServerRequest,
    SigningKey, UsageReply, account_permissions, decode_cloud_inbound, decode_server_inbound,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name)
}

fn read(name: &str) -> String {
    std::fs::read_to_string(path(name)).unwrap()
}

fn pretty<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap()
}

fn round_trips<T: Serialize + DeserializeOwned>(name: &str) -> T {
    let text = read(name);
    let value: T = serde_json::from_str(&text).unwrap();
    assert_eq!(pretty(&value), text.trim_end(), "{name}");
    value
}

fn response_round_trips<T: Serialize + DeserializeOwned>(name: &str) -> T {
    let text = read(name);
    let frame: ResponseFrame = serde_json::from_str(&text).unwrap();
    let Outcome::Ok(body) = frame.outcome else {
        panic!("{name} is not an ok response");
    };
    let typed: T = serde_json::from_value(body).unwrap();
    assert_eq!(
        pretty(&TypedResponse {
            id: &frame.id,
            ok: &typed
        }),
        text.trim_end(),
        "{name}"
    );
    assert_eq!(
        Outcome::ok(&typed).unwrap(),
        serde_json::from_str::<ResponseFrame>(&text)
            .unwrap()
            .outcome
    );
    assert!(matches!(
        decode_server_inbound(&text).unwrap(),
        ServerInbound::Response(_)
    ));
    assert!(matches!(
        decode_cloud_inbound(&text).unwrap(),
        CloudInbound::Response(_)
    ));
    typed
}

#[derive(Serialize)]
struct TypedResponse<'a, T> {
    id: &'a str,
    ok: &'a T,
}

#[test]
fn every_server_request_fixture_round_trips() {
    for name in [
        "hello.request.json",
        "tenants.request.json",
        "apns_sign.request.json",
    ] {
        let frame: RequestFrame<ServerRequest> = round_trips(name);
        let decoded = decode_cloud_inbound(&read(name)).unwrap();
        assert_eq!(decoded, CloudInbound::Request(frame));
    }
}

#[test]
fn every_cloud_request_fixture_round_trips() {
    for name in [
        "authorize.request.json",
        "limits.request.json",
        "usage.request.json",
    ] {
        let frame: RequestFrame<CloudRequest> = round_trips(name);
        let decoded = decode_server_inbound(&read(name)).unwrap();
        assert_eq!(decoded, ServerInbound::Request(frame));
    }
}

#[test]
fn every_response_fixture_round_trips() {
    let claimed: HelloReply = response_round_trips("hello.response.json");
    assert!(claimed.claim_url.is_none() && claimed.limits.limit.is_some());
    let unclaimed: HelloReply = response_round_trips("hello.response.unclaimed.json");
    assert!(unclaimed.claim_url.is_some() && unclaimed.limits.limit.is_none());
    let _: Empty = response_round_trips("tenants.response.json");
    let _: Empty = response_round_trips("limits.response.json");
    let _: ApnsSignReply = response_round_trips("apns_sign.response.json");
    let _: UsageReply = response_round_trips("usage.response.json");
    let _: AuthorizeReply = response_round_trips("authorize.response.json");
    let error: ResponseFrame = round_trips("error.response.json");
    assert!(matches!(error.outcome, Outcome::Error(_)));
}

#[test]
fn handshake_fixtures_round_trip() {
    let challenge: Handshake = round_trips("challenge.json");
    assert!(matches!(
        decode_server_inbound(&read("challenge.json")).unwrap(),
        ServerInbound::Challenge(_)
    ));
    let auth: Handshake = round_trips("auth.json");
    let (Handshake::Challenge(challenge), Handshake::Auth(auth)) = (challenge, auth) else {
        panic!("wrong handshake frames");
    };
    assert!(matches!(
        decode_cloud_inbound(&read("auth.json")).unwrap(),
        CloudInbound::Auth(_)
    ));
    let key_id = verify_auth(&auth, &challenge.nonce).unwrap();
    let vector: ConnectVector = serde_json::from_str(&read("connect.json")).unwrap();
    assert_eq!(key_id, vector.key_id);
}

#[derive(Serialize, Deserialize)]
struct ConnectVector {
    seed: String,
    key_id: String,
}

struct Nines;

impl Entropy for Nines {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(9);
    }
}

#[test]
fn the_auth_fixture_is_the_connect_vector_key_signing_the_challenge() {
    use base64::Engine as _;
    let vector: ConnectVector = serde_json::from_str(&read("connect.json")).unwrap();
    let seed = base64::engine::general_purpose::STANDARD
        .decode(&vector.seed)
        .unwrap();
    let key = SigningKey::from_seed(&seed).unwrap();
    assert_eq!(key.fingerprint(), vector.key_id);
    let Handshake::Challenge(challenge) = serde_json::from_str(&read("challenge.json")).unwrap()
    else {
        panic!("challenge.json is a challenge");
    };
    let auth = key.authenticate(&challenge.nonce, &Nines).unwrap();
    assert_eq!(
        pretty(&Handshake::Auth(auth.clone())),
        read("auth.json").trim_end()
    );
    let mut tampered = auth;
    tampered.signature.replace_range(0..4, "AAAA");
    assert!(verify_auth(&tampered, &challenge.nonce).is_err());
}

#[derive(Serialize, Deserialize)]
struct Matching {
    cases: Vec<MatchingCase>,
}

#[derive(Serialize, Deserialize)]
struct MatchingCase {
    access: Vec<PublishedEntry>,
    account: Account,
    permissions: Vec<String>,
}

#[test]
fn matching_cases_round_trip_and_agree_with_the_matcher() {
    let matching: Matching = round_trips("matching.json");
    for case in &matching.cases {
        let expected: BTreeSet<String> = case.permissions.iter().cloned().collect();
        assert_eq!(account_permissions(&case.access, &case.account), expected);
    }
}
