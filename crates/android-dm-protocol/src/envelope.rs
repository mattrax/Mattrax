//! Application-layer authenticated encryption and device proofs for Android
//! device management.
//!
//! Device requests are signed with the device's Android Keystore P-256 key and
//! encrypted to the server's static P-256 management key using a fresh
//! ephemeral P-256 key per request. Responses use the same ECDH shared secret
//! in the other direction.

use std::fmt;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit as _, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use p256::ecdh::EphemeralSecret;
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::elliptic_curve::Generate as _;
use p256::elliptic_curve::sec1::ToSec1Point as _;
use p256::pkcs8::{
    DecodePrivateKey as _, DecodePublicKey as _, EncodePrivateKey as _, EncodePublicKey as _,
};
use p256::{PublicKey, SecretKey};
use rand::CryptoRng;
use sha2::{Digest as _, Sha256};

use android_dm_policy::ManagementMode;
use mttx_domain::{TenantId, Timestamp};

use crate::{DeviceDescriptor, DeviceId, EncryptedRequest, EncryptedResponse, b64url, pem_b64};

pub const ENVELOPE_VERSION: u8 = 1;

const REQUEST_SIGNATURE_LABEL: &[u8] = b"mattrax-android-dm-v1 request signature";
const RESPONSE_AAD_LABEL: &[u8] = b"mattrax-android-dm-v1 response";
const REQUEST_KEY_INFO: &[u8] = b"mattrax-android-dm-v1 request key";
const RESPONSE_KEY_INFO: &[u8] = b"mattrax-android-dm-v1 response key";
const ENROLL_START_LABEL: &[u8] = b"mattrax-android-dm-v1 enroll start";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvelopeError(pub String);

impl EnvelopeError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EnvelopeError {}

fn field(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn labeled(label: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    field(&mut out, label);
    out
}

fn random_bytes<const N: usize>(rng: &mut impl CryptoRng) -> [u8; N] {
    let mut out = [0u8; N];
    rng.fill_bytes(&mut out);
    out
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Base64url SHA-256 pin of a SubjectPublicKeyInfo DER.
pub fn spki_pin(spki_der: &[u8]) -> String {
    b64url::encode(&sha256(spki_der))
}

/// Base64url SHA-256 pin of a base64 standard SPKI public key.
pub fn spki_pin_b64(spki_b64: &str) -> Result<String, EnvelopeError> {
    let (_, der) = decode_public_key_spki_b64(spki_b64)?;
    Ok(spki_pin(&der))
}

/// Validate and decode a base64 standard SPKI public key.
pub fn decode_public_key_spki_b64(encoded: &str) -> Result<(PublicKey, Vec<u8>), EnvelopeError> {
    let der = pem_b64::decode(encoded)
        .map_err(|error| EnvelopeError::new(format!("invalid public key encoding: {error}")))?;
    let key = PublicKey::from_public_key_der(&der)
        .map_err(|error| EnvelopeError::new(format!("invalid P-256 public key: {error}")))?;
    Ok((key, der))
}

/// Encode a P-256 public key as base64 standard SubjectPublicKeyInfo DER.
pub fn encode_public_key_spki_b64(key: &PublicKey) -> Result<String, EnvelopeError> {
    let der = key
        .to_public_key_der()
        .map_err(|error| EnvelopeError::new(format!("could not encode public key: {error}")))?;
    Ok(pem_b64::encode(der.as_bytes()))
}

/// Generate a server management key. Returns the key id, public SPKI base64
/// and PKCS#8 private key DER (in that order).
pub fn generate_server_key(
    rng: &mut impl CryptoRng,
    key_id: &str,
) -> Result<(String, String, Vec<u8>), EnvelopeError> {
    let secret = SecretKey::generate_from_rng(rng);
    let public = PublicKey::from(&secret);
    let public_b64 = encode_public_key_spki_b64(&public)?;
    let private_der = secret
        .to_pkcs8_der()
        .map_err(|error| EnvelopeError::new(format!("could not encode private key: {error}")))?
        .as_bytes()
        .to_vec();
    Ok((key_id.to_owned(), public_b64, private_der))
}

/// Decode a server management private key from PKCS#8 DER.
pub fn decode_server_private_key(der: &[u8]) -> Result<SecretKey, EnvelopeError> {
    SecretKey::from_pkcs8_der(der)
        .map_err(|error| EnvelopeError::new(format!("invalid server private key: {error}")))
}

/// Verify a DER-encoded ECDSA signature over `message` by a base64 SPKI key.
pub fn verify_signature(
    public_key_spki_b64: &str,
    message: &[u8],
    signature_der: &[u8],
) -> Result<(), EnvelopeError> {
    let (public, _) = decode_public_key_spki_b64(public_key_spki_b64)?;
    let verifying_key = VerifyingKey::from(&public);
    let signature = Signature::from_der(signature_der)
        .map_err(|error| EnvelopeError::new(format!("invalid signature: {error}")))?;
    verifying_key
        .verify(message, &signature)
        .map_err(|_| EnvelopeError::new("signature does not verify"))
}

/// Canonical metadata context for the request stored in `request`. The
/// ciphertext and signature are not part of the context.
pub fn request_context_for(method: &str, path: &str, request: &EncryptedRequest) -> Vec<u8> {
    let mut out = labeled(b"mattrax-android-dm-v1 request");
    field(&mut out, method.as_bytes());
    field(&mut out, path.as_bytes());
    field(&mut out, request.tenant_id.as_str().as_bytes());
    field(&mut out, request.device_id.as_str().as_bytes());
    field(&mut out, request.server_key_id.as_bytes());
    field(&mut out, request.ephemeral_public_key.as_bytes());
    field(&mut out, request.nonce.as_bytes());
    field(&mut out, &request.issued_at.unix_timestamp().to_le_bytes());
    field(&mut out, &request.sequence.to_le_bytes());
    out
}

/// Message signed by the device for a request: the context plus the hash of
/// the ciphertext.
pub fn request_signature_message(context: &[u8], ciphertext: &[u8]) -> Vec<u8> {
    let mut out = labeled(REQUEST_SIGNATURE_LABEL);
    out.extend_from_slice(context);
    out.extend_from_slice(&sha256(ciphertext));
    out
}

fn derive_request_keys(shared_secret: &[u8], context: &[u8]) -> ([u8; 32], [u8; 32]) {
    let context_hash = sha256(context);
    let hkdf = Hkdf::<Sha256>::new(Some(&context_hash), shared_secret);
    let mut request_key = [0u8; 32];
    let mut response_key = [0u8; 32];
    hkdf.expand(REQUEST_KEY_INFO, &mut request_key)
        .expect("32 byte HKDF output is valid");
    hkdf.expand(RESPONSE_KEY_INFO, &mut response_key)
        .expect("32 byte HKDF output is valid");
    (request_key, response_key)
}

fn seal(
    key: &[u8; 32],
    nonce: &[u8; 24],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<String, EnvelopeError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let ciphertext = cipher
        .encrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| EnvelopeError::new("could not encrypt payload"))?;
    Ok(pem_b64::encode(&ciphertext))
}

fn open(
    key: &[u8; 32],
    nonce: &str,
    aad: &[u8],
    ciphertext: &str,
) -> Result<Vec<u8>, EnvelopeError> {
    let nonce = pem_b64::decode(nonce)
        .map_err(|error| EnvelopeError::new(format!("invalid nonce encoding: {error}")))?;
    let nonce = XNonce::try_from(nonce.as_slice())
        .map_err(|_| EnvelopeError::new("nonce has the wrong length"))?;
    let ciphertext = pem_b64::decode(ciphertext)
        .map_err(|error| EnvelopeError::new(format!("invalid ciphertext encoding: {error}")))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: &ciphertext,
                aad,
            },
        )
        .map_err(|_| EnvelopeError::new("could not decrypt payload"))
}

/// A device-side prepared request. Sign `signature_message` with the device
/// Keystore key, base64 DER encode the signature, then place it in
/// `request.signature`.
pub struct PreparedDeviceRequest {
    pub request: EncryptedRequest,
    pub signature_message: Vec<u8>,
    pub response_key: [u8; 32],
    pub context_hash: [u8; 32],
}

/// Prepare an encrypted device request. The caller must sign
/// `signature_message` and set `request.signature`.
#[allow(clippy::too_many_arguments)]
pub fn prepare_device_request(
    rng: &mut impl CryptoRng,
    server_public_key_spki_b64: &str,
    tenant_id: &TenantId,
    device_id: &DeviceId,
    server_key_id: &str,
    method: &str,
    path: &str,
    issued_at: Timestamp,
    sequence: u64,
    plaintext: &[u8],
) -> Result<PreparedDeviceRequest, EnvelopeError> {
    let (server_public, _) = decode_public_key_spki_b64(server_public_key_spki_b64)?;
    let ephemeral = EphemeralSecret::generate_from_rng(rng);
    let ephemeral_public = ephemeral.public_key();
    let ephemeral_public_key = encode_public_key_spki_b64(&ephemeral_public)?;
    let nonce_bytes: [u8; 24] = random_bytes::<24>(rng);
    let nonce = pem_b64::encode(&nonce_bytes);
    let mut request = EncryptedRequest {
        v: ENVELOPE_VERSION,
        tenant_id: tenant_id.clone(),
        device_id: device_id.clone(),
        server_key_id: server_key_id.to_owned(),
        ephemeral_public_key,
        nonce,
        issued_at,
        sequence,
        ciphertext: String::new(),
        signature: String::new(),
    };
    let context = request_context_for(method, path, &request);
    let shared = ephemeral.diffie_hellman(&server_public);
    let (request_key, response_key) = derive_request_keys(shared.raw_secret_bytes(), &context);
    request.ciphertext = seal(&request_key, &nonce_bytes, &context, plaintext)?;
    let ciphertext_bytes = plaintext_ciphertext(&request)?;
    let signature_message = request_signature_message(&context, &ciphertext_bytes);
    Ok(PreparedDeviceRequest {
        request,
        signature_message,
        response_key,
        context_hash: sha256(&context),
    })
}

fn plaintext_ciphertext(request: &EncryptedRequest) -> Result<Vec<u8>, EnvelopeError> {
    pem_b64::decode(&request.ciphertext)
        .map_err(|error| EnvelopeError::new(format!("invalid ciphertext encoding: {error}")))
}

/// Attach a base64 DER signature produced by the device Keystore.
pub fn finish_device_request(prepared: &mut PreparedDeviceRequest, signature_der_b64: &str) {
    prepared.request.signature = signature_der_b64.to_owned();
}

/// Open and authenticate a device request on the server.
pub struct OpenedRequest {
    pub payload: Vec<u8>,
    pub response_key: [u8; 32],
    pub context_hash: [u8; 32],
}

pub fn open_device_request(
    server_secret: &SecretKey,
    device_public_key_spki_b64: &str,
    method: &str,
    path: &str,
    request: &EncryptedRequest,
) -> Result<OpenedRequest, EnvelopeError> {
    if request.v != ENVELOPE_VERSION {
        return Err(EnvelopeError::new("unsupported envelope version"));
    }
    let context = request_context_for(method, path, request);
    let ciphertext = plaintext_ciphertext(request)?;
    let signature = pem_b64::decode(&request.signature)
        .map_err(|error| EnvelopeError::new(format!("invalid signature encoding: {error}")))?;
    let signature_message = request_signature_message(&context, &ciphertext);
    verify_signature(device_public_key_spki_b64, &signature_message, &signature)?;

    let (ephemeral_public, _) = decode_public_key_spki_b64(&request.ephemeral_public_key)?;
    let shared = server_secret.diffie_hellman(&ephemeral_public);
    let (request_key, response_key) = derive_request_keys(shared.raw_secret_bytes(), &context);
    let payload = open(&request_key, &request.nonce, &context, &request.ciphertext)?;
    Ok(OpenedRequest {
        payload,
        response_key,
        context_hash: sha256(&context),
    })
}

fn response_aad(context_hash: &[u8; 32], nonce: &[u8; 24]) -> Vec<u8> {
    let mut out = labeled(RESPONSE_AAD_LABEL);
    out.extend_from_slice(context_hash);
    out.extend_from_slice(nonce);
    out
}

/// Encrypt a server response (or SSE frame) for a request.
pub fn seal_response(
    rng: &mut impl CryptoRng,
    response_key: &[u8; 32],
    context_hash: &[u8; 32],
    plaintext: &[u8],
) -> Result<EncryptedResponse, EnvelopeError> {
    let nonce = random_bytes::<24>(rng);
    let aad = response_aad(context_hash, &nonce);
    let ciphertext = seal(response_key, &nonce, &aad, plaintext)?;
    Ok(EncryptedResponse {
        v: ENVELOPE_VERSION,
        nonce: pem_b64::encode(&nonce),
        ciphertext,
    })
}

/// Decrypt a server response (or SSE frame) on the device.
pub fn open_response(
    response_key: &[u8; 32],
    context_hash: &[u8; 32],
    response: &EncryptedResponse,
) -> Result<Vec<u8>, EnvelopeError> {
    if response.v != ENVELOPE_VERSION {
        return Err(EnvelopeError::new("unsupported response version"));
    }
    let nonce = pem_b64::decode(&response.nonce)
        .map_err(|error| EnvelopeError::new(format!("invalid nonce encoding: {error}")))?;
    let nonce_bytes: [u8; 24] = nonce
        .as_slice()
        .try_into()
        .map_err(|_| EnvelopeError::new("nonce has the wrong length"))?;
    let aad = response_aad(context_hash, &nonce_bytes);
    open(response_key, &response.nonce, &aad, &response.ciphertext)
}

/// Canonical transcript signed by the device when starting enrollment.
pub fn enrollment_start_transcript(
    mode: ManagementMode,
    device_public_key_spki_b64: &str,
    device: &DeviceDescriptor,
    token: Option<&str>,
    email: Option<&str>,
) -> Vec<u8> {
    let mut out = labeled(ENROLL_START_LABEL);
    field(&mut out, mode.as_str().as_bytes());
    field(&mut out, device_public_key_spki_b64.as_bytes());
    field(&mut out, device.model.as_bytes());
    field(&mut out, device.os.as_bytes());
    field(&mut out, token.unwrap_or("").as_bytes());
    field(&mut out, email.unwrap_or("").as_bytes());
    out
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ProofHeader {
    alg: String,
    jwk: ProofKey,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ProofKey {
    kty: String,
    crv: String,
    x: String,
    y: String,
}

/// The JWS signing input of an enrollment proof: the base64url protected header,
/// which embeds the device public key as `jwk`, and the base64url payload, which
/// is the enrollment session ID. The device signs this with its key (ES256).
///
/// # Errors
///
/// Returns an error if the key is not a valid P-256 point.
pub fn enrollment_proof_signing_input(
    session_id: &str,
    device_key: &PublicKey,
) -> Result<String, EnvelopeError> {
    let point = device_key.to_sec1_point(false);
    let (Some(x), Some(y)) = (point.x(), point.y()) else {
        return Err(EnvelopeError::new("device key is the identity point"));
    };
    let header = ProofHeader {
        alg: "ES256".to_owned(),
        jwk: ProofKey {
            kty: "EC".to_owned(),
            crv: "P-256".to_owned(),
            x: b64url::encode(x.as_slice()),
            y: b64url::encode(y.as_slice()),
        },
    };
    let header = serde_json::to_vec(&header)
        .map_err(|error| EnvelopeError::new(format!("could not encode proof header: {error}")))?;
    Ok(format!(
        "{}.{}",
        b64url::encode(&header),
        b64url::encode(session_id.as_bytes())
    ))
}

/// Completes a signing input with the device's DER ECDSA signature over it,
/// giving the compact JWS that [`verify_enrollment_proof`] checks.
///
/// # Errors
///
/// Returns an error if the signature is not DER-encoded P-256 ECDSA.
pub fn assemble_enrollment_proof(
    signing_input: &str,
    signature_der: &[u8],
) -> Result<String, EnvelopeError> {
    let signature = Signature::from_der(signature_der)
        .map_err(|error| EnvelopeError::new(format!("invalid proof signature: {error}")))?;
    Ok(format!(
        "{signing_input}.{}",
        b64url::encode(signature.to_bytes().as_slice())
    ))
}

/// Verifies a compact enrollment proof for `session_id`. The key is taken from
/// the proof's own header and checked against the signature before anything
/// else is trusted. Returns that key as base64 SubjectPublicKeyInfo.
///
/// # Errors
///
/// Returns an error if the proof is malformed, is for another session, or its
/// signature does not verify with the key it carries.
pub fn verify_enrollment_proof(proof: &str, session_id: &str) -> Result<String, EnvelopeError> {
    let (signing_input, signature) = proof
        .rsplit_once('.')
        .ok_or_else(|| EnvelopeError::new("proof is not a compact JWS"))?;
    let (header, payload) = signing_input
        .split_once('.')
        .ok_or_else(|| EnvelopeError::new("proof is not a compact JWS"))?;
    let header: ProofHeader =
        serde_json::from_slice(&b64url::decode(header).map_err(EnvelopeError::new)?)
            .map_err(|error| EnvelopeError::new(format!("invalid proof header: {error}")))?;
    if header.alg != "ES256" || header.jwk.kty != "EC" || header.jwk.crv != "P-256" {
        return Err(EnvelopeError::new("proof must be ES256 with a P-256 key"));
    }
    let x = b64url::decode(&header.jwk.x).map_err(EnvelopeError::new)?;
    let y = b64url::decode(&header.jwk.y).map_err(EnvelopeError::new)?;
    if x.len() != 32 || y.len() != 32 {
        return Err(EnvelopeError::new("proof key is not a P-256 point"));
    }
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);
    let key = PublicKey::from_sec1_bytes(&sec1)
        .map_err(|_| EnvelopeError::new("proof key is not on the P-256 curve"))?;
    let payload = b64url::decode(payload).map_err(EnvelopeError::new)?;
    if payload != session_id.as_bytes() {
        return Err(EnvelopeError::new("proof is for another enrollment"));
    }
    let signature = Signature::from_slice(&b64url::decode(signature).map_err(EnvelopeError::new)?)
        .map_err(|error| EnvelopeError::new(format!("invalid proof signature: {error}")))?;
    VerifyingKey::from(&key)
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|error| EnvelopeError::new(format!("proof signature: {error}")))?;
    encode_public_key_spki_b64(&key)
}

/// Base64 encode a DER signature helper for callers.
pub fn encode_signature(signature_der: &[u8]) -> String {
    pem_b64::encode(signature_der)
}

#[cfg(test)]
mod tests {
    use mttx_domain::{EntropyRng, SystemEntropy};
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer as _;

    use super::*;

    fn test_rng() -> EntropyRng<'static> {
        EntropyRng::new(&SystemEntropy)
    }

    fn device_key() -> (SigningKey, String) {
        let key = SigningKey::generate_from_rng(&mut test_rng());
        let public = PublicKey::from(key.verifying_key());
        let spki = encode_public_key_spki_b64(&public).expect("spki");
        (key, spki)
    }

    fn sign(key: &SigningKey, message: &[u8]) -> String {
        let signature: Signature = key.sign(message);
        encode_signature(signature.to_der().as_bytes())
    }

    #[test]
    fn envelope_round_trip_and_tamper_checks() {
        let (server_id, server_public, server_private_der) =
            generate_server_key(&mut test_rng(), "mk_test").expect("server key");
        assert_eq!(server_id, "mk_test");
        let server_secret = decode_server_private_key(&server_private_der).expect("secret");
        let (device_signing, device_spki) = device_key();
        let tenant = TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant");
        let device = DeviceId::new("dev_1");

        let mut prepared = prepare_device_request(
            &mut test_rng(),
            &server_public,
            &tenant,
            &device,
            "mk_test",
            "POST",
            "/mdm/v1/sync",
            Timestamp::UNIX_EPOCH,
            7,
            b"{\"hello\":true}",
        )
        .expect("prepare");
        let signature = sign(&device_signing, &prepared.signature_message);
        finish_device_request(&mut prepared, &signature);
        let opened = open_device_request(
            &server_secret,
            &device_spki,
            "POST",
            "/mdm/v1/sync",
            &prepared.request,
        )
        .expect("open");
        assert_eq!(opened.payload, b"{\"hello\":true}");

        let response = seal_response(
            &mut test_rng(),
            &opened.response_key,
            &opened.context_hash,
            b"ok",
        )
        .expect("seal response");
        assert_eq!(
            open_response(&prepared.response_key, &prepared.context_hash, &response)
                .expect("open response"),
            b"ok"
        );

        let mut tampered = prepared.request.clone();
        tampered.ciphertext = pem_b64::encode(b"not the ciphertext");
        assert!(
            open_device_request(
                &server_secret,
                &device_spki,
                "POST",
                "/mdm/v1/sync",
                &tampered
            )
            .is_err()
        );
        assert!(
            open_device_request(
                &server_secret,
                &device_spki,
                "POST",
                "/mdm/v1/other",
                &prepared.request
            )
            .is_err()
        );
        let (other_key, _) = device_key();
        let mut other = prepare_device_request(
            &mut test_rng(),
            &server_public,
            &tenant,
            &device,
            "mk_test",
            "POST",
            "/mdm/v1/sync",
            Timestamp::UNIX_EPOCH,
            8,
            b"{}",
        )
        .expect("prepare other");
        let other_sig = sign(&other_key, &other.signature_message);
        finish_device_request(&mut other, &other_sig);
        assert!(
            open_device_request(
                &server_secret,
                &device_spki,
                "POST",
                "/mdm/v1/sync",
                &other.request
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod enrollment_proof_tests {
    use mttx_domain::{EntropyRng, SystemEntropy};
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer as _;

    use super::*;

    fn new_key() -> SigningKey {
        SigningKey::generate_from_rng(&mut EntropyRng::new(&SystemEntropy))
    }

    fn proof_for(key: &SigningKey, session_id: &str) -> String {
        let input =
            enrollment_proof_signing_input(session_id, &PublicKey::from(key.verifying_key()))
                .expect("signing input");
        let signature: Signature = key.sign(input.as_bytes());
        assemble_enrollment_proof(&input, signature.to_der().as_bytes()).expect("proof")
    }

    #[test]
    fn proof_verifies_only_for_its_session_and_key() {
        let key = new_key();
        let spki = encode_public_key_spki_b64(&PublicKey::from(key.verifying_key())).expect("spki");
        let proof = proof_for(&key, "ens_1");
        assert_eq!(
            verify_enrollment_proof(&proof, "ens_1").expect("verifies"),
            spki
        );
        assert!(verify_enrollment_proof(&proof, "ens_2").is_err());
    }

    #[test]
    fn signature_over_other_input_is_refused() {
        let key = new_key();
        let signed_input =
            enrollment_proof_signing_input("ens_1", &PublicKey::from(key.verifying_key()))
                .expect("signing input");
        let other_input =
            enrollment_proof_signing_input("ens_2", &PublicKey::from(key.verifying_key()))
                .expect("signing input");
        let signature: Signature = key.sign(signed_input.as_bytes());
        let forged =
            assemble_enrollment_proof(&other_input, signature.to_der().as_bytes()).expect("proof");
        assert!(verify_enrollment_proof(&forged, "ens_2").is_err());
    }
}
