#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods,
    reason = "test code reads its fixtures from disk"
)]

use std::path::PathBuf;

use mttx_domain::Entropy;
use mttx_services_sdk::{
    AccessReply, Allowance, ApnsSignReply, CloudInbound, CloudRequest, Connect, Empty, HelloReply,
    HostedAllowance, Outcome, RequestFrame, ResponseFrame, ServerInbound, ServerRequest,
    SigningKey, decode_cloud_inbound, decode_server_inbound,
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
        "usage.request.json",
        "purged.request.json",
        "apns_sign.request.json",
    ] {
        let frame: RequestFrame<ServerRequest> = round_trips(name);
        let decoded = decode_cloud_inbound(&read(name)).unwrap();
        assert_eq!(decoded, CloudInbound::Request(frame));
    }
}

#[test]
fn the_access_request_fixture_round_trips() {
    let name = "access.request.json";
    let frame: RequestFrame<CloudRequest> = round_trips(name);
    let decoded = decode_server_inbound(&read(name)).unwrap();
    assert_eq!(decoded, ServerInbound::Request(frame));
}

#[test]
fn every_response_fixture_round_trips() {
    let _: HelloReply = response_round_trips("hello.response.json");
    let _: Empty = response_round_trips("purged.response.json");
    let _: ApnsSignReply = response_round_trips("apns_sign.response.json");
    assert_eq!(
        response_round_trips::<Allowance>("usage.response.json"),
        Allowance::Hosted(HostedAllowance {
            allowed_devices: Some(5),
            free_devices: 5,
            valid_until: 1_767_229_200,
        })
    );
    assert!(matches!(
        response_round_trips::<Allowance>("usage.subscribed.response.json"),
        Allowance::Hosted(HostedAllowance {
            allowed_devices: None,
            ..
        })
    ));
    let _: AccessReply = response_round_trips("access.response.json");
    let error: ResponseFrame = round_trips("error.response.json");
    assert!(matches!(error.outcome, Outcome::Error(_)));
}

#[tear_pbt::test]
fn every_allowance_round_trips_and_ignores_unknown_fields(
    hosted: bool,
    allowed_devices: Option<u32>,
    free_devices: u32,
    valid_until: i64,
) {
    let allowance = if hosted {
        Allowance::Hosted(HostedAllowance {
            allowed_devices,
            free_devices,
            valid_until,
        })
    } else {
        Allowance::Unlimited
    };
    let mut value = serde_json::to_value(allowance).unwrap();
    assert_eq!(value.as_object().unwrap().is_empty(), !hosted);
    value
        .as_object_mut()
        .unwrap()
        .insert("later".to_owned(), serde_json::Value::Bool(true));
    assert_eq!(
        serde_json::from_value::<Allowance>(value).unwrap(),
        allowance
    );
}

#[derive(Serialize, Deserialize)]
struct ConnectVector {
    key_id: String,
    seed: String,
    audience: String,
    connect: Connect,
}

struct Nines;

impl Entropy for Nines {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(9);
    }
}

#[test]
fn the_connect_fixture_is_its_seed_signing_the_upgrade() {
    use base64::Engine as _;
    let vector: ConnectVector = round_trips("connect.json");
    let seed = base64::engine::general_purpose::STANDARD
        .decode(&vector.seed)
        .unwrap();
    let key = SigningKey::from_seed(&seed).unwrap();
    assert_eq!(key.fingerprint(), vector.key_id);
    let connect = key
        .connect(&vector.audience, vector.connect.timestamp, &Nines)
        .unwrap();
    assert_eq!(connect, vector.connect);
    assert_eq!(
        connect.verify(&vector.audience, connect.timestamp).unwrap(),
        vector.key_id
    );
}
