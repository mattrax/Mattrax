//! Apple root and intermediate certificates, Apple Push CSRs, and APNs certificate checks.

use plist::{Dictionary, Value};

use crate::{Certificate, Error, PrivateKey, Result};

pub static APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY: &str = r#"-----BEGIN CERTIFICATE-----
MIIEGDCCAwCgAwIBAgIIBLn7ZZFKmGkwDQYJKoZIhvcNAQELBQAwYjELMAkGA1UE
BhMCVVMxEzARBgNVBAoTCkFwcGxlIEluYy4xJjAkBgNVBAsTHUFwcGxlIENlcnRp
ZmljYXRpb24gQXV0aG9yaXR5MRYwFAYDVQQDEw1BcHBsZSBSb290IENBMB4XDTEz
MDUyNDE3NDMzN1oXDTI4MDUyNDE3NDMzN1owgYwxQDA+BgNVBAMMN0FwcGxlIEFw
cGxpY2F0aW9uIEludGVncmF0aW9uIDIgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkx
JjAkBgNVBAsMHUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9yaXR5MRMwEQYDVQQK
DApBcHBsZSBJbmMuMQswCQYDVQQGEwJVUzCCASIwDQYJKoZIhvcNAQEBBQADggEP
ADCCAQoCggEBALhIoWdsVgid5XDFRvSvheO9Ot6h59moNjwZYqV8FaBHs2uBGxCs
/th05g41sFhPdNij/u0t7qRzJVnUltwmz50ni1Sc3JKx4DMSGGKZyLmvNhikaoGR
pxVt3d0PLcwFgR19EMwpiaPJDJmqouzZAWdpBwI8F79EKCSxxCw11rECAAgl71Cn
B9slxsNPb1uHvirxk6fUbF6yOS4EqeFtHDuuOXE/BPO59FedIwBPmYNen/AMAVi+
tdHs17J+wmXi8ew8pvxu21az7goGsgtLyaLw8TH2rt41bMOAXlBjkLa6bVzA458m
g0od3pupsFpv+5trgezd3zLe/C5Cosp4WtcCAwEAAaOBpjCBozAdBgNVHQ4EFgQU
9758IWCR2z0be9g6MoFp355sf5swDwYDVR0TAQH/BAUwAwEB/zAfBgNVHSMEGDAW
gBQr0GlHlHYJ/vRrjS5ApvdHTX8IXjAuBgNVHR8EJzAlMCOgIaAfhh1odHRwOi8v
Y3JsLmFwcGxlLmNvbS9yb290LmNybDAOBgNVHQ8BAf8EBAMCAQYwEAYKKoZIhvdj
ZAYCAwQCBQAwDQYJKoZIhvcNAQELBQADggEBAJXNjf2kXfXxwIdJh92zM5OthBLQ
IZPj2dbarwkigmANPFlC8S0Bk7Y///Qq9O4VanjBLvs7TBCuZUPLz6gO6z03kEUv
CEqNqIhrGRcR4prb72e4B/Hk2IYLcXfT84ngr6TqKAWkPzR5ZTaDVBJBcdcdEiHc
UFVFzo6899xV0LPKKFGsc1EHrHl/i26SoDcJYTEvodG66+FcN8DY0RsM5+AQUkKk
lH+L9mAiYHygwD/BlYXVwidjsGJWme0l9MyImZncVBwXBQG3eeiBhThAwrkI7U1i
1Cv2KQbxZ6HhHQWNcgx3DvaglCtRiBKEU/LzkgkIhPPov6ETJs/8F5I3u0A=
-----END CERTIFICATE-----"#;

pub static APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY: &str = r#"-----BEGIN CERTIFICATE-----
MIIEUTCCAzmgAwIBAgIQfK9pCiW3Of57m0R6wXjF7jANBgkqhkiG9w0BAQsFADBi
MQswCQYDVQQGEwJVUzETMBEGA1UEChMKQXBwbGUgSW5jLjEmMCQGA1UECxMdQXBw
bGUgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkxFjAUBgNVBAMTDUFwcGxlIFJvb3Qg
Q0EwHhcNMjAwMjE5MTgxMzQ3WhcNMzAwMjIwMDAwMDAwWjB1MUQwQgYDVQQDDDtB
cHBsZSBXb3JsZHdpZGUgRGV2ZWxvcGVyIFJlbGF0aW9ucyBDZXJ0aWZpY2F0aW9u
IEF1dGhvcml0eTELMAkGA1UECwwCRzMxEzARBgNVBAoMCkFwcGxlIEluYy4xCzAJ
BgNVBAYTAlVTMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA2PWJ/KhZ
C4fHTJEuLVaQ03gdpDDppUjvC0O/LYT7JF1FG+XrWTYSXFRknmxiLbTGl8rMPPbW
BpH85QKmHGq0edVny6zpPwcR4YS8Rx1mjjmi6LRJ7TrS4RBgeo6TjMrA2gzAg9Dj
+ZHWp4zIwXPirkbRYp2SqJBgN31ols2N4Pyb+ni743uvLRfdW/6AWSN1F7gSwe0b
5TTO/iK1nkmw5VW/j4SiPKi6xYaVFuQAyZ8D0MyzOhZ71gVcnetHrg21LYwOaU1A
0EtMOwSejSGxrC5DVDDOwYqGlJhL32oNP/77HK6XF8J4CjDgXx9UO0m3JQAaN4LS
VpelUkl8YDib7wIDAQABo4HvMIHsMBIGA1UdEwEB/wQIMAYBAf8CAQAwHwYDVR0j
BBgwFoAUK9BpR5R2Cf70a40uQKb3R01/CF4wRAYIKwYBBQUHAQEEODA2MDQGCCsG
AQUFBzABhihodHRwOi8vb2NzcC5hcHBsZS5jb20vb2NzcDAzLWFwcGxlcm9vdGNh
MC4GA1UdHwQnMCUwI6AhoB+GHWh0dHA6Ly9jcmwuYXBwbGUuY29tL3Jvb3QuY3Js
MB0GA1UdDgQWBBQJ/sAVkPmvZAqSErkmKGMMl+ynsjAOBgNVHQ8BAf8EBAMCAQYw
EAYKKoZIhvdjZAYCAQQCBQAwDQYJKoZIhvcNAQELBQADggEBAK1lE+j24IF3RAJH
Qr5fpTkg6mKp/cWQyXMT1Z6b0KoPjY3L7QHPbChAW8dVJEH4/M/BtSPp3Ozxb8qA
HXfCxGFJJWevD8o5Ja3T43rMMygNDi6hV0Bz+uZcrgZRKe3jhQxPYdwyFot30ETK
XXIDMUacrptAGvr04NM++i+MZp+XxFRZ79JI9AeZSWBZGcfdlNHAwWx/eCHvDOs7
bJmCS1JgOLU5gm3sUjFTvg+RTElJdI+mUcuER04ddSduvfnSXPN/wmwLCTbiZOTC
NwMUGdXqapSqqdv+9poIZ4vvK7iqF0mDr8/LvOnP6pVxsLRFoszlh6oKw0E6eVza
UDSdlTs=
-----END CERTIFICATE-----"#;

pub static APPLE_ROOT_CA: &str = r#"-----BEGIN CERTIFICATE-----
MIIEuzCCA6OgAwIBAgIBAjANBgkqhkiG9w0BAQUFADBiMQswCQYDVQQGEwJVUzET
MBEGA1UEChMKQXBwbGUgSW5jLjEmMCQGA1UECxMdQXBwbGUgQ2VydGlmaWNhdGlv
biBBdXRob3JpdHkxFjAUBgNVBAMTDUFwcGxlIFJvb3QgQ0EwHhcNMDYwNDI1MjE0
MDM2WhcNMzUwMjA5MjE0MDM2WjBiMQswCQYDVQQGEwJVUzETMBEGA1UEChMKQXBw
bGUgSW5jLjEmMCQGA1UECxMdQXBwbGUgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkx
FjAUBgNVBAMTDUFwcGxlIFJvb3QgQ0EwggEiMA0GCSqGSIb3DQEBAQUAA4IBDwAw
ggEKAoIBAQDkkakJH5HbHkdQ6wXtXnmELes2oldMVeyLGYne+Uts9QerIjAC6Bg+
+FAJ039BqJj50cpmnCRrEdCju+QbKsMflZ56DKRHi1vUFjczy8QPTc4UadHJGXL1
XQ7Vf1+b8iUDulWPTV0N8WQ1IxVLFVkds5T39pyez1C6wVhQZ48ItCD3y6wsIG9w
tj8BMIy3Q88PnT3zK0koGsj+zrW5DtleHNbLPbU6rfQPDgCSC7EhFi501TwN22IW
q6NxkkdTVcGvL0Gz+PvjcM3mo0xFfh9Ma1CWQYnEdGILEINBhzOKgbEwWOxaBDKM
aLOPHd5lc/9nXmW8Sdh2nzMUZaF3lMktAgMBAAGjggF6MIIBdjAOBgNVHQ8BAf8E
BAMCAQYwDwYDVR0TAQH/BAUwAwEB/zAdBgNVHQ4EFgQUK9BpR5R2Cf70a40uQKb3
R01/CF4wHwYDVR0jBBgwFoAUK9BpR5R2Cf70a40uQKb3R01/CF4wggERBgNVHSAE
ggEIMIIBBDCCAQAGCSqGSIb3Y2QFATCB8jAqBggrBgEFBQcCARYeaHR0cHM6Ly93
d3cuYXBwbGUuY29tL2FwcGxlY2EvMIHDBggrBgEFBQcCAjCBthqBs1JlbGlhbmNl
IG9uIHRoaXMgY2VydGlmaWNhdGUgYnkgYW55IHBhcnR5IGFzc3VtZXMgYWNjZXB0
YW5jZSBvZiB0aGUgdGhlbiBhcHBsaWNhYmxlIHN0YW5kYXJkIHRlcm1zIGFuZCBj
b25kaXRpb25zIG9mIHVzZSwgY2VydGlmaWNhdGUgcG9saWN5IGFuZCBjZXJ0aWZp
Y2F0aW9uIHByYWN0aWNlIHN0YXRlbWVudHMuMA0GCSqGSIb3DQEBBQUAA4IBAQBc
NplMLXi37Yyb3PN3m/J20ncwT8EfhYOFG5k9RzfyqZtAjizUsZAS2L70c5vu0mQP
y3lPNNiiPvl4/2vIB+x9OYOLUyDTOMSxv5pPCmv/K/xZpwUJfBdAVhEedNO3iyM7
R6PVbyTi69G3cN8PReEnyvFteO3ntRcXqNx+IjXKJdXZD9Zr1KIkIxH3oayPc4Fg
xhtbCS+SsvhESPBgOJ4V9T0mZyCKM2r3DYLP3uujL/lTaltkwGMzd/c6ByxW69oP
IQ7aunMZT7XZNn/Bh1XZp5m5MkL72NVxnn6hUrcbvZNCJBIqxw8dtk2cXmPIS4AX
UKqK1drk/NAJBzewdXUh
-----END CERTIFICATE-----"#;


/// Sign an Apple Push CSR with a vendor certificate key (PKCS#1 v1.5 SHA-256).
pub fn sign_apple_push_csr(
    csr_der: &[u8],
    vendor_cert_pem: &str,
    vendor_key_pem: &str,
) -> Result<Vec<u8>> {
    let cert = Certificate::from_pem(vendor_cert_pem)?;
    let key = PrivateKey::from_pem(vendor_key_pem)?;
    if !cert.matches_private_key(&key) {
        return Err(Error::Key(
            "vendor private key does not match vendor certificate".into(),
        ));
    }
    key.sign_pkcs1v15_sha256(csr_der)
}

/// Build the vendor certificate + WWDR intermediate + Apple root chain PEM.
pub fn apple_push_certificate_chain(vendor_cert_pem: &str) -> Result<String> {
    let vendor = Certificate::from_pem(vendor_cert_pem)?;
    let vendor_pem = vendor.to_pem();
    let vendor_pem = vendor_pem.trim_end_matches('\n');
    let wwdr = APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY.trim();
    let root = APPLE_ROOT_CA.trim();
    Ok(format!("{vendor_pem}\n{wwdr}\n{root}"))
}

/// Build the XML plist submitted for Apple Push certificate issuance.
pub fn apple_push_csr_plist(
    chain_pem: &str,
    csr_der: &[u8],
    signature: &[u8],
) -> Result<Vec<u8>> {
    let mut dict = Dictionary::new();
    dict.insert(
        "PushCertCertificateChain".to_string(),
        Value::String(chain_pem.to_string()),
    );
    dict.insert(
        "PushCertRequestCSR".to_string(),
        Value::Data(csr_der.to_vec()),
    );
    dict.insert(
        "PushCertSignature".to_string(),
        Value::Data(signature.to_vec()),
    );
    let mut out = Vec::new();
    Value::Dictionary(dict)
        .to_writer_xml(&mut out)
        .map_err(|err| Error::Apple(format!("failed to encode plist: {err}")))?;
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApnsCertificateInfo {
    pub topic: String,
    pub not_before: i64,
    pub not_after: i64,
    pub fingerprint_sha256: String,
}

/// Parse a PEM-encoded APNs certificate into DER bytes.
pub fn parse_apns_certificate_pem(pem: &str) -> Result<Vec<u8>> {
    let cert = Certificate::from_pem(pem)?;
    Ok(cert.to_der().to_vec())
}

/// Validate an APNs leaf certificate and private key and extract its topic.
pub fn validate_apns_certificate(
    cert_der: &[u8],
    key: &PrivateKey,
    now_unix: i64,
) -> Result<ApnsCertificateInfo> {
    let leaf = Certificate::from_der(cert_der)
        .map_err(|err| Error::Certificate(format!("invalid APNs certificate: {err}")))?;
    let not_before = leaf.not_before();
    let not_after = leaf.not_after();
    if now_unix < not_before {
        return Err(Error::Certificate(format!(
            "APNs certificate is not valid before {not_before}"
        )));
    }
    if now_unix >= not_after {
        return Err(Error::Certificate(format!(
            "APNs certificate expired at {not_after}"
        )));
    }
    if !leaf.matches_private_key(key) {
        return Err(Error::Key(
            "APNs private key does not match certificate".into(),
        ));
    }
    let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY)?;
    let wwdr = Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY)?;
    let root = Certificate::from_pem(APPLE_ROOT_CA)?;
    if leaf == aia || leaf == wwdr || leaf == root {
        return Err(Error::Certificate(
            "certificate is a CA certificate, not an APNs leaf certificate".into(),
        ));
    }
    leaf.verify_chain(&[aia, wwdr], &[root], now_unix)
        .map_err(|err| {
            Error::Certificate(format!("APNs certificate chain verification failed: {err}"))
        })?;
    let subject = leaf.subject();
    let topic = subject.user_id.ok_or_else(|| {
        Error::Certificate("APNs certificate has no subject UID (topic)".into())
    })?;
    if !topic.starts_with("com.apple.mgmt.") {
        return Err(Error::Certificate(format!(
            "APNs topic {topic:?} does not start with com.apple.mgmt."
        )));
    }
    Ok(ApnsCertificateInfo {
        topic,
        not_before,
        not_after,
        fingerprint_sha256: leaf.fingerprint_sha256(),
    })
}
