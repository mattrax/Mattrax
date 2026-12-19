#![allow(clippy::unwrap_used)]
//! Engine tests use `FakePlatform` for Android capabilities and a small
//! local rustls HTTP server to exercise the real enrollment, mTLS sync,
//! renewal and unenroll exchanges.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use android_dm_declarations::{Declaration, DeclarationId, Manifest};
use android_dm_policy::{
    Conditions, ManagementMode, PolicyDocument, PolicyPayload, PolicyPlatform, SettingValue,
};
use android_dm_protocol::{
    CertificateId, Command, CommandAck, CommandId, CommandOutcome, ConfirmCertificateRequest,
    ConfirmCertificateResponse, DiscoveryDocument, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentSessionId, EnrollmentStartRequest,
    EnrollmentStartResponse, ManifestChange, RenewCertificateRequest, RenewCertificateResponse,
    SyncRequest, SyncResponse, UnenrollReportRequest, UnenrollResponse, UserUnenrollRequest,
};
use mttx_domain::{Sha256, TenantId, Timestamp};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PublicKeyData,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use crate::Engine;
use crate::crypto::{build_csr, cert_der_spki_pin, spki_pin};
use crate::model::{DeclarationStatusSnapshot, Intent, OsEvent, ProvisioningExtras, Snapshot};
use crate::platform::{
    DpmScope, FakePlatform, GoogleAdapterRequest, ManagementRole, PackageInstallRequest,
    PackageProvider, Platform,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_data_dir() -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "android-dm-engine-test-{}-{counter}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("create temp data dir");
    path
}

fn compile_declarations(
    policies: &[(&str, PolicyDocument)],
) -> (Manifest, BTreeMap<(DeclarationId, Sha256), Declaration>) {
    use android_dm_declarations::{PolicyId, compile_policy};
    let mut declarations = Vec::new();
    for (source, document) in policies {
        let validated = document.validate().expect("valid policy document");
        let id = PolicyId::parse(if source.starts_with("pol_") {
            *source
        } else {
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV"
        })
        .unwrap_or_else(|_| PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap());
        let compiled = compile_policy(id, *source, &validated);
        declarations.extend(compiled.declarations);
    }
    let manifest = Manifest::from_declarations(&declarations);
    let map = declarations
        .into_iter()
        .map(|declaration| {
            (
                (declaration.id().clone(), declaration.token().clone()),
                declaration,
            )
        })
        .collect();
    (manifest, map)
}

fn policy(settings: Value, conditions: Option<Value>) -> PolicyDocument {
    let mut settings_map = BTreeMap::new();
    if let Value::Object(map) = settings {
        for (key, value) in map {
            settings_map.insert(key, value);
        }
    }
    let conditions =
        conditions.map(|value| serde_json::from_value::<Conditions>(value).expect("conditions"));
    PolicyDocument {
        platform: PolicyPlatform::Android,
        id: Some("hello".into()),
        conditions,
        payload: PolicyPayload {
            settings: settings_map,
        },
    }
}

fn compile_single(
    settings: Value,
    conditions: Option<Value>,
) -> (Manifest, BTreeMap<(DeclarationId, Sha256), Declaration>) {
    compile_declarations(&[("mdm/policies/hello.yaml", policy(settings, conditions))])
}

// ---------------------------------------------------------------------------
// Local rustls server
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct RecordedRequest {
    #[allow(dead_code)]
    method: String,
    path: String,
    body: Vec<u8>,
    had_client_cert: bool,
}

#[derive(Clone)]
struct ServerPendingEnrollment {
    csr: rcgen::CertificateSigningRequestParams,
    request: EnrollmentStartRequest,
    code: String,
}

struct ServerState {
    origin: String,
    root_ca_pem: String,
    #[allow(dead_code)]
    root_ca_der: Vec<u8>,
    #[allow(dead_code)]
    root_ca_pin: String,
    issuer: Issuer<'static, KeyPair>,
    requests: Vec<RecordedRequest>,
    pending: BTreeMap<String, ServerPendingEnrollment>,
    next_session: u64,
    next_device: u64,
    next_certificate: u64,
    manifest: Option<Manifest>,
    declarations: BTreeMap<(DeclarationId, Sha256), Declaration>,
    commands: VecDeque<Command>,
    sync_requests: Vec<SyncRequest>,
    last_statuses: Option<Vec<android_dm_declarations::DeclarationStatus>>,
    request_status: bool,
    enrollment_issued_at: Option<Timestamp>,
    enrollment_expires_at: Option<Timestamp>,
    renew_status: Option<u16>,
    confirm_status: Option<u16>,
    sync_status: Option<u16>,
    discovery: Option<DiscoveryDocument>,
    sse_enabled: bool,
    unenroll_report_count: usize,
    unenroll_request_count: usize,
}

impl ServerState {
    fn issue_certificate(
        &mut self,
        csr: &rcgen::CertificateSigningRequestParams,
    ) -> Result<(String, String), String> {
        let mut params = csr.params.clone();
        params
            .extended_key_usages
            .push(ExtendedKeyUsagePurpose::ClientAuth);
        params.key_usages.push(KeyUsagePurpose::DigitalSignature);
        let leaf = params
            .signed_by(&csr.public_key, &self.issuer)
            .map_err(|error| error.to_string())?;
        let chain = format!("{}{}", leaf.pem(), self.root_ca_pem);
        Ok((leaf.pem(), chain))
    }

    fn next_certificate_id(&mut self) -> CertificateId {
        self.next_certificate += 1;
        CertificateId::new(format!("cert_{}", self.next_certificate))
    }
}

struct TestServer {
    origin: String,
    root_ca_pem: String,
    root_ca_pin: String,
    state: Arc<Mutex<ServerState>>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl TestServer {
    fn new() -> Self {
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "Mattrax Test Root");
        let ca_key = KeyPair::generate().expect("ca key");
        let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
        let root_ca_pem = ca_cert.pem();
        let root_ca_der = ca_cert.der().to_vec();
        let root_ca_pin = cert_der_spki_pin(&root_ca_der).expect("root pin");
        let issuer = Issuer::new(ca_params, ca_key);

        let mut server_params =
            CertificateParams::new(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
                .expect("server params");
        server_params
            .extended_key_usages
            .push(ExtendedKeyUsagePurpose::ServerAuth);
        server_params
            .key_usages
            .push(KeyUsagePurpose::DigitalSignature);
        let server_key = KeyPair::generate().expect("server key");
        let server_cert = server_params
            .signed_by(&server_key, &issuer)
            .expect("server cert");
        let server_chain = vec![
            server_cert.der().clone(),
            CertificateDer::from(root_ca_der.clone()),
        ];
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key.serialize_der()));

        let provider = Arc::new(crate::http::crypto_provider());
        let mut client_roots = RootCertStore::empty();
        client_roots
            .add(CertificateDer::from(root_ca_der.clone()))
            .expect("add client root");
        let client_verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(client_roots),
            Arc::clone(&provider),
        )
        .allow_unauthenticated()
        .build()
        .expect("client verifier");
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("protocol versions")
            .with_client_cert_verifier(client_verifier)
            .with_single_cert(server_chain, key_der)
            .expect("server config");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let port = listener.local_addr().expect("addr").port();
        let origin = format!("https://localhost:{port}");
        let state = Arc::new(Mutex::new(ServerState {
            origin: origin.clone(),
            root_ca_pem: root_ca_pem.clone(),
            root_ca_der: root_ca_der.clone(),
            root_ca_pin: root_ca_pin.clone(),
            issuer,
            requests: Vec::new(),
            pending: BTreeMap::new(),
            next_session: 0,
            next_device: 0,
            next_certificate: 0,
            manifest: None,
            declarations: BTreeMap::new(),
            commands: VecDeque::new(),
            sync_requests: Vec::new(),
            last_statuses: None,
            request_status: false,
            enrollment_issued_at: None,
            enrollment_expires_at: None,
            renew_status: None,
            confirm_status: None,
            sync_status: None,
            discovery: None,
            sse_enabled: false,
            unenroll_report_count: 0,
            unenroll_request_count: 0,
        }));
        let state_for_thread = Arc::clone(&state);
        let (shutdown, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("server runtime");
            runtime.block_on(async move {
                let listener = TcpListener::from_std(listener).expect("tokio listener");
                let acceptor = TlsAcceptor::from(Arc::new(config));
                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => break,
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else { continue };
                            let acceptor = acceptor.clone();
                            let state = Arc::clone(&state_for_thread);
                            tokio::spawn(async move {
                                let _ = handle_connection(acceptor, stream, state).await;
                            });
                        }
                    }
                }
            });
        });
        Self {
            origin,
            root_ca_pem,
            root_ca_pin,
            state,
            shutdown: Some(shutdown),
            thread: Some(thread),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.state.lock().expect("server state")
    }

    fn set_manifest(
        &self,
        manifest: Manifest,
        declarations: BTreeMap<(DeclarationId, Sha256), Declaration>,
    ) {
        let mut state = self.state();
        state.manifest = Some(manifest);
        state.declarations = declarations;
    }

    fn queue_command(&self, command: Command) {
        self.state().commands.push_back(command);
    }

    fn set_request_status(&self, value: bool) {
        self.state().request_status = value;
    }

    fn set_enrollment_times(&self, issued_at: Timestamp, expires_at: Timestamp) {
        let mut state = self.state();
        state.enrollment_issued_at = Some(issued_at);
        state.enrollment_expires_at = Some(expires_at);
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.state().requests.clone()
    }

    fn sync_requests(&self) -> Vec<SyncRequest> {
        self.state().sync_requests.clone()
    }

    fn token_uri(&self, token: &str, mode: ManagementMode) -> String {
        let mode = match mode {
            ManagementMode::DeviceOwner => "device_owner",
            ManagementMode::WorkProfile => "work_profile",
        };
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("v", "1")
            .append_pair("server", &self.origin)
            .append_pair("ca", &self.root_ca_pin)
            .append_pair("token", token)
            .append_pair("mode", mode);
        format!("mattrax://enroll?{}", serializer.finish())
    }
}

async fn handle_connection(
    acceptor: TlsAcceptor,
    stream: tokio::net::TcpStream,
    state: Arc<Mutex<ServerState>>,
) -> std::io::Result<()> {
    let mut tls: TlsStream<tokio::net::TcpStream> = match acceptor.accept(stream).await {
        Ok(stream) => stream,
        Err(_) => return Ok(()),
    };
    let had_client_cert = tls
        .get_ref()
        .1
        .peer_certificates()
        .is_some_and(|certs| !certs.is_empty());
    let mut buffer = Vec::new();
    let header_end = loop {
        if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break index;
        }
        let mut chunk = [0u8; 4096];
        let read = tls.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < content_length {
        let mut chunk = [0u8; 4096];
        let read = tls.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);
    let (path, query) = target
        .split_once('?')
        .map_or((target.as_str(), ""), |(path, query)| (path, query));
    enum ConnectionResponse {
        Json(u16, Vec<u8>),
        Raw(String),
    }
    let response = {
        let mut guard = state.lock().expect("server state");
        guard.requests.push(RecordedRequest {
            method: method.clone(),
            path: target.clone(),
            body: body.clone(),
            had_client_cert,
        });
        if method == "GET" && path == "/mdm/v1/events" && guard.sse_enabled && had_client_cert {
            let payload = "data: {\"id\":\"1\",\"reason\":\"desired_state_changed\",\"occurred_at\":\"2026-01-01T00:00:00Z\"}\n\n";
            ConnectionResponse::Raw(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{payload}\r\n0\r\n\r\n",
                payload.len()
            ))
        } else {
            let (status, body) = route(&mut guard, &method, path, query, &body, had_client_cert);
            ConnectionResponse::Json(status, body)
        }
    };
    let (status, response_body) = match response {
        ConnectionResponse::Raw(raw) => {
            tls.write_all(raw.as_bytes()).await?;
            tls.flush().await?;
            return Ok(());
        }
        ConnectionResponse::Json(status, body) => (status, body),
    };
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response_body.len()
    );
    tls.write_all(header.as_bytes()).await?;
    tls.write_all(&response_body).await?;
    tls.flush().await?;
    Ok(())
}

fn json_response<T: serde::Serialize>(status: u16, value: &T) -> (u16, Vec<u8>) {
    (
        status,
        serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
    )
}

fn route(
    state: &mut ServerState,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    had_client_cert: bool,
) -> (u16, Vec<u8>) {
    let protected = path == "/mdm/v1/sync"
        || path.starts_with("/mdm/v1/certificates/")
        || path.starts_with("/mdm/v1/unenroll/")
        || path == "/mdm/v1/events";
    if protected && !had_client_cert {
        return json_response(
            401,
            &serde_json::json!({"error": "client certificate required"}),
        );
    }
    if method == "GET" && path == "/.well-known/mattrax-android-enrollment" {
        if let Some(discovery) = &state.discovery {
            let expected = format!("domain={}", discovery.domain);
            if query == expected || query == format!("domain={}", discovery.domain) {
                return json_response(200, discovery);
            }
        }
        return json_response(404, &serde_json::json!({"error": "not found"}));
    }
    if method == "POST" && path == "/mdm/v1/enroll/sessions" {
        let Ok(request) = serde_json::from_slice::<EnrollmentStartRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid start"}));
        };
        let Ok(csr_der) = android_dm_protocol::pem_b64::decode(&request.csr_der_b64) else {
            return json_response(400, &serde_json::json!({"error": "invalid csr b64"}));
        };
        let csr_der = rustls::pki_types::CertificateSigningRequestDer::from(csr_der);
        let Ok(csr) = rcgen::CertificateSigningRequestParams::from_der(&csr_der) else {
            return json_response(400, &serde_json::json!({"error": "invalid csr"}));
        };
        // Verify the client's key pin matches the CSR public key.
        let csr_spki_pin = spki_pin(&csr.public_key.subject_public_key_info());
        if csr_spki_pin != request.csr_public_key_sha256 {
            return json_response(400, &serde_json::json!({"error": "csr pin mismatch"}));
        }
        state.next_session += 1;
        let session_id = format!("ens_{}", state.next_session);
        let code = format!("code_{}", state.next_session);
        let response = EnrollmentStartResponse {
            session_id: EnrollmentSessionId::new(session_id.clone()),
            state: request.state.clone(),
            expires_at: Timestamp::now().add_minutes(10),
            authorization_url: request
                .email
                .as_ref()
                .map(|_| format!("{}/authorize?session={session_id}", state.origin)),
            code: request.token.as_ref().map(|_| code.clone()),
        };
        state
            .pending
            .insert(session_id, ServerPendingEnrollment { csr, request, code });
        return json_response(200, &response);
    }
    if method == "POST"
        && let Some(rest) = path.strip_prefix("/mdm/v1/enroll/sessions/")
        && let Some(session_id) = rest.strip_suffix("/complete")
    {
        let Ok(request) = serde_json::from_slice::<EnrollmentCompleteRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid complete"}));
        };
        let Some(pending) = state.pending.get(session_id).cloned() else {
            return json_response(404, &serde_json::json!({"error": "unknown session"}));
        };
        if request.code != pending.code {
            return json_response(403, &serde_json::json!({"error": "bad code"}));
        }
        use sha2::{Digest, Sha256 as Sha256Digest};
        let challenge = android_dm_protocol::b64url::encode(&Sha256Digest::digest(
            request.pkce_verifier.as_bytes(),
        ));
        if challenge != pending.request.pkce_challenge {
            return json_response(403, &serde_json::json!({"error": "bad pkce"}));
        }
        let Ok((_leaf_pem, chain)) = state.issue_certificate(&pending.csr) else {
            return json_response(500, &serde_json::json!({"error": "issue failed"}));
        };
        state.next_device += 1;
        let tenant_id = TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id");
        let now = Timestamp::now();
        let certificate_id = state.next_certificate_id();
        let response = EnrollmentCompleteResponse {
            device_id: android_dm_protocol::DeviceId::new(format!("dev_{}", state.next_device)),
            tenant_id,
            mode: pending.request.mode,
            certificate_id,
            certificate_chain_pem: chain,
            root_ca_pem: state.root_ca_pem.clone(),
            server_url: state.origin.clone(),
            renewal_url: state.origin.clone(),
            issued_at: state.enrollment_issued_at.unwrap_or(now),
            expires_at: state.enrollment_expires_at.unwrap_or(now.add_days(90)),
        };
        return json_response(200, &response);
    }
    if method == "POST" && path == "/mdm/v1/sync" {
        if let Some(status) = state.sync_status {
            return json_response(
                status,
                &serde_json::json!({"error": "injected sync failure"}),
            );
        }
        let Ok(request) = serde_json::from_slice::<SyncRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid sync"}));
        };
        state.sync_requests.push(request.clone());
        if request.statuses.is_some() {
            state.last_statuses = request.statuses.clone();
        }
        let desired = state
            .manifest
            .clone()
            .unwrap_or_else(|| Manifest::new(Vec::new()));
        let manifest = if request.manifest_token.as_ref() == Some(&desired.token) {
            ManifestChange::Unchanged {
                token: desired.token.clone(),
            }
        } else {
            let declarations = desired
                .declarations
                .iter()
                .filter_map(|reference| {
                    state
                        .declarations
                        .get(&(reference.id.clone(), reference.token.clone()))
                        .cloned()
                })
                .collect();
            ManifestChange::Changed {
                manifest: desired,
                declarations,
            }
        };
        let commands: Vec<Command> = state.commands.drain(..).collect();
        let response = SyncResponse {
            server_time: Timestamp::now(),
            manifest,
            status_ack: request
                .status_token
                .clone()
                .unwrap_or_else(|| Sha256::from_bytes(b"no-status")),
            request_status: std::mem::take(&mut state.request_status),
            commands,
            full_resync: false,
        };
        return json_response(200, &response);
    }
    if method == "POST" && path == "/mdm/v1/certificates/renew" {
        if let Some(status) = state.renew_status {
            return json_response(status, &serde_json::json!({"error": "renew failed"}));
        }
        let Ok(request) = serde_json::from_slice::<RenewCertificateRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid renew"}));
        };
        let Ok(csr_der) = android_dm_protocol::pem_b64::decode(&request.csr_der_b64) else {
            return json_response(400, &serde_json::json!({"error": "bad csr"}));
        };
        let csr_der = rustls::pki_types::CertificateSigningRequestDer::from(csr_der);
        let Ok(csr) = rcgen::CertificateSigningRequestParams::from_der(&csr_der) else {
            return json_response(400, &serde_json::json!({"error": "invalid csr"}));
        };
        if spki_pin(&csr.public_key.subject_public_key_info()) != request.csr_public_key_sha256 {
            return json_response(400, &serde_json::json!({"error": "csr pin mismatch"}));
        }
        let Ok((_leaf, chain)) = state.issue_certificate(&csr) else {
            return json_response(500, &serde_json::json!({"error": "issue failed"}));
        };
        let now = Timestamp::now();
        let certificate_id = state.next_certificate_id();
        let response = RenewCertificateResponse {
            certificate_id,
            certificate_chain_pem: chain,
            issued_at: now,
            expires_at: now.add_days(90),
        };
        return json_response(200, &response);
    }
    if method == "POST" && path == "/mdm/v1/certificates/confirm" {
        if let Some(status) = state.confirm_status {
            return json_response(status, &serde_json::json!({"error": "confirm failed"}));
        }
        let Ok(request) = serde_json::from_slice::<ConfirmCertificateRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid confirm"}));
        };
        let response = ConfirmCertificateResponse {
            certificate_id: request.certificate_id,
            activated_at: Timestamp::now(),
        };
        return json_response(200, &response);
    }
    if method == "POST" && path == "/mdm/v1/unenroll/request" {
        let Ok(_request) = serde_json::from_slice::<UserUnenrollRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid request"}));
        };
        state.unenroll_request_count += 1;
        return json_response(
            200,
            &UnenrollResponse {
                state: "unenrolling".into(),
            },
        );
    }
    if method == "POST" && path == "/mdm/v1/unenroll/report" {
        let Ok(_request) = serde_json::from_slice::<UnenrollReportRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid report"}));
        };
        state.unenroll_report_count += 1;
        return json_response(
            200,
            &UnenrollResponse {
                state: "unenrolled".into(),
            },
        );
    }
    if method == "GET" && path == "/mdm/v1/events" {
        // Tests for the wake stream can opt into a minimal stream; by
        // default this exercises reconnect backoff without blocking cleanup.
        return json_response(404, &serde_json::json!({"error": "not found"}));
    }
    json_response(404, &serde_json::json!({"error": "not found"}))
}

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

fn enroll_with_token(
    server: &TestServer,
    platform: Arc<FakePlatform>,
    token: &str,
    mode: ManagementMode,
) -> Engine {
    let engine = Engine::new(temp_data_dir(), platform).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.token_uri(token, mode),
    });
    assert!(
        snapshot.enrolled,
        "enrollment failed: {:?}",
        snapshot.last_error
    );
    engine
}

fn declaration_state(snapshot: &Snapshot, id: &str) -> Option<DeclarationStatusSnapshot> {
    snapshot
        .declarations
        .iter()
        .find(|entry| entry.id == id)
        .cloned()
}

fn command_acks(server: &TestServer, id: &str) -> Vec<CommandAck> {
    server
        .sync_requests()
        .into_iter()
        .flat_map(|request| request.command_acks)
        .filter(|ack| ack.id == CommandId::new(id))
        .collect()
}

fn observe_received_ack_before_action(
    platform: &FakePlatform,
    server: &TestServer,
    id: CommandId,
    action: &'static str,
) -> Arc<AtomicBool> {
    let observed = Arc::new(AtomicBool::new(false));
    let observed_hook = Arc::clone(&observed);
    let server_state = Arc::clone(&server.state);
    let ack_id = id.clone();
    platform.set_device_action_hook(move |invoked| {
        if invoked != action {
            return;
        }
        let state = server_state.lock().expect("server state");
        let seen = state.requests.iter().any(|request| {
            request.path == "/mdm/v1/sync"
                && serde_json::from_slice::<SyncRequest>(&request.body)
                    .ok()
                    .is_some_and(|sync| {
                        sync.command_acks
                            .iter()
                            .any(|ack| ack.id == ack_id && ack.outcome == CommandOutcome::Received)
                    })
        });
        observed_hook.store(seen, Ordering::SeqCst);
    });
    observed
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn csr_signed_via_platform_callback_verifies() {
    use x509_parser::certification_request::X509CertificationRequest;
    use x509_parser::prelude::FromDer;

    let platform = Arc::new(FakePlatform::new());
    let generated = futures_executor::block_on(platform.keystore_generate("test-key", true))
        .expect("generate key");
    let csr_der = futures_executor::block_on(build_csr(
        platform.as_ref(),
        "test-key",
        &generated.public_key_spki,
    ))
    .expect("build csr");
    let (_, parsed) = X509CertificationRequest::from_der(&csr_der).expect("parse csr");
    parsed
        .verify_signature()
        .expect("CSR signature verifies under platform key");
    assert_eq!(
        parsed.certification_request_info.subject_pki.raw,
        generated.public_key_spki.as_slice()
    );
    // rcgen parses and verifies the same CSR.
    let csr_der = rustls::pki_types::CertificateSigningRequestDer::from(csr_der);
    rcgen::CertificateSigningRequestParams::from_der(&csr_der).expect("rcgen verifies CSR");
}

#[test]
fn token_enrollment_syncs_manifest_merges_policies_and_reports_status() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_declarations(&[
        (
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV",
            policy(
                serde_json::json!({
                    "cameraDisabled": false,
                    "passwords.minimumLength": 8,
                }),
                Some(serde_json::json!({"os_version": ">= 14"})),
            ),
        ),
        (
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW",
            policy(
                serde_json::json!({
                    "cameraDisabled": true,
                    "passwords.minimumLength": 12,
                    "statusBarDisabled": true,
                }),
                None,
            ),
        ),
    ]);
    server.set_manifest(manifest.clone(), declarations);

    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-1",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert_eq!(snapshot.device_id.as_deref(), Some("dev_1"));
    assert_eq!(snapshot.mode, Some(ManagementMode::DeviceOwner));
    assert_eq!(
        snapshot.certificate.as_ref().map(|c| c.backing.as_str()),
        Some("strongbox")
    );
    assert!(
        snapshot.last_error.is_none(),
        "unexpected error: {:?}",
        snapshot.last_error
    );

    // Both active configs merge to the most restrictive value.
    let applied = platform.applied_settings();
    assert_eq!(applied.get("cameraDisabled"), Some(&Value::Bool(true)));
    assert_eq!(
        applied.get("passwords.minimumLength"),
        Some(&Value::from(12))
    );
    assert_eq!(applied.get("statusBarDisabled"), Some(&Value::Bool(true)));
    assert_eq!(
        platform.applied_in_scope(DpmScope::Device, "cameraDisabled"),
        Some(Value::Bool(true))
    );

    // First sync reported the manifest token; status was computed locally.
    let first_sync = server
        .sync_requests()
        .into_iter()
        .next()
        .expect("first sync request");
    assert!(first_sync.manifest_token.is_none());
    assert!(first_sync.statuses.is_none());
    assert_eq!(platform.applied_settings().len(), 3);

    // The declaration statuses include applied configurations and active activations.
    let snapshot = engine.snapshot();
    let config_id = "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration";
    let active_config = snapshot
        .declarations
        .iter()
        .find(|entry| entry.id == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration")
        .expect("second configuration declaration");
    assert_eq!(active_config.state, "applied");
    assert!(
        snapshot
            .declarations
            .iter()
            .any(|entry| entry.id == config_id)
    );
    assert!(snapshot.desired.iter().any(|entry| entry.id
        == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration"
        && entry.state == "active"));

    // A second sync is unchanged and reports status only when the token changes.
    let before = server.sync_requests().len();
    let _ = engine.submit_intent(Intent::SyncNow);
    let after = server.sync_requests();
    assert_eq!(after.len(), before + 1, "expected one more sync");
    let second = after.last().unwrap();
    assert_eq!(second.manifest_token.as_ref(), Some(&manifest.token));
    assert!(second.status_token.is_some());
    // The first sync created a new status report; the second sync reports it.
    assert!(second.statuses.is_some());

    // A third sync reports statuses only if the server has asked in a response.
    server.set_request_status(true);
    let _ = engine.submit_intent(Intent::SyncNow);
    let third = server.sync_requests().pop().unwrap();
    assert!(third.statuses.is_none());
    let _ = engine.submit_intent(Intent::SyncNow);
    let fourth = server.sync_requests().pop().unwrap();
    assert!(fourth.statuses.is_some());

    // Manifest unchanged after server token matches: no new declarations are applied.
    // Scheduling intents are forwarded to Android.
    assert!(platform.scheduled().iter().any(|work| matches!(
        work,
        crate::platform::ScheduledWork::PeriodicSync {
            interval_minutes: 60
        }
    )));
    assert!(platform.scheduled().iter().any(|work| matches!(
        work,
        crate::platform::ScheduledWork::CertificateRenewal { .. }
    )));

    let apply_count = platform.apply_log().len();
    let _ = engine.submit_intent(Intent::SyncNow);
    assert_eq!(platform.apply_log().len(), apply_count);
    engine.stop().expect("stop");
}

#[test]
fn offline_fact_change_reconciles_activation_without_server() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(
        serde_json::json!({"cameraDisabled": true}),
        Some(serde_json::json!({"os_version": ">= 14"})),
    );
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-offline",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    let sync_count = server.requests().len();

    // Device downgrades to Android 13 while offline.
    let mut info = futures_executor::block_on(platform.device_info()).expect("device info");
    info.os_version = "13".to_owned();
    info.sdk_int = 33;
    platform.set_device_info(info.clone());
    platform.set_network_online(false);
    let snapshot = engine.on_event(OsEvent::ProfileChanged);
    assert!(
        snapshot
            .declarations
            .iter()
            .any(|entry| { entry.state == "inactive" || entry.state == "released" })
    );
    assert!(platform.applied_settings().is_empty());
    assert!(
        platform
            .release_log()
            .iter()
            .any(|(_, setting)| setting == "cameraDisabled")
    );
    // Offline evaluation did not contact the server.
    assert_eq!(server.requests().len(), sync_count);
    // Re-enabling network does not stop local evaluation either.
    platform.set_network_online(true);
    info.os_version = "14".to_owned();
    info.sdk_int = 34;
    platform.set_device_info(info);
    let _ = engine.on_event(OsEvent::ProfileChanged);
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    engine.stop().expect("stop");
}

#[test]
fn removing_policy_releases_unmanaged_settings() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-release",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);

    // New manifest without the setting.
    let (empty_manifest, empty_decls) = compile_single(serde_json::json!({}), None);
    server.set_manifest(empty_manifest, empty_decls);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert!(platform.applied_settings().is_empty());
    assert!(
        platform
            .release_log()
            .iter()
            .any(|(scope, setting)| *scope == DpmScope::Device && setting == "cameraDisabled")
    );
    engine.stop().expect("stop");
}

#[test]
fn unsupported_declaration_leaves_previous_state_intact() {
    let server = TestServer::new();
    let id = android_dm_declarations::PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
    let validated = PolicyDocument {
        platform: PolicyPlatform::Android,
        id: None,
        conditions: None,
        payload: PolicyPayload {
            settings: BTreeMap::from([("cameraDisabled".to_owned(), Value::Bool(true))]),
        },
    }
    .validate()
    .expect("valid");
    let compiled = android_dm_declarations::compile_policy(id.clone(), "p", &validated);
    let manifest = Manifest::from_declarations(&compiled.declarations);
    let declarations = compiled
        .declarations
        .iter()
        .map(|d| ((d.id().clone(), d.token().clone()), d.clone()))
        .collect();
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-unsupported",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );

    // Replace the configuration declaration with one containing an unknown setting.
    let config_id = DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration").unwrap();
    let activation_id = DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:activation").unwrap();
    let new_config = Declaration::configuration(
        config_id.clone(),
        BTreeMap::from([
            ("cameraDisabled".to_owned(), SettingValue::Bool(true)),
            ("launchMissiles".to_owned(), SettingValue::Bool(true)),
        ]),
    );
    let activation = Declaration::activation(activation_id, None, vec![config_id.clone()]);
    let new_manifest = Manifest::from_declarations(&[new_config.clone(), activation.clone()]);
    let new_decls = BTreeMap::from([
        (
            (new_config.id().clone(), new_config.token().clone()),
            new_config,
        ),
        (
            (activation.id().clone(), activation.token().clone()),
            activation,
        ),
    ]);
    server.set_manifest(new_manifest, new_decls);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "sync error: {:?}",
        snapshot.last_error
    );
    // Previous applied setting is intact and no unknown setting was sent to DPM.
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    assert!(!platform.applied_settings().contains_key("launchMissiles"));
    assert!(
        platform
            .apply_log()
            .iter()
            .all(|(_, setting, _)| setting != "launchMissiles")
    );
    assert!(platform.release_log().is_empty());
    let status = declaration_state(&snapshot, &config_id.to_string()).expect("config status");
    assert_eq!(status.state, "unsupported");
    assert!(
        status
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unknown_setting")
    );
    engine.stop().expect("stop");
}

#[test]
fn server_unenroll_acknowledges_releases_reports_and_deletes_key() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-unenroll",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);
    let keys_before = platform.key_aliases();
    assert_eq!(keys_before.len(), 1);

    server.queue_command(Command::Unenroll {
        id: CommandId::new("cmd-unenroll-1"),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled);
    assert!(platform.applied_settings().is_empty());
    assert!(platform.key_count() == 0);
    let operations = platform.operations();
    let release_pos = operations
        .iter()
        .position(|op| op.starts_with("release:"))
        .expect("release");
    let delete_pos = operations
        .iter()
        .position(|op| op.starts_with("key_delete:"))
        .expect("delete");
    assert!(
        release_pos < delete_pos,
        "release must happen before key deletion: {operations:?}"
    );

    let requests = server.requests();
    let ack_request = requests
        .iter()
        .find(|request| {
            request.path == "/mdm/v1/sync"
                && serde_json::from_slice::<SyncRequest>(&request.body)
                    .ok()
                    .is_some_and(|sync| {
                        sync.command_acks.iter().any(|ack| {
                            ack.id == CommandId::new("cmd-unenroll-1")
                                && ack.outcome == CommandOutcome::Received
                        })
                    })
        })
        .expect("command Received acknowledgement");
    assert!(ack_request.had_client_cert);
    assert!(
        requests
            .iter()
            .any(|request| request.path == "/mdm/v1/unenroll/report")
    );
    assert_eq!(server.state().unenroll_report_count, 1);
    engine.stop().expect("stop");
}

#[test]
fn server_sync_reapplies_settings_and_completes_with_statuses() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-sync-command",
        ManagementMode::DeviceOwner,
    );
    engine.submit_intent(Intent::SyncNow);
    let applies_before = platform.apply_log().len();

    let id = CommandId::new("cmd-sync-1");
    server.queue_command(Command::Sync { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert_eq!(
        platform.apply_log().len(),
        applies_before + 1,
        "sync must re-apply managed settings"
    );
    let ack_request = server
        .sync_requests()
        .into_iter()
        .find(|request| request.command_acks.iter().any(|ack| ack.id == id))
        .expect("sync acknowledgement");
    assert_eq!(ack_request.command_acks.len(), 1);
    assert_eq!(
        ack_request.command_acks[0].outcome,
        CommandOutcome::Completed
    );
    assert!(
        ack_request.statuses.is_some(),
        "sync completion must carry full statuses"
    );
    engine.stop().expect("stop");
}

#[test]
fn server_sync_is_completed_before_device_actions() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-sync-restart",
        ManagementMode::DeviceOwner,
    );
    let sync_id = CommandId::new("cmd-sync-2");
    let restart_id = CommandId::new("cmd-restart-2");
    server.queue_command(Command::Sync {
        id: sync_id.clone(),
    });
    server.queue_command(Command::Restart {
        id: restart_id.clone(),
    });
    engine.submit_intent(Intent::SyncNow);
    assert!(
        command_acks(&server, sync_id.as_str())
            .iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    assert!(platform.operations().contains(&"device_reboot".to_owned()));
    engine.stop().expect("stop");
}

#[test]
fn server_restart_acknowledges_before_reboot_and_completes() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-restart",
        ManagementMode::DeviceOwner,
    );
    let id = CommandId::new("cmd-restart-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "reboot");

    server.queue_command(Command::Restart { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert!(snapshot.enrolled);
    assert!(
        observed.load(Ordering::SeqCst),
        "Received ack must reach the server before reboot"
    );
    assert!(platform.operations().contains(&"device_reboot".to_owned()));
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    engine.stop().expect("stop");
}

#[test]
fn server_lock_acknowledges_before_lock_and_completes() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-lock",
        ManagementMode::DeviceOwner,
    );
    let id = CommandId::new("cmd-lock-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "lock");

    server.queue_command(Command::Lock { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert!(observed.load(Ordering::SeqCst));
    assert!(platform.operations().contains(&"device_lock".to_owned()));
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    engine.stop().expect("stop");
}

#[test]
fn work_profile_restart_is_unsupported_and_lock_works() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-work-profile-actions",
        ManagementMode::WorkProfile,
    );

    let restart_id = CommandId::new("cmd-wp-restart");
    server.queue_command(Command::Restart {
        id: restart_id.clone(),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert!(snapshot.enrolled);
    assert!(!platform.operations().iter().any(|op| op == "device_reboot"));
    let acks = command_acks(&server, restart_id.as_str());
    assert_eq!(acks.len(), 1);
    assert_eq!(acks[0].outcome, CommandOutcome::Unsupported);
    assert_eq!(
        acks[0].detail.as_deref(),
        Some("restart_requires_device_owner")
    );

    let lock_id = CommandId::new("cmd-wp-lock");
    server.queue_command(Command::Lock {
        id: lock_id.clone(),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert!(platform.operations().contains(&"device_lock".to_owned()));
    let acks = command_acks(&server, lock_id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    engine.stop().expect("stop");
}

#[test]
fn server_wipe_acknowledges_before_wipe_and_reports_unenroll() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-wipe",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);
    let id = CommandId::new("cmd-wipe-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "wipe");

    server.queue_command(Command::Wipe { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled);
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert!(
        observed.load(Ordering::SeqCst),
        "Received ack must reach the server before wipe"
    );
    assert_eq!(server.state().unenroll_report_count, 1);
    assert!(
        command_acks(&server, id.as_str())
            .iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    let operations = platform.operations();
    let wipe_pos = operations
        .iter()
        .position(|op| op == "device_wipe")
        .expect("wipe");
    let release_pos = operations
        .iter()
        .position(|op| op.starts_with("release:"))
        .expect("release");
    let delete_pos = operations
        .iter()
        .position(|op| op.starts_with("key_delete:"))
        .expect("delete");
    assert!(
        release_pos < wipe_pos,
        "release before wipe: {operations:?}"
    );
    assert!(delete_pos < wipe_pos, "delete before wipe: {operations:?}");
    engine.stop().expect("stop");
}

#[test]
fn work_profile_wipe_removes_profile_and_unenrolls() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-wp-wipe",
        ManagementMode::WorkProfile,
    );
    server.queue_command(Command::Wipe {
        id: CommandId::new("cmd-wp-wipe"),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled);
    assert!(platform.operations().contains(&"device_wipe".to_owned()));
    assert_eq!(server.state().unenroll_report_count, 1);
    engine.stop().expect("stop");
}

#[test]
fn device_action_failure_is_acknowledged_failed() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-action-failure",
        ManagementMode::DeviceOwner,
    );
    platform.fail_device_action("lock", "lock_rejected");
    let id = CommandId::new("cmd-lock-failure");
    server.queue_command(Command::Lock { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(snapshot.enrolled);
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    let failed = acks
        .iter()
        .find(|ack| ack.outcome == CommandOutcome::Failed)
        .expect("failed ack");
    assert_eq!(failed.detail.as_deref(), Some("lock_rejected"));
    engine.stop().expect("stop");
}

#[test]
fn user_unenroll_is_policy_controlled_and_notifies_before_key_delete() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-user-unenroll",
        ManagementMode::DeviceOwner,
    );

    // Allowed when no policy sets it.
    let snapshot = engine.snapshot();
    assert!(snapshot.user_unenroll_allowed);

    // Restrict user unenroll through a policy setting.
    let (manifest, declarations) = compile_single(
        serde_json::json!({
            "cameraDisabled": true,
            "management.userUnenrollDisabled": true,
        }),
        None,
    );
    server.set_manifest(manifest, declarations);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.user_unenroll_allowed);
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(snapshot.enrolled);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("user_unenroll_disabled")
    );
    assert_eq!(platform.applied_settings().len(), 1);
    assert_eq!(platform.key_count(), 1);
    assert_eq!(server.state().unenroll_request_count, 0);

    // Removing the setting restores the default, then unenroll notifies the server.
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(snapshot.user_unenroll_allowed);
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(!snapshot.enrolled);
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert_eq!(server.state().unenroll_request_count, 1);
    let requests = server.requests();
    let request = requests
        .iter()
        .find(|request| request.path == "/mdm/v1/unenroll/request")
        .expect("user unenroll notice");
    let parsed: UserUnenrollRequest = serde_json::from_slice(&request.body).expect("request json");
    assert_eq!(parsed.reason.as_deref(), Some("user"));
    let operations = platform.operations();
    let release_pos = operations
        .iter()
        .position(|op| op.starts_with("release:"))
        .expect("release");
    let delete_pos = operations
        .iter()
        .position(|op| op.starts_with("key_delete:"))
        .expect("delete");
    assert!(release_pos < delete_pos);
    engine.stop().expect("stop");
}

#[test]
fn certificate_renewal_confirms_with_pending_key_then_deletes_old_key() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let now = Timestamp::now();
    // Renewal is due at 2/3 of the certificate lifetime.
    server.set_enrollment_times(now.add_seconds(-70 * 86_400), now.add_days(20));
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-renew",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    let certificate = snapshot.certificate.expect("certificate");
    assert_eq!(certificate.alias, "dev-key-2", "renewed key becomes active");
    assert_eq!(platform.key_aliases(), vec!["dev-key-2".to_owned()]);
    let operations = platform.operations();
    let old_delete = operations
        .iter()
        .position(|op| op == "key_delete:dev-key-1")
        .expect("old key deleted");
    let new_generate = operations
        .iter()
        .position(|op| op == "key_generate:dev-key-2")
        .expect("new key generated");
    assert!(new_generate < old_delete);
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.path == "/mdm/v1/certificates/renew")
    );
    let confirm = requests
        .iter()
        .find(|request| request.path == "/mdm/v1/certificates/confirm")
        .expect("confirm request");
    assert!(confirm.had_client_cert);
    let confirm_body: ConfirmCertificateRequest =
        serde_json::from_slice(&confirm.body).expect("confirm body");
    assert_eq!(confirm_body.certificate_id.as_str(), "cert_2");
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    engine.stop().expect("stop");
}

#[test]
fn renewal_is_not_due_before_two_thirds_of_lifetime() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-not-due",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert_eq!(
        snapshot.certificate.map(|c| c.alias),
        Some("dev-key-1".to_owned())
    );
    assert_eq!(platform.key_aliases(), vec!["dev-key-1".to_owned()]);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.path != "/mdm/v1/certificates/renew")
    );
    engine.stop().expect("stop");
}

#[test]
fn provisioning_extras_enroll() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollProvisioning {
        extras: ProvisioningExtras {
            uri: None,
            server: Some(server.origin.clone()),
            token: Some("provision-token".into()),
            ca: Some(server.root_ca_pin.clone()),
            mode: Some(ManagementMode::DeviceOwner),
        },
    });
    assert!(snapshot.enrolled, "error: {:?}", snapshot.last_error);
    assert_eq!(platform.applied_settings().len(), 0);
    engine.stop().expect("stop");
}

#[test]
fn capability_failures_are_explicit() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    platform.remove_capability("play_services");
    platform.remove_capability("play_store");
    let (manifest, declarations) = compile_single(
        serde_json::json!({"management.playIntegrityEnabled": true}),
        None,
    );
    server.set_manifest(manifest, declarations);
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-capability",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    let status = snapshot
        .declarations
        .iter()
        .find(|entry| entry.id.ends_with(":management"))
        .expect("management declaration status");
    assert_eq!(status.state, "unsupported");
    assert_eq!(status.error.as_deref(), Some("play_services_missing"));
    assert!(platform.applied_settings().is_empty());

    // Google adapter is gated without Play Services.
    let result = engine.google_adapter(GoogleAdapterRequest::new("bind_enterprise"));
    assert!(!result.ok);
    assert_eq!(result.code.as_deref(), Some("play_services_missing"));
    assert!(
        !platform
            .operations()
            .iter()
            .any(|op| op.starts_with("google_adapter:"))
    );

    // Managed Google Play software fails explicitly without Play Services.
    let result = engine.install_package(PackageInstallRequest {
        package: "com.example.app".into(),
        provider: PackageProvider::ManagedGooglePlay,
        version: None,
        url: None,
        checksum: None,
    });
    assert!(!result.ok);
    assert_eq!(result.code.as_deref(), Some("play_services_missing"));

    // With Play Services but an unavailable tenant integration it does not
    // silently fall back either.
    platform.add_capability("play_services");
    platform.add_capability("play_store");
    let result = engine.google_adapter(GoogleAdapterRequest::new("bind_enterprise"));
    assert!(!result.ok);
    assert_eq!(
        result.code.as_deref(),
        Some("managed_google_play_unavailable")
    );
    let result = engine.install_package(PackageInstallRequest {
        package: "com.example.app".into(),
        provider: PackageProvider::ManagedGooglePlay,
        version: None,
        url: None,
        checksum: None,
    });
    assert!(!result.ok);
    assert_eq!(
        result.code.as_deref(),
        Some("managed_google_play_unavailable")
    );

    // Self-hosted APK works without Play Services.
    platform.remove_capability("play_services");
    platform.remove_capability("play_store");
    let result = engine.install_package(PackageInstallRequest {
        package: "com.example.app".into(),
        provider: PackageProvider::SelfHostedApk,
        version: None,
        url: Some("https://mdm.example/app.apk".into()),
        checksum: None,
    });
    assert!(result.ok);
    engine.stop().expect("stop");
}

#[test]
fn email_discovery_and_browser_callback_enroll() {
    let server = TestServer::new();
    let root_der = crate::crypto::certs_from_pem(&server.root_ca_pem)
        .expect("root der")
        .into_iter()
        .next()
        .expect("root cert");
    crate::http::add_test_public_root(root_der);
    let origin_url = url::Url::parse(&server.origin).expect("origin url");
    let host = origin_url.host_str().expect("host").to_owned();
    let port = origin_url.port().expect("port");
    let discovery = DiscoveryDocument {
        tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
        tenant_name: "Acme".into(),
        domain: "example.com".into(),
        server_url: server.origin.clone(),
        renewal_url: server.origin.clone(),
        root_ca_pem: server.root_ca_pem.clone(),
        root_ca_spki_sha256: server.root_ca_pin.clone(),
        supported_modes: vec![ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", server.origin),
    };
    server.state().discovery = Some(discovery);
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    platform.set_dns(
        "androidenrollment.example.com",
        vec![format!("{host}:{port}")],
    );
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollEmail {
        email: "alice@example.com".into(),
        mode: Some(ManagementMode::WorkProfile),
    });
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
    assert!(!snapshot.enrolled);
    assert_eq!(
        snapshot
            .discovery
            .as_ref()
            .map(|value| value.tenant_name.as_str()),
        Some("Acme")
    );
    let progress = snapshot
        .enrollment_in_progress
        .expect("enrollment progress");
    assert_eq!(progress.flow, "email");
    assert!(progress.authorization_url.is_some());

    let (session_id, _state_value, code) = {
        let state = server.state();
        let (session_id, pending) = state.pending.iter().next().expect("pending session");
        (
            session_id.clone(),
            pending.request.state.clone(),
            pending.code.clone(),
        )
    };
    // A mismatched state is discarded and shown as a failed enrollment.
    let bad_callback =
        format!("mattrax://enroll/callback?v=1&session={session_id}&state=wrong&code={code}");
    let failed = engine.submit_intent(Intent::EnrollCallback { uri: bad_callback });
    assert!(!failed.enrolled);
    assert_eq!(
        failed.last_error.as_deref(),
        Some("enrollment_state_mismatch"),
        "error: {:?}",
        failed.last_error
    );

    // Restart the email flow and complete with the real callback.
    let snapshot = engine.submit_intent(Intent::EnrollEmail {
        email: "alice@example.com".into(),
        mode: Some(ManagementMode::WorkProfile),
    });
    assert!(
        snapshot.enrollment_in_progress.is_some(),
        "error: {:?}",
        snapshot.last_error
    );
    let (session_id, state_value, code) = {
        let state = server.state();
        let (session_id, pending) = state.pending.iter().next_back().expect("pending session");
        (
            session_id.clone(),
            pending.request.state.clone(),
            pending.code.clone(),
        )
    };
    let callback = format!(
        "mattrax://enroll/callback?v=1&session={session_id}&state={state_value}&code={code}"
    );
    let snapshot = engine.submit_intent(Intent::EnrollCallback { uri: callback });
    assert!(snapshot.enrolled, "error: {:?}", snapshot.last_error);
    assert_eq!(snapshot.mode, Some(ManagementMode::WorkProfile));
    assert_eq!(snapshot.tenant_name.as_deref(), Some("Acme"));
    assert!(snapshot.discovery.is_some());
    assert_eq!(
        platform.applied_in_scope(DpmScope::Profile, "cameraDisabled"),
        None
    );
    engine.stop().expect("stop");
}

#[test]
fn email_discovery_failure_exposes_admin_detail() {
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine = Engine::new(temp_data_dir(), platform).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollEmail {
        email: "alice@missing.example".into(),
        mode: Some(ManagementMode::WorkProfile),
    });
    assert_eq!(snapshot.last_error.as_deref(), Some("discovery_not_found"));
    assert_eq!(
        snapshot.last_error_detail.as_deref(),
        Some("No DNS record was found for androidenrollment.missing.example.")
    );
    engine.stop().expect("stop");
}

#[test]
fn unsupported_predicate_does_not_apply_declaration() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(
        serde_json::json!({"cameraDisabled": true}),
        Some(serde_json::json!({"magic_fact": true})),
    );
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-predicate",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(platform.applied_settings().is_empty());
    assert!(platform.apply_log().is_empty());
    assert!(snapshot.declarations.iter().any(|entry| {
        entry.state == "unsupported" && entry.error.as_deref().unwrap_or("").contains("magic_fact")
    }));
    engine.stop().expect("stop");
}

#[test]
fn conflicting_settings_are_reported_not_applied() {
    let server = TestServer::new();
    let config_a = Declaration::configuration(
        DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration").unwrap(),
        BTreeMap::from([(
            "updates.freezePeriods".to_owned(),
            SettingValue::Json(serde_json::json!({"start": "01:00"})),
        )]),
    );
    let config_b = Declaration::configuration(
        DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration").unwrap(),
        BTreeMap::from([(
            "updates.freezePeriods".to_owned(),
            SettingValue::Json(serde_json::json!({"start": "02:00"})),
        )]),
    );
    let activation = Declaration::activation(
        DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAZ:activation").unwrap(),
        None,
        vec![config_a.id().clone(), config_b.id().clone()],
    );
    let declarations_list = vec![config_a, config_b, activation];
    let manifest = Manifest::from_declarations(&declarations_list);
    let declarations = declarations_list
        .into_iter()
        .map(|declaration| {
            (
                (declaration.id().clone(), declaration.token().clone()),
                declaration,
            )
        })
        .collect();
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-conflict",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(platform.applied_settings().is_empty());
    assert!(
        snapshot.declarations.iter().any(|entry| {
            entry.state == "failed" && entry.error.as_deref() == Some("conflicting-settings")
        }),
        "snapshot declarations: {:?}",
        snapshot.declarations
    );
    engine.stop().expect("stop");
}

#[test]
fn failed_confirmation_keeps_old_key_and_pending_certificate() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let now = Timestamp::now();
    server.set_enrollment_times(now.add_seconds(-70 * 86_400), now.add_days(20));
    server.state().confirm_status = Some(500);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_token(
        &server,
        Arc::clone(&platform),
        "token-confirm-fail",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert_eq!(snapshot.last_error.as_deref(), Some("http_500"));
    assert_eq!(
        snapshot.certificate.as_ref().map(|c| c.alias.as_str()),
        Some("dev-key-1")
    );
    let aliases = platform.key_aliases();
    assert!(aliases.contains(&"dev-key-1".to_owned()));
    assert!(aliases.contains(&"dev-key-2".to_owned()));
    assert!(
        !platform
            .operations()
            .iter()
            .any(|op| op == "key_delete:dev-key-1")
    );
    engine.stop().expect("stop");
}

#[test]
fn state_persists_across_engine_restart() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let dir = temp_data_dir();
    let engine =
        Engine::new(dir.clone(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.token_uri("token-persist", ManagementMode::DeviceOwner),
    });
    assert!(snapshot.enrolled);
    assert_eq!(platform.applied_settings().len(), 1);
    engine.stop().expect("stop");
    drop(engine);

    let restarted = Engine::new(dir, Arc::clone(&platform) as Arc<dyn Platform>).expect("restart");
    let snapshot = restarted.snapshot();
    assert!(snapshot.enrolled);
    assert_eq!(snapshot.device_id.as_deref(), Some("dev_1"));
    assert_eq!(
        snapshot.certificate.as_ref().map(|c| c.alias.as_str()),
        Some("dev-key-1")
    );
    assert!(!snapshot.declarations.is_empty());
    restarted.stop().expect("stop");
}

#[test]
fn sse_stream_syncs_on_connect_and_on_wake_event() {
    let server = TestServer::new();
    server.state().sse_enabled = true;
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    engine.start().expect("start");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.token_uri("token-sse", ManagementMode::DeviceOwner),
    });
    assert!(snapshot.enrolled, "error: {:?}", snapshot.last_error);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let requests = server.requests();
        let events = requests
            .iter()
            .filter(|request| request.path == "/mdm/v1/events")
            .count();
        let syncs = requests
            .iter()
            .filter(|request| request.path == "/mdm/v1/sync")
            .count();
        if events >= 1 && syncs >= 3 {
            break;
        }
        if std::time::Instant::now() > deadline {
            panic!("SSE did not connect and sync: events={events}, syncs={syncs}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop().expect("stop");
}

#[test]
fn wrong_ca_pin_refuses_enrollment() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let wrong_pin = "A".repeat(43);
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer
        .append_pair("v", "1")
        .append_pair("server", &server.origin)
        .append_pair("ca", &wrong_pin)
        .append_pair("token", "token-wrong-pin")
        .append_pair("mode", "device_owner");
    let uri = format!("mattrax://enroll?{}", serializer.finish());
    let snapshot = engine.submit_intent(Intent::EnrollUri { uri });
    assert!(!snapshot.enrolled);
    assert!(snapshot.last_error.is_some());
    assert_eq!(platform.key_count(), 0);
    assert!(
        server.requests().is_empty(),
        "TLS pin mismatch must fail before HTTP"
    );
    engine.stop().expect("stop");
}
