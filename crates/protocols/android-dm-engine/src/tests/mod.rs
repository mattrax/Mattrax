#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests stamp fixtures with the wall clock, run a local server and write fixtures to a temporary directory"
)]
#![allow(clippy::unwrap_used)]

//! Engine tests use `FakePlatform` for Android capabilities and a small
//! local rustls HTTP server to exercise the real enrollment, encrypted sync and
//! unenroll exchanges.

use crate::model::{CommonSnapshot, DeclarationSnapshot, DeviceKeySnapshot, ManagedSnapshot};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use android_dm_declarations::{Declaration, DeclarationId, Manifest};
use android_dm_policy::{
    Conditions, ManagementMode, PolicyDocument, PolicyPayload, PolicyPlatform, SettingValue,
};
use android_dm_protocol::envelope;
use android_dm_protocol::{
    Command, CommandAck, CommandId, CommandOutcome, DiscoveryDocument, EncryptedRequest,
    EnrollmentCompleteRequest, EnrollmentCompleteResponse, EnrollmentSessionId,
    EnrollmentStartRequest, EnrollmentStartResponse, ManifestChange, SyncRequest, SyncResponse,
    UnenrollNotice, UnenrollResponse,
};
use mttx_domain::{DeviceState, Entropy, EntropyRng, Sha256, SystemEntropy, TenantId, Timestamp};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use crate::Engine;
use crate::model::{DeclarationStatusSnapshot, Intent, OsEvent, ProvisioningExtras, Snapshot};
use crate::platform::{
    DpmScope, FakePlatform, GoogleAdapterRequest, ManagementRole, PackageInstallRequest,
    PackageProvider, Platform,
};

fn test_rng() -> EntropyRng<'static> {
    EntropyRng::new(&SystemEntropy)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_data_dir() -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let mut salt = [0u8; 8];
    SystemEntropy.fill_bytes(&mut salt);
    let salt: String = salt.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = std::env::temp_dir().join(format!(
        "android-dm-engine-test-{}-{counter}-{salt}",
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

#[derive(Clone, Debug)]
struct RecordedRequest {
    #[allow(dead_code)]
    method: String,
    path: String,
    body: Vec<u8>,
    plaintext: Option<Vec<u8>>,
}

#[derive(Clone)]
struct ServerPendingEnrollment {
    request: EnrollmentStartRequest,
    user_code: String,
    confirmed: bool,
}

#[derive(Clone)]
struct RegisteredDevice {
    #[allow(dead_code)]
    tenant_id: TenantId,
    public_key_spki_b64: String,
    sequence: u64,
}

struct ServerState {
    origin: String,
    key_id: String,
    public_key_spki_b64: String,
    secret: p256::SecretKey,
    requests: Vec<RecordedRequest>,
    pending: BTreeMap<String, ServerPendingEnrollment>,
    devices: BTreeMap<String, RegisteredDevice>,
    next_session: u64,
    next_device: u64,
    manifest: Option<Manifest>,
    declarations: BTreeMap<(DeclarationId, Sha256), Declaration>,
    commands: VecDeque<Command>,
    sync_requests: Vec<SyncRequest>,
    last_statuses: Option<Vec<android_dm_declarations::DeclarationStatus>>,
    request_status: bool,
    sync_status: Option<u16>,
    discovery: Option<DiscoveryDocument>,
    enrollment_token: Option<String>,
    sse_enabled: bool,
    wake_at: Option<usize>,
    changed: Arc<Condvar>,
    unenroll_report_count: usize,
    unenroll_request_count: usize,
}

impl ServerState {
    fn synced_after_wake(&self) -> bool {
        self.wake_at.is_some_and(|wake| {
            self.requests[wake..]
                .iter()
                .any(|request| request.path == "/mdm/v1/sync")
        })
    }
}

struct TestServer {
    origin: String,
    key_id: String,
    public_key_spki_b64: String,
    key_pin: String,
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
        use p256::elliptic_curve::Generate as _;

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
        let root_ca_der = ca_cert.der().to_vec();
        let issuer = Issuer::new(ca_params, ca_key);
        crate::http::add_test_public_root(root_ca_der.clone());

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
        let server_chain = vec![server_cert.der().clone(), CertificateDer::from(root_ca_der)];
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key.serialize_der()));

        let provider = Arc::new(crate::http::crypto_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("protocol versions")
            .with_no_client_auth()
            .with_single_cert(server_chain, key_der)
            .expect("server config");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let port = listener.local_addr().expect("addr").port();
        let origin = format!("https://localhost:{port}");
        let key_id = "mk_test".to_owned();
        let secret = p256::SecretKey::generate();
        let public = p256::PublicKey::from(&secret);
        let public_key_spki_b64 = envelope::encode_public_key_spki_b64(&public).expect("spki");
        let key_pin = envelope::spki_pin_b64(&public_key_spki_b64).expect("pin");
        let state = Arc::new(Mutex::new(ServerState {
            origin: origin.clone(),
            key_id: key_id.clone(),
            public_key_spki_b64: public_key_spki_b64.clone(),
            secret,
            requests: Vec::new(),
            pending: BTreeMap::new(),
            devices: BTreeMap::new(),
            next_session: 0,
            next_device: 0,
            manifest: None,
            declarations: BTreeMap::new(),
            commands: VecDeque::new(),
            sync_requests: Vec::new(),
            last_statuses: None,
            request_status: false,
            sync_status: None,
            discovery: None,
            enrollment_token: None,
            sse_enabled: false,
            wake_at: None,
            changed: Arc::new(Condvar::new()),
            unenroll_report_count: 0,
            unenroll_request_count: 0,
        }));
        let state_for_thread = Arc::clone(&state);
        let (shutdown, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("server runtime");
            runtime.block_on(async move {
                let listener = TcpListener::from_std(listener).expect("tokio listener");
                let acceptor = TlsAcceptor::from(Arc::new(config));
                let accept_loop = tokio::spawn(async move {
                    loop {
                        let Ok((stream, _)) = listener.accept().await else {
                            continue;
                        };
                        let acceptor = acceptor.clone();
                        let state = Arc::clone(&state_for_thread);
                        tokio::spawn(async move {
                            let _ = handle_connection(acceptor, stream, state).await;
                        });
                    }
                });
                let _ = shutdown_rx.await;
                accept_loop.abort();
            });
        });
        Self {
            origin,
            key_id,
            public_key_spki_b64,
            key_pin,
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

    fn requests(&self) -> Vec<RecordedRequest> {
        self.state().requests.clone()
    }

    fn sync_requests(&self) -> Vec<SyncRequest> {
        self.state().sync_requests.clone()
    }

    /// Serves discovery for `token`, as a tenant enrolling in `modes`.
    fn enroll_by_url(&self, token: &str, modes: Vec<ManagementMode>) {
        let mut state = self.state();
        state.enrollment_token = Some(token.to_owned());
        state.discovery = Some(DiscoveryDocument {
            tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
            tenant_name: "Acme".into(),
            domain: None,
            server_url: self.origin.clone(),
            server_key_id: self.key_id.clone(),
            server_public_key_spki_b64: self.public_key_spki_b64.clone(),
            supported_modes: modes,
            enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", self.origin),
        });
    }

    /// The link the `/enroll/:token` page opens the app with.
    fn url_link(&self, token: &str, key: Option<&str>, mode: Option<&str>) -> String {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("v", "2")
            .append_pair("url", &format!("{}/enroll/{token}", self.origin));
        if let Some(key) = key {
            serializer.append_pair("key", key);
        }
        if let Some(mode) = mode {
            serializer.append_pair("mode", mode);
        }
        format!("mattrax://enroll?{}", serializer.finish())
    }

    fn start_requests(&self) -> Vec<EnrollmentStartRequest> {
        self.requests()
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/mdm/v1/enroll/sessions")
            .map(|request| serde_json::from_slice(&request.body).expect("start request"))
            .collect()
    }

    /// The link for `tenant` with this server's key pinned, in `mode`.
    fn enrollment_link(&self, tenant: &str, mode: ManagementMode) -> String {
        let mode = match mode {
            ManagementMode::DeviceOwner => "device_owner",
            ManagementMode::WorkProfile => "work_profile",
        };
        self.url_link(tenant, Some(&self.key_pin), Some(mode))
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
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_owned();
            if name == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            headers.insert(name, value);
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
            plaintext: None,
        });
        guard.changed.notify_all();
        if method == "GET" && path == "/mdm/v1/events" && guard.sse_enabled {
            match authenticate_request(
                &mut guard,
                &method,
                path,
                headers.get("x-mattrax-envelope").map(String::as_str),
                &[],
            ) {
                Ok((_plaintext, opened)) => {
                    let event = android_dm_protocol::WakeEvent {
                        id: "1".to_owned(),
                        reason: android_dm_protocol::WakeReason::DesiredStateChanged,
                        occurred_at: Timestamp::now(),
                    };
                    let plaintext = serde_json::to_vec(&event).unwrap_or_default();
                    let sealed = envelope::seal_response(
                        &mut test_rng(),
                        &opened.response_key,
                        &opened.context_hash,
                        &plaintext,
                    )
                    .expect("seal event");
                    let data = serde_json::to_string(&sealed).expect("json");
                    let payload = format!("event: wake\ndata: {data}\n\n");
                    guard.wake_at = Some(guard.requests.len());
                    ConnectionResponse::Raw(format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{payload}\r\n0\r\n\r\n",
                        payload.len()
                    ))
                }
                Err((status, body)) => ConnectionResponse::Json(status, body),
            }
        } else {
            let (status, body) = route(&mut guard, &method, path, query, &headers, &body);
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

fn authenticate_request(
    state: &mut ServerState,
    method: &str,
    path: &str,
    header: Option<&str>,
    body: &[u8],
) -> Result<(Vec<u8>, envelope::OpenedRequest), (u16, Vec<u8>)> {
    let request: EncryptedRequest = if method == "GET" {
        let Some(header) = header else {
            return Err(json_response(
                401,
                &serde_json::json!({"code": "envelope-required", "error": "envelope required"}),
            ));
        };
        let Ok(bytes) = android_dm_protocol::pem_b64::decode(header) else {
            return Err(json_response(
                400,
                &serde_json::json!({"code": "invalid-envelope"}),
            ));
        };
        let Ok(request) = serde_json::from_slice(&bytes) else {
            return Err(json_response(
                400,
                &serde_json::json!({"code": "invalid-envelope"}),
            ));
        };
        request
    } else {
        let Ok(request) = serde_json::from_slice::<EncryptedRequest>(body) else {
            return Err(json_response(
                400,
                &serde_json::json!({"code": "invalid-request"}),
            ));
        };
        request
    };
    let Some(device) = state.devices.get_mut(request.device_id.as_str()) else {
        return Err(json_response(
            403,
            &serde_json::json!({"code": "device-not-found"}),
        ));
    };
    let opened = match envelope::open_device_request(
        &state.secret,
        &device.public_key_spki_b64,
        method,
        path,
        &request,
    ) {
        Ok(opened) => opened,
        Err(error) => {
            return Err(json_response(
                401,
                &serde_json::json!({"code": "invalid-envelope", "error": error.to_string()}),
            ));
        }
    };
    if request.sequence <= device.sequence {
        return Err(json_response(
            409,
            &serde_json::json!({"code": "replayed-request"}),
        ));
    }
    device.sequence = request.sequence;
    Ok((opened.payload.clone(), opened))
}

fn route(
    state: &mut ServerState,
    method: &str,
    path: &str,
    query: &str,
    _headers: &BTreeMap<String, String>,
    body: &[u8],
) -> (u16, Vec<u8>) {
    if method == "GET" && path == "/.well-known/mattrax-android-enrollment" {
        if let Some(discovery) = &state.discovery {
            let by_domain = discovery
                .domain
                .as_ref()
                .map(|domain| format!("domain={domain}"));
            let by_token = state
                .enrollment_token
                .as_ref()
                .map(|token| format!("token={token}"));
            if by_domain.as_deref() == Some(query) || by_token.as_deref() == Some(query) {
                return json_response(200, discovery);
            }
        }
        return json_response(404, &serde_json::json!({"error": "not found"}));
    }
    if method == "POST" && path == "/mdm/v1/enroll/sessions" {
        let Ok(request) = serde_json::from_slice::<EnrollmentStartRequest>(body) else {
            return json_response(400, &serde_json::json!({"error": "invalid start"}));
        };
        if envelope::decode_public_key_spki_b64(&request.device_public_key_spki_b64).is_err() {
            return json_response(400, &serde_json::json!({"code": "invalid-device-key"}));
        }
        let transcript = envelope::enrollment_start_transcript(
            request.mode,
            &request.device_public_key_spki_b64,
            &request.device,
            request.tenant.as_ref(),
            request.email.as_ref().map(|email| email.as_str()),
        );
        let Ok(proof) = android_dm_protocol::pem_b64::decode(&request.proof) else {
            return json_response(400, &serde_json::json!({"code": "invalid-proof"}));
        };
        if envelope::verify_signature(&request.device_public_key_spki_b64, &transcript, &proof)
            .is_err()
        {
            return json_response(400, &serde_json::json!({"code": "invalid-proof"}));
        }
        state.next_session += 1;
        let session_id = EnrollmentSessionId::from_label(&format!("ens_{}", state.next_session));
        let user_code = format!("CODE-{}", state.next_session);
        let response = EnrollmentStartResponse {
            session_id: session_id.clone(),
            tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
            user_code: user_code.clone(),
            authorization_url: format!("{}/handoff/{session_id}", state.origin),
            expires_at: Timestamp::now().add_minutes(10),
            server_key_id: state.key_id.clone(),
            server_public_key_spki_b64: state.public_key_spki_b64.clone(),
        };
        state.pending.insert(
            session_id.to_string(),
            ServerPendingEnrollment {
                request,
                user_code,
                confirmed: false,
            },
        );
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
        if !pending.confirmed {
            return json_response(409, &serde_json::json!({"code": "handoff-pending"}));
        }
        let Ok(device_key) = envelope::verify_enrollment_proof(&request.proof, session_id) else {
            return json_response(400, &serde_json::json!({"code": "invalid-proof"}));
        };
        if device_key != pending.request.device_public_key_spki_b64 {
            return json_response(403, &serde_json::json!({"code": "wrong-key"}));
        }
        state.next_device += 1;
        let device_id =
            android_dm_protocol::DeviceId::from_label(&format!("dev_{}", state.next_device));
        let tenant_id = TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id");
        let now = Timestamp::now();
        state.devices.insert(
            device_id.as_str().to_owned(),
            RegisteredDevice {
                tenant_id: tenant_id.clone(),
                public_key_spki_b64: pending.request.device_public_key_spki_b64.clone(),
                sequence: 0,
            },
        );
        let response = EnrollmentCompleteResponse {
            device_id,
            tenant_id,
            mode: pending.request.mode,
            server_url: state.origin.clone(),
            server_key_id: state.key_id.clone(),
            server_public_key_spki_b64: state.public_key_spki_b64.clone(),
            enrolled_at: now,
        };
        return json_response(200, &response);
    }
    if method == "GET" && path == "/mdm/v1/events" {
        return json_response(404, &serde_json::json!({"error": "not found"}));
    }
    if method != "POST" || !path.starts_with("/mdm/v1/") {
        return json_response(404, &serde_json::json!({"error": "not found"}));
    }
    let (plaintext, opened) = match authenticate_request(state, method, path, None, body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Some(recorded) = state.requests.last_mut() {
        recorded.plaintext = Some(plaintext.clone());
    }
    let (status, plain_response) = route_authenticated(state, path, &plaintext);
    match envelope::seal_response(
        &mut test_rng(),
        &opened.response_key,
        &opened.context_hash,
        &plain_response,
    ) {
        Ok(sealed) => json_response(status, &sealed),
        Err(_) => json_response(500, &serde_json::json!({"code": "seal-failed"})),
    }
}

fn route_authenticated(state: &mut ServerState, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
    if path == "/mdm/v1/sync" {
        if let Some(status) = state.sync_status {
            return json_response(
                status,
                &serde_json::json!({"error": "injected sync failure"}),
            );
        }
        let Ok(request) = serde_json::from_slice::<SyncRequest>(body) else {
            return json_response(400, &serde_json::json!({"code": "invalid-request"}));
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
    if path == "/mdm/v1/unenroll/request" {
        let Ok(_request) = serde_json::from_slice::<UnenrollNotice>(body) else {
            return json_response(400, &serde_json::json!({"code": "invalid-request"}));
        };
        state.unenroll_request_count += 1;
        return json_response(
            200,
            &UnenrollResponse {
                state: DeviceState::Unenrolling,
            },
        );
    }
    if path == "/mdm/v1/unenroll/report" {
        let Ok(_request) = serde_json::from_slice::<UnenrollNotice>(body) else {
            return json_response(400, &serde_json::json!({"code": "invalid-request"}));
        };
        state.unenroll_report_count += 1;
        return json_response(
            200,
            &UnenrollResponse {
                state: DeviceState::Unenrolled,
            },
        );
    }
    json_response(404, &serde_json::json!({"error": "not found"}))
}

fn enroll_with_url(
    server: &TestServer,
    platform: Arc<FakePlatform>,
    token: &str,
    mode: ManagementMode,
) -> Engine {
    server.enroll_by_url(token, vec![mode]);
    let engine = Engine::new(temp_data_dir(), platform).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(token, mode),
    });
    let session_id = awaiting_session(&snapshot);
    confirm_pending(server, &session_id);
    let snapshot = engine.submit_intent(Intent::EnrollCallback {
        uri: format!("mattrax://enroll/callback?id={session_id}"),
    });
    assert!(
        snapshot.enrolled(),
        "enrollment failed: {:?}",
        snapshot.last_error()
    );
    engine
}

/// The session the device is waiting on, read from the handoff URL the
/// snapshot shows.
fn awaiting_session(snapshot: &Snapshot) -> String {
    let Snapshot::Enrolling { progress, .. } = snapshot else {
        panic!("expected an enrollment awaiting handoff, got {snapshot:?}");
    };
    assert_eq!(progress.step, "awaiting_handoff");
    assert!(progress.user_code.is_some(), "the user code is shown");
    progress
        .authorization_url
        .as_deref()
        .and_then(|url| url.rsplit('/').next())
        .expect("session in the handoff URL")
        .to_owned()
}

/// Approves the enrollment the snapshot is waiting on, then delivers the
/// browser callback.
fn complete_handoff(server: &TestServer, engine: &Engine, snapshot: &Snapshot) -> Snapshot {
    let session_id = awaiting_session(snapshot);
    confirm_pending(server, &session_id);
    engine.submit_intent(Intent::EnrollCallback {
        uri: format!("mattrax://enroll/callback?id={session_id}"),
    })
}

/// Stands in for the person confirming the enrollment in the browser.
fn confirm_pending(server: &TestServer, session_id: &str) {
    server
        .state()
        .pending
        .get_mut(session_id)
        .expect("pending session")
        .confirmed = true;
}

impl Snapshot {
    fn enrolled(&self) -> bool {
        matches!(self, Self::Enrolled { .. })
    }

    fn managed(&self) -> Option<&ManagedSnapshot> {
        match self {
            Self::Enrolled { managed, .. } | Self::Unenrolling { managed, .. } => Some(managed),
            _ => None,
        }
    }

    fn common(&self) -> &CommonSnapshot {
        match self {
            Self::Unenrolled { common }
            | Self::Enrolling { common, .. }
            | Self::Enrolled { common, .. }
            | Self::Unenrolling { common, .. }
            | Self::Wiped { common } => common,
        }
    }

    fn last_error(&self) -> Option<String> {
        self.common().last_error.clone()
    }

    fn last_error_detail(&self) -> Option<String> {
        self.common().last_error_detail.clone()
    }

    fn device_id(&self) -> Option<String> {
        self.managed().map(|managed| managed.device_id.clone())
    }

    fn tenant_name(&self) -> Option<String> {
        self.managed()
            .and_then(|managed| managed.tenant_name.clone())
    }

    fn mode(&self) -> Option<ManagementMode> {
        self.managed().map(|managed| managed.mode)
    }

    fn user_unenroll_allowed(&self) -> bool {
        self.managed()
            .is_none_or(|managed| managed.user_unenroll_allowed)
    }

    fn desired(&self) -> Vec<DeclarationSnapshot> {
        self.managed()
            .map(|managed| managed.desired.clone())
            .unwrap_or_default()
    }

    fn declarations(&self) -> Vec<DeclarationStatusSnapshot> {
        self.managed()
            .map(|managed| managed.declarations.clone())
            .unwrap_or_default()
    }

    fn device_key(&self) -> Option<DeviceKeySnapshot> {
        self.managed().map(|managed| managed.device_key.clone())
    }
}

fn declaration_state(snapshot: &Snapshot, id: &str) -> Option<DeclarationStatusSnapshot> {
    snapshot
        .declarations()
        .iter()
        .find(|entry| entry.id == id)
        .cloned()
}

fn command_acks(server: &TestServer, id: &str) -> Vec<CommandAck> {
    server
        .sync_requests()
        .into_iter()
        .flat_map(|request| request.command_acks)
        .filter(|ack| ack.id.as_str() == id)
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
                && serde_json::from_slice::<SyncRequest>(
                    request.plaintext.as_deref().unwrap_or(&request.body),
                )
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

mod enroll;
mod manifest;
mod sse;
mod sync;
