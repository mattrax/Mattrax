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
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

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
use mttx_domain::{DeviceState, EntropyRng, Sha256, SystemEntropy, TenantId, Timestamp};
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
    approved: bool,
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
    unenroll_report_count: usize,
    unenroll_request_count: usize,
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
            authorization_url: format!("{}/approvals/{session_id}", state.origin),
            expires_at: Timestamp::now().add_minutes(10),
            server_key_id: state.key_id.clone(),
            server_public_key_spki_b64: state.public_key_spki_b64.clone(),
        };
        state.pending.insert(
            session_id.to_string(),
            ServerPendingEnrollment {
                request,
                user_code,
                approved: false,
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
        if !pending.approved {
            return json_response(409, &serde_json::json!({"code": "approval-pending"}));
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
    approve_pending(server, &session_id);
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

/// The session the device is waiting on, read from the approval URL the
/// snapshot shows.
fn awaiting_session(snapshot: &Snapshot) -> String {
    let Snapshot::Enrolling { progress, .. } = snapshot else {
        panic!("expected an enrollment awaiting approval, got {snapshot:?}");
    };
    assert_eq!(progress.step, "awaiting_approval");
    assert!(progress.user_code.is_some(), "the user code is shown");
    progress
        .authorization_url
        .as_deref()
        .and_then(|url| url.rsplit('/').next())
        .expect("session in the approval URL")
        .to_owned()
}

/// Approves the enrollment the snapshot is waiting on, then delivers the
/// browser callback.
fn complete_approval(server: &TestServer, engine: &Engine, snapshot: &Snapshot) -> Snapshot {
    let session_id = awaiting_session(snapshot);
    approve_pending(server, &session_id);
    engine.submit_intent(Intent::EnrollCallback {
        uri: format!("mattrax://enroll/callback?id={session_id}"),
    })
}

/// Stands in for the person approving the enrollment in the browser.
fn approve_pending(server: &TestServer, session_id: &str) {
    server
        .state()
        .pending
        .get_mut(session_id)
        .expect("pending session")
        .approved = true;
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J00000000000000000000008",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert_eq!(
        snapshot.device_id().as_deref(),
        Some(android_dm_protocol::DeviceId::from_label("dev_1").as_str())
    );
    assert_eq!(snapshot.mode(), Some(ManagementMode::DeviceOwner));
    assert_eq!(
        snapshot.device_key().as_ref().map(|c| c.backing.as_str()),
        Some("strongbox")
    );
    assert!(
        snapshot.last_error().is_none(),
        "unexpected error: {:?}",
        snapshot.last_error()
    );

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

    let first_sync = server
        .sync_requests()
        .into_iter()
        .next()
        .expect("first sync request");
    assert!(first_sync.manifest_token.is_none());
    assert!(first_sync.statuses.is_none());
    assert_eq!(platform.applied_settings().len(), 3);

    let snapshot = engine.snapshot();
    let config_id = "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration";
    let declarations_list = snapshot.declarations();
    let active_config = declarations_list
        .iter()
        .find(|entry| entry.id == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration")
        .expect("second configuration declaration");
    assert_eq!(active_config.state, "applied");
    assert!(
        snapshot
            .declarations()
            .iter()
            .any(|entry| entry.id == config_id)
    );
    assert!(snapshot.desired().iter().any(|entry| entry.id
        == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration"
        && entry.state == "active"));

    let before = server.sync_requests().len();
    let _ = engine.submit_intent(Intent::SyncNow);
    let after = server.sync_requests();
    assert_eq!(after.len(), before + 1, "expected one more sync");
    let second = after.last().unwrap();
    assert_eq!(second.manifest_token.as_ref(), Some(&manifest.token));
    assert!(second.status_token.is_some());
    assert!(second.statuses.is_some());

    server.set_request_status(true);
    let _ = engine.submit_intent(Intent::SyncNow);
    let third = server.sync_requests().pop().unwrap();
    assert!(third.statuses.is_none());
    let _ = engine.submit_intent(Intent::SyncNow);
    let fourth = server.sync_requests().pop().unwrap();
    assert!(fourth.statuses.is_some());

    assert!(platform.scheduled().iter().any(|work| matches!(
        work,
        crate::platform::ScheduledWork::PeriodicSync {
            interval_minutes: 60
        }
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000E",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    let sync_count = server.requests().len();

    let mut info = futures_executor::block_on(platform.device_info()).expect("device info");
    info.os_version = "13".to_owned();
    info.sdk_int = 33;
    platform.set_device_info(info.clone());
    platform.set_network_online(false);
    let snapshot = engine.on_event(OsEvent::ProfileChanged);
    assert!(
        snapshot
            .declarations()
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
    assert_eq!(server.requests().len(), sync_count);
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000H",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);

    let (empty_manifest, empty_decls) = compile_single(serde_json::json!({}), None);
    server.set_manifest(empty_manifest, empty_decls);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000Q",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );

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
        snapshot.last_error().is_none(),
        "sync error: {:?}",
        snapshot.last_error()
    );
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000P",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);
    let keys_before = platform.key_aliases();
    assert_eq!(keys_before.len(), 1);

    server.queue_command(Command::Unenroll {
        id: CommandId::from_label("cmd-unenroll-1"),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled());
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
    let _ack_request = requests
        .iter()
        .find(|request| {
            request.path == "/mdm/v1/sync"
                && serde_json::from_slice::<SyncRequest>(
                    request.plaintext.as_deref().unwrap_or(&request.body),
                )
                .ok()
                .is_some_and(|sync| {
                    sync.command_acks.iter().any(|ack| {
                        ack.id == CommandId::from_label("cmd-unenroll-1")
                            && ack.outcome == CommandOutcome::Received
                    })
                })
        })
        .expect("command Received acknowledgement");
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000M",
        ManagementMode::DeviceOwner,
    );
    engine.submit_intent(Intent::SyncNow);
    let applies_before = platform.apply_log().len();

    let id = CommandId::from_label("cmd-sync-1");
    server.queue_command(Command::Sync { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000N",
        ManagementMode::DeviceOwner,
    );
    let sync_id = CommandId::from_label("cmd-sync-2");
    let restart_id = CommandId::from_label("cmd-restart-2");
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000J",
        ManagementMode::DeviceOwner,
    );
    let id = CommandId::from_label("cmd-restart-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "reboot");

    server.queue_command(Command::Restart { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(snapshot.enrolled());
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000D",
        ManagementMode::DeviceOwner,
    );
    let id = CommandId::from_label("cmd-lock-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "lock");

    server.queue_command(Command::Lock { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000T",
        ManagementMode::WorkProfile,
    );

    let restart_id = CommandId::from_label("cmd-wp-restart");
    server.queue_command(Command::Restart {
        id: restart_id.clone(),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(snapshot.enrolled());
    assert!(!platform.operations().iter().any(|op| op == "device_reboot"));
    let acks = command_acks(&server, restart_id.as_str());
    assert_eq!(acks.len(), 1);
    assert_eq!(acks[0].outcome, CommandOutcome::Unsupported);
    assert_eq!(
        acks[0].detail.as_deref(),
        Some("restart_requires_device_owner")
    );

    let lock_id = CommandId::from_label("cmd-wp-lock");
    server.queue_command(Command::Lock {
        id: lock_id.clone(),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000S",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);
    let id = CommandId::from_label("cmd-wipe-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "wipe");

    server.queue_command(Command::Wipe { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled());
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000V",
        ManagementMode::WorkProfile,
    );
    server.queue_command(Command::Wipe {
        id: CommandId::from_label("cmd-wp-wipe"),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled());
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J00000000000000000000009",
        ManagementMode::DeviceOwner,
    );
    platform.fail_device_action("lock", "lock_rejected");
    let id = CommandId::from_label("cmd-lock-failure");
    server.queue_command(Command::Lock { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(snapshot.enrolled());
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000R",
        ManagementMode::DeviceOwner,
    );

    let snapshot = engine.snapshot();
    assert!(snapshot.user_unenroll_allowed());

    let (manifest, declarations) = compile_single(
        serde_json::json!({
            "cameraDisabled": true,
            "management.userUnenrollDisabled": true,
        }),
        None,
    );
    server.set_manifest(manifest, declarations);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.user_unenroll_allowed());
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(snapshot.enrolled());
    assert_eq!(
        snapshot.last_error().as_deref(),
        Some("user_unenroll_disabled")
    );
    assert_eq!(platform.applied_settings().len(), 1);
    assert_eq!(platform.key_count(), 1);
    assert_eq!(server.state().unenroll_request_count, 0);

    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(snapshot.user_unenroll_allowed());
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(!snapshot.enrolled());
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert_eq!(server.state().unenroll_request_count, 1);
    let requests = server.requests();
    let request = requests
        .iter()
        .find(|request| request.path == "/mdm/v1/unenroll/request")
        .expect("user unenroll notice");
    let parsed: UnenrollNotice =
        serde_json::from_slice(request.plaintext.as_deref().unwrap_or(&request.body))
            .expect("request json");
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
fn provisioning_and_links_without_a_tenant_url_are_refused() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollProvisioning {
        extras: ProvisioningExtras {
            key: Some(server.key_pin.clone()),
            mode: Some(ManagementMode::DeviceOwner),
            ..ProvisioningExtras::default()
        },
    });
    assert_eq!(
        snapshot.last_error().as_deref(),
        Some("invalid_provisioning_extras")
    );
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer
        .append_pair("v", "2")
        .append_pair("server", &server.origin)
        .append_pair("key", &server.key_pin)
        .append_pair("token", "tnt_01J00000000000000000000007")
        .append_pair("mode", "device_owner");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: format!("mattrax://enroll?{}", serializer.finish()),
    });
    assert_eq!(snapshot.last_error().as_deref(), Some("invalid_enroll_uri"));
    assert!(server.start_requests().is_empty());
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000A",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    let declarations_list = snapshot.declarations();
    let status = declarations_list
        .iter()
        .find(|entry| entry.id.ends_with(":management"))
        .expect("management declaration status");
    assert_eq!(status.state, "unsupported");
    assert_eq!(status.error.as_deref(), Some("play_services_missing"));
    assert!(platform.applied_settings().is_empty());

    let result = engine.google_adapter(GoogleAdapterRequest::new("bind_enterprise"));
    assert!(!result.ok);
    assert_eq!(result.code.as_deref(), Some("play_services_missing"));
    assert!(
        !platform
            .operations()
            .iter()
            .any(|op| op.starts_with("google_adapter:"))
    );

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
    let origin_url = url::Url::parse(&server.origin).expect("origin url");
    let host = origin_url.host_str().expect("host").to_owned();
    let port = origin_url.port().expect("port");
    let discovery = DiscoveryDocument {
        tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
        tenant_name: "Acme".into(),
        domain: Some("example.com".into()),
        server_url: server.origin.clone(),
        server_key_id: server.key_id.clone(),
        server_public_key_spki_b64: server.public_key_spki_b64.clone(),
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
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(!snapshot.enrolled());
    let session_id = awaiting_session(&snapshot);
    let Snapshot::Enrolling { progress, .. } = &snapshot else {
        panic!("expected an enrollment awaiting approval");
    };
    assert_eq!(progress.flow, "email");
    assert_eq!(
        progress
            .discovery
            .as_ref()
            .map(|value| value.tenant_name.as_str()),
        Some("Acme")
    );

    let failed = engine.submit_intent(Intent::EnrollCallback {
        uri: format!(
            "mattrax://enroll/callback?id={}",
            EnrollmentSessionId::from_label("ens_unknown")
        ),
    });
    assert!(matches!(failed, Snapshot::Enrolling { .. }));
    assert_eq!(
        failed.last_error().as_deref(),
        Some("enrollment_session_mismatch"),
        "error: {:?}",
        failed.last_error()
    );

    approve_pending(&server, &session_id);
    let snapshot = engine.submit_intent(Intent::EnrollCallback {
        uri: format!("mattrax://enroll/callback?id={session_id}"),
    });
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    assert_eq!(snapshot.mode(), Some(ManagementMode::WorkProfile));
    assert_eq!(snapshot.tenant_name().as_deref(), Some("Acme"));
    assert_eq!(
        platform.applied_in_scope(DpmScope::Profile, "cameraDisabled"),
        None
    );
    engine.stop().expect("stop");
}

#[test]
fn token_enrollment_shows_the_code_the_server_issued() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::DeviceOwner);
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    server.enroll_by_url(
        "tnt_01J0000000000000000000000B",
        vec![ManagementMode::DeviceOwner],
    );
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(
            "tnt_01J0000000000000000000000B",
            ManagementMode::DeviceOwner,
        ),
    });
    let session_id = awaiting_session(&snapshot);
    let Snapshot::Enrolling { progress, .. } = &snapshot else {
        panic!("expected an enrollment awaiting approval");
    };
    let issued = server
        .state()
        .pending
        .get(&session_id)
        .expect("pending session")
        .user_code
        .clone();
    assert_eq!(progress.user_code.as_deref(), Some(issued.as_str()));
    assert_eq!(progress.flow, "url");
    assert!(!snapshot.enrolled());
    assert_eq!(platform.key_count(), 1, "the key waits for the approval");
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
    assert_eq!(
        snapshot.last_error().as_deref(),
        Some("discovery_not_found")
    );
    assert_eq!(
        snapshot.last_error_detail().as_deref(),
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000G",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(platform.applied_settings().is_empty());
    assert!(platform.apply_log().is_empty());
    assert!(snapshot.declarations().iter().any(|entry| {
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
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000C",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(platform.applied_settings().is_empty());
    assert!(
        snapshot.declarations().iter().any(|entry| {
            entry.state == "failed" && entry.error.as_deref() == Some("conflicting-settings")
        }),
        "snapshot declarations: {:?}",
        snapshot.declarations()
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
    server.enroll_by_url(
        "tnt_01J0000000000000000000000F",
        vec![ManagementMode::DeviceOwner],
    );
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(
            "tnt_01J0000000000000000000000F",
            ManagementMode::DeviceOwner,
        ),
    });
    let snapshot = complete_approval(&server, &engine, &snapshot);
    assert!(snapshot.enrolled());
    assert_eq!(platform.applied_settings().len(), 1);
    engine.stop().expect("stop");
    drop(engine);

    let restarted = Engine::new(dir, Arc::clone(&platform) as Arc<dyn Platform>).expect("restart");
    let snapshot = restarted.snapshot();
    assert!(snapshot.enrolled());
    assert_eq!(
        snapshot.device_id().as_deref(),
        Some(android_dm_protocol::DeviceId::from_label("dev_1").as_str())
    );
    assert_eq!(
        snapshot.device_key().as_ref().map(|c| c.alias.as_str()),
        Some("dev-key-1")
    );
    assert!(!snapshot.declarations().is_empty());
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
    server.enroll_by_url(
        "tnt_01J0000000000000000000000K",
        vec![ManagementMode::DeviceOwner],
    );
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(
            "tnt_01J0000000000000000000000K",
            ManagementMode::DeviceOwner,
        ),
    });
    let snapshot = complete_approval(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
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
fn wrong_key_pin_refuses_enrollment() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let tenant = "tnt_01J0000000000000000000000W";
    server.enroll_by_url(tenant, vec![ManagementMode::DeviceOwner]);
    let wrong_pin = "A".repeat(43);
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link(tenant, Some(&wrong_pin), Some("device_owner")),
    });
    assert!(!snapshot.enrolled());
    assert_eq!(snapshot.last_error().as_deref(), Some("key_pin_mismatch"));
    assert_eq!(platform.key_count(), 0);
    engine.stop().expect("stop");
}

#[test]
fn enrollment_url_link_enrolls_with_the_tenants_token_mode_and_approval() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000005",
        vec![ManagementMode::DeviceOwner],
    );
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::DeviceOwner);
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link(
            "tnt_01J00000000000000000000005",
            Some(&server.key_pin),
            None,
        ),
    });
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    let Snapshot::Enrolling { progress, .. } = &snapshot else {
        panic!("expected an enrollment awaiting approval, got {snapshot:?}");
    };
    assert_eq!(progress.flow, "url");
    assert_eq!(progress.mode, Some(ManagementMode::DeviceOwner));
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.method == "GET"
                && request.path == "/.well-known/mattrax-android-enrollment?token=tnt_01J00000000000000000000005")
    );
    let starts = server.start_requests();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0].tenant.as_ref().map(TenantId::as_str),
        Some("tnt_01J00000000000000000000005")
    );
    assert_eq!(starts[0].email, None);
    assert_eq!(starts[0].mode, ManagementMode::DeviceOwner);

    let snapshot = complete_approval(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    engine.stop().expect("stop");
}

#[test]
fn enrollment_url_without_a_pin_or_mode_uses_the_tenants_only_mode() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000006",
        vec![ManagementMode::WorkProfile],
    );
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link("tnt_01J00000000000000000000006", None, None),
    });
    let snapshot = complete_approval(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    assert_eq!(server.start_requests()[0].mode, ManagementMode::WorkProfile);
    engine.stop().expect("stop");
}

#[test]
fn enrollment_url_refusals_stop_before_a_key_or_start_request() {
    let wrong_pin = "A".repeat(43);
    let cases = [
        (
            "tnt_01J00000000000000000000004",
            None,
            None,
            ManagementRole::DeviceOwner,
            "enrollment_not_found",
        ),
        (
            "tnt_01J00000000000000000000002",
            None,
            Some("work_profile"),
            ManagementRole::WorkProfile,
            "mode_not_supported",
        ),
        (
            "tnt_01J00000000000000000000002",
            None,
            None,
            ManagementRole::WorkProfile,
            "management_role_mismatch",
        ),
        (
            "tnt_01J00000000000000000000002",
            Some(wrong_pin.as_str()),
            None,
            ManagementRole::DeviceOwner,
            "key_pin_mismatch",
        ),
        (
            "tnt_01J00000000000000000000002",
            None,
            None,
            ManagementRole::None,
            "management_role_required",
        ),
    ];
    for (token, key, mode, role, expected) in cases {
        let server = TestServer::new();
        server.enroll_by_url(
            "tnt_01J00000000000000000000002",
            vec![ManagementMode::DeviceOwner],
        );
        let platform = Arc::new(FakePlatform::new());
        platform.set_role(role);
        let engine = Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>)
            .expect("engine");
        let snapshot = engine.submit_intent(Intent::EnrollUri {
            uri: server.url_link(token, key, mode),
        });
        assert!(!snapshot.enrolled());
        assert_eq!(
            snapshot.last_error().as_deref(),
            Some(expected),
            "{token} {mode:?}"
        );
        assert_eq!(platform.key_count(), 0);
        assert!(server.start_requests().is_empty());
        engine.stop().expect("stop");
    }
}

#[test]
fn enrollment_url_refuses_a_server_that_describes_another_origin() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000001",
        vec![ManagementMode::DeviceOwner],
    );
    if let Some(discovery) = server.state().discovery.as_mut() {
        discovery.server_url = "https://elsewhere.example".into();
        discovery.enrollment_session_url =
            "https://elsewhere.example/mdm/v1/enroll/sessions".into();
    }
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link("tnt_01J00000000000000000000001", None, None),
    });
    assert_eq!(snapshot.last_error().as_deref(), Some("server_mismatch"));
    assert!(server.start_requests().is_empty());
    engine.stop().expect("stop");
}

#[test]
fn provisioning_extras_with_the_enrollment_url_enroll() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000003",
        vec![ManagementMode::DeviceOwner],
    );
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollProvisioning {
        extras: ProvisioningExtras {
            url: Some(format!(
                "{}/enroll/tnt_01J00000000000000000000003",
                server.origin
            )),
            key: Some(server.key_pin.clone()),
            ..ProvisioningExtras::default()
        },
    });
    let snapshot = complete_approval(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    assert_eq!(
        server.start_requests()[0]
            .tenant
            .as_ref()
            .map(TenantId::as_str),
        Some("tnt_01J00000000000000000000003")
    );
    engine.stop().expect("stop");
}
