#![allow(clippy::unwrap_used)]
use crate::Engine;
use crate::crypto::{cert_der_spki_pin, spki_pin};
use crate::model::{Intent, Snapshot};
use crate::platform::{DpmScope, FakePlatform, ManagementRole, Platform};
use android_dm_declarations::{Declaration, DeclarationId, Manifest};
use android_dm_policy::{
    Conditions, ManagementMode, PolicyDocument, PolicyPayload, PolicyPlatform,
};
use android_dm_protocol::{
    CertificateId, Command, CommandAck, CommandId, CommandOutcome, DiscoveryDocument,
    EnrollmentCompleteRequest, EnrollmentCompleteResponse, EnrollmentSessionId,
    EnrollmentStartRequest, EnrollmentStartResponse, ManifestChange, SyncRequest, SyncResponse,
    UnenrollReportRequest, UnenrollResponse, UserUnenrollRequest,
};
use mttx_domain::{Sha256, TenantId, Timestamp};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PublicKeyData,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
type Decls = BTreeMap<(DeclarationId, Sha256), Declaration>;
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
fn policy(settings: Value, conditions: Option<Value>) -> PolicyDocument {
    PolicyDocument {
        platform: PolicyPlatform::Android,
        id: Some("hello".into()),
        conditions: conditions.map(|value| serde_json::from_value::<Conditions>(value).unwrap()),
        payload: PolicyPayload {
            settings: match settings {
                Value::Object(map) => map.into_iter().collect(),
                _ => BTreeMap::new(),
            },
        },
    }
}
fn compile_declarations(policies: &[(&str, PolicyDocument)]) -> (Manifest, Decls) {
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
        declarations.extend(compile_policy(id, *source, &validated).declarations);
    }
    let manifest = Manifest::from_declarations(&declarations);
    let map = declarations
        .into_iter()
        .map(|d| ((d.id().clone(), d.token().clone()), d))
        .collect();
    (manifest, map)
}
fn compile_single(settings: Value, conditions: Option<Value>) -> (Manifest, Decls) {
    compile_declarations(&[("mdm/policies/hello.yaml", policy(settings, conditions))])
}
#[derive(Clone, Debug)]
struct RecordedRequest {
    path: String,
    body: Vec<u8>,
}
#[derive(Clone)]
struct ServerPendingEnrollment {
    csr: rcgen::CertificateSigningRequestParams,
    request: EnrollmentStartRequest,
    code: String,
}
#[derive(Default)]
struct ServerState {
    origin: String,
    root_ca_pem: String,
    issuer: Option<Issuer<'static, KeyPair>>,
    requests: Vec<RecordedRequest>,
    pending: BTreeMap<String, ServerPendingEnrollment>,
    next_session: u64,
    next_device: u64,
    next_certificate: u64,
    manifest: Option<Manifest>,
    declarations: Decls,
    commands: VecDeque<Command>,
    sync_requests: Vec<SyncRequest>,
    request_status: bool,
    discovery: Option<DiscoveryDocument>,
    unenroll_report_count: usize,
    unenroll_request_count: usize,
}
impl ServerState {
    fn issue_certificate(
        &mut self,
        csr: &rcgen::CertificateSigningRequestParams,
    ) -> Result<String, String> {
        let mut params = csr.params.clone();
        params
            .extended_key_usages
            .push(ExtendedKeyUsagePurpose::ClientAuth);
        params.key_usages.push(KeyUsagePurpose::DigitalSignature);
        let leaf = params
            .signed_by(&csr.public_key, self.issuer.as_ref().expect("issuer"))
            .map_err(|error| error.to_string())?;
        Ok(format!("{}{}", leaf.pem(), self.root_ca_pem))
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
            .add(CertificateDer::from(root_ca_der))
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
            issuer: Some(issuer),
            ..ServerState::default()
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
                            tokio::spawn(async move { let _ = handle_connection(acceptor, stream, state).await; });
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
    fn set_manifest(&self, manifest: Manifest, declarations: Decls) {
        let mut state = self.state();
        state.manifest = Some(manifest);
        state.declarations = declarations;
    }
    fn requests(&self) -> Vec<RecordedRequest> {
        self.state().requests.clone()
    }
    fn sync_requests(&self) -> Vec<SyncRequest> {
        self.state().sync_requests.clone()
    }
    fn token_uri_with(&self, token: &str, pin: &str, mode: ManagementMode) -> String {
        let mode = match mode {
            ManagementMode::DeviceOwner => "device_owner",
            ManagementMode::WorkProfile => "work_profile",
        };
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("v", "1")
            .append_pair("server", &self.origin)
            .append_pair("ca", pin)
            .append_pair("token", token)
            .append_pair("mode", mode);
        format!("mattrax://enroll?{}", serializer.finish())
    }
    fn token_uri(&self, token: &str, mode: ManagementMode) -> String {
        self.token_uri_with(token, &self.root_ca_pin, mode)
    }
}
fn json_response<T: serde::Serialize>(status: u16, value: &T) -> (u16, Vec<u8>) {
    (
        status,
        serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
    )
}
fn ok<T: serde::Serialize>(value: &T) -> (u16, Vec<u8>) {
    json_response(200, value)
}
fn http_error(status: u16, message: &str) -> (u16, Vec<u8>) {
    json_response(status, &serde_json::json!({ "error": message }))
}
async fn handle_connection(
    acceptor: TlsAcceptor,
    stream: tokio::net::TcpStream,
    state: Arc<Mutex<ServerState>>,
) -> std::io::Result<()> {
    let Ok(mut tls) = acceptor.accept(stream).await else {
        return Ok(());
    };
    let had_client_cert = tls
        .get_ref()
        .1
        .peer_certificates()
        .is_some_and(|certs| !certs.is_empty());
    let mut buffer = Vec::new();
    let header_end = loop {
        if let Some(index) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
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
    let mut parts = lines.next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("GET").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();
    let content_length = lines
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0);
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
    let (status, response_body) = {
        let mut guard = state.lock().expect("server state");
        guard.requests.push(RecordedRequest {
            path: target.clone(),
            body: body.clone(),
        });
        route(&mut guard, &method, path, query, &body, had_client_cert)
    };
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        match status {
            200 => "OK",
            201 => "Created",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            409 => "Conflict",
            _ => "Internal Server Error",
        },
        response_body.len()
    );
    tls.write_all(head.as_bytes()).await?;
    tls.write_all(&response_body).await?;
    tls.flush().await?;
    Ok(())
}
fn parse_csr(
    der_b64: &str,
    pin: &str,
) -> Result<rcgen::CertificateSigningRequestParams, (u16, Vec<u8>)> {
    let der = android_dm_protocol::pem_b64::decode(der_b64)
        .map_err(|_| http_error(400, "invalid csr b64"))?;
    let der = rustls::pki_types::CertificateSigningRequestDer::from(der);
    let csr = rcgen::CertificateSigningRequestParams::from_der(&der)
        .map_err(|_| http_error(400, "invalid csr"))?;
    if spki_pin(&csr.public_key.subject_public_key_info()) != pin {
        return Err(http_error(400, "csr pin mismatch"));
    }
    Ok(csr)
}
macro_rules! parse_body {
    ($body:expr, $ty:ty, $message:literal) => {
        match serde_json::from_slice::<$ty>($body) {
            Ok(value) => value,
            Err(_) => return http_error(400, $message),
        }
    };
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
        || path.starts_with("/mdm/v1/unenroll/");
    if protected && !had_client_cert {
        return http_error(401, "client certificate required");
    }
    if method == "GET" && path == "/.well-known/mattrax-android-enrollment" {
        return match &state.discovery {
            Some(discovery) if query == format!("domain={}", discovery.domain) => ok(discovery),
            _ => http_error(404, "not found"),
        };
    }
    if method == "POST" && path == "/mdm/v1/enroll/sessions" {
        let request = parse_body!(body, EnrollmentStartRequest, "invalid start");
        let csr = match parse_csr(&request.csr_der_b64, &request.csr_public_key_sha256) {
            Ok(csr) => csr,
            Err(response) => return response,
        };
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
        return ok(&response);
    }
    if method == "POST"
        && let Some(rest) = path.strip_prefix("/mdm/v1/enroll/sessions/")
        && let Some(session_id) = rest.strip_suffix("/complete")
    {
        let request = parse_body!(body, EnrollmentCompleteRequest, "invalid complete");
        let Some(pending) = state.pending.get(session_id).cloned() else {
            return http_error(404, "unknown session");
        };
        if request.code != pending.code {
            return http_error(403, "bad code");
        }
        use sha2::{Digest, Sha256 as Sha256Digest};
        let challenge = android_dm_protocol::b64url::encode(&Sha256Digest::digest(
            request.pkce_verifier.as_bytes(),
        ));
        if challenge != pending.request.pkce_challenge {
            return http_error(403, "bad pkce");
        }
        let Ok(chain) = state.issue_certificate(&pending.csr) else {
            return http_error(500, "issue failed");
        };
        state.next_device += 1;
        let now = Timestamp::now();
        return ok(&EnrollmentCompleteResponse {
            device_id: android_dm_protocol::DeviceId::new(format!("dev_{}", state.next_device)),
            tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
            mode: pending.request.mode,
            certificate_id: state.next_certificate_id(),
            certificate_chain_pem: chain,
            root_ca_pem: state.root_ca_pem.clone(),
            server_url: state.origin.clone(),
            renewal_url: state.origin.clone(),
            issued_at: now,
            expires_at: now.add_days(90),
        });
    }
    if method == "POST" && path == "/mdm/v1/sync" {
        let request = parse_body!(body, SyncRequest, "invalid sync");
        state.sync_requests.push(request.clone());
        let desired = state
            .manifest
            .clone()
            .unwrap_or_else(|| Manifest::new(Vec::new()));
        let manifest = if request.manifest_token.as_ref() == Some(&desired.token) {
            ManifestChange::Unchanged {
                token: desired.token.clone(),
            }
        } else {
            ManifestChange::Changed {
                declarations: desired
                    .declarations
                    .iter()
                    .filter_map(|reference| {
                        state
                            .declarations
                            .get(&(reference.id.clone(), reference.token.clone()))
                            .cloned()
                    })
                    .collect(),
                manifest: desired,
            }
        };
        return ok(&SyncResponse {
            server_time: Timestamp::now(),
            manifest,
            status_ack: request
                .status_token
                .clone()
                .unwrap_or_else(|| Sha256::from_bytes(b"no-status")),
            request_status: std::mem::take(&mut state.request_status),
            commands: state.commands.drain(..).collect(),
            full_resync: false,
        });
    }
    if method == "POST" && path == "/mdm/v1/unenroll/request" {
        parse_body!(body, UserUnenrollRequest, "invalid request");
        state.unenroll_request_count += 1;
        return ok(&UnenrollResponse {
            state: "unenrolling".into(),
        });
    }
    if method == "POST" && path == "/mdm/v1/unenroll/report" {
        parse_body!(body, UnenrollReportRequest, "invalid report");
        state.unenroll_report_count += 1;
        return ok(&UnenrollResponse {
            state: "unenrolled".into(),
        });
    }
    http_error(404, "not found")
}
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
fn setup_mode(
    settings: Value,
    conditions: Option<Value>,
    mode: ManagementMode,
    configure: impl FnOnce(&FakePlatform),
) -> (TestServer, Arc<FakePlatform>, Engine) {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(settings, conditions);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    configure(&platform);
    let engine = enroll_with_token(&server, Arc::clone(&platform), "token", mode);
    (server, platform, engine)
}
fn setup(settings: Value) -> (TestServer, Arc<FakePlatform>, Engine) {
    setup_mode(settings, None, ManagementMode::DeviceOwner, |_| {})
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
    let hook_observed = Arc::clone(&observed);
    let server_state = Arc::clone(&server.state);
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
                            .any(|ack| ack.id == id && ack.outcome == CommandOutcome::Received)
                    })
        });
        hook_observed.store(seen, Ordering::SeqCst);
    });
    observed
}
fn sync(engine: &Engine) -> Snapshot {
    engine.submit_intent(Intent::SyncNow)
}
fn assert_no_error(snapshot: &Snapshot) {
    assert!(
        snapshot.last_error.is_none(),
        "error: {:?}",
        snapshot.last_error
    );
}
fn assert_ops_ordered(platform: &FakePlatform, first: &str, second: &str) {
    let operations = platform.operations();
    let first_pos = operations
        .iter()
        .position(|op| op.starts_with(first))
        .expect(first);
    let second_pos = operations
        .iter()
        .position(|op| op.starts_with(second))
        .expect(second);
    assert!(
        first_pos < second_pos,
        "{first} before {second}: {operations:?}"
    );
}
#[test]
fn token_enrollment_syncs_manifest_merges_policies_and_reports_status() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_declarations(&[
        (
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV",
            policy(
                serde_json::json!({"cameraDisabled": false, "passwords.minimumLength": 8}),
                Some(serde_json::json!({"os_version": ">= 14"})),
            ),
        ),
        (
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW",
            policy(
                serde_json::json!({"cameraDisabled": true, "passwords.minimumLength": 12, "statusBarDisabled": true}),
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
    assert_no_error(&snapshot);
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
    assert!(snapshot.desired.iter().any(|entry| {
        entry.id == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration" && entry.state == "active"
    }));
    let before = server.sync_requests().len();
    let _ = sync(&engine);
    let after = server.sync_requests();
    assert_eq!(after.len(), before + 1, "expected one more sync");
    let second = after.last().unwrap();
    assert_eq!(second.manifest_token.as_ref(), Some(&manifest.token));
    assert!(second.status_token.is_some());
    assert!(second.statuses.is_some());
    server.state().request_status = true;
    let _ = sync(&engine);
    assert!(server.sync_requests().pop().unwrap().statuses.is_none());
    let _ = sync(&engine);
    assert!(server.sync_requests().pop().unwrap().statuses.is_some());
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
    let _ = sync(&engine);
    assert_eq!(platform.apply_log().len(), apply_count);
    engine.stop().expect("stop");
}
#[test]
fn server_wipe_acknowledges_before_wipe_and_reports_unenroll() {
    let (server, platform, engine) = setup(serde_json::json!({"cameraDisabled": true}));
    assert_eq!(platform.applied_settings().len(), 1);
    let id = CommandId::new("cmd-wipe-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "wipe");
    server
        .state()
        .commands
        .push_back(Command::Wipe { id: id.clone() });
    let snapshot = sync(&engine);
    assert!(!snapshot.enrolled);
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert!(
        observed.load(Ordering::SeqCst),
        "Received ack must reach the server before wipe"
    );
    assert_eq!(server.state().unenroll_report_count, 1);
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    assert_ops_ordered(&platform, "release:", "device_wipe");
    assert_ops_ordered(&platform, "key_delete:", "device_wipe");
    engine.stop().expect("stop");
}
#[test]
fn user_unenroll_is_policy_controlled_and_notifies_before_key_delete() {
    let (server, platform, engine) = setup(serde_json::json!({"cameraDisabled": true}));
    assert!(engine.snapshot().user_unenroll_allowed);
    let (manifest, declarations) = compile_single(
        serde_json::json!({"cameraDisabled": true, "management.userUnenrollDisabled": true}),
        None,
    );
    server.set_manifest(manifest, declarations);
    assert!(!sync(&engine).user_unenroll_allowed);
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(snapshot.enrolled);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("user_unenroll_disabled")
    );
    assert_eq!(platform.applied_settings().len(), 1);
    assert_eq!(platform.key_count(), 1);
    assert_eq!(server.state().unenroll_request_count, 0);
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    assert!(sync(&engine).user_unenroll_allowed);
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(!snapshot.enrolled);
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert_eq!(server.state().unenroll_request_count, 1);
    let request = server
        .requests()
        .into_iter()
        .find(|request| request.path == "/mdm/v1/unenroll/request")
        .expect("user unenroll notice");
    let parsed: UserUnenrollRequest = serde_json::from_slice(&request.body).expect("request json");
    assert_eq!(parsed.reason.as_deref(), Some("user"));
    assert_ops_ordered(&platform, "release:", "key_delete:");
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
    server.state().discovery = Some(DiscoveryDocument {
        tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
        tenant_name: "Acme".into(),
        domain: "example.com".into(),
        server_url: server.origin.clone(),
        renewal_url: server.origin.clone(),
        root_ca_pem: server.root_ca_pem.clone(),
        root_ca_spki_sha256: server.root_ca_pin.clone(),
        supported_modes: vec![ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", server.origin),
    });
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
    assert_no_error(&snapshot);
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
    let pending = {
        let state = server.state();
        let (id, pending) = state.pending.iter().next().expect("pending session");
        (
            id.clone(),
            pending.request.state.clone(),
            pending.code.clone(),
        )
    };
    let bad_callback = format!(
        "mattrax://enroll/callback?v=1&session={}&state=wrong&code={}",
        pending.0, pending.2
    );
    let failed = engine.submit_intent(Intent::EnrollCallback { uri: bad_callback });
    assert_eq!(
        failed.last_error.as_deref(),
        Some("enrollment_state_mismatch")
    );
    assert!(
        engine
            .submit_intent(Intent::EnrollEmail {
                email: "alice@example.com".into(),
                mode: Some(ManagementMode::WorkProfile),
            })
            .enrollment_in_progress
            .is_some()
    );
    let (session_id, state_value, code) = {
        let state = server.state();
        let (id, pending) = state.pending.iter().next_back().expect("pending session");
        (
            id.clone(),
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
fn wrong_ca_pin_refuses_enrollment() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let uri = server.token_uri_with(
        "token-wrong-pin",
        &"A".repeat(43),
        ManagementMode::DeviceOwner,
    );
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
