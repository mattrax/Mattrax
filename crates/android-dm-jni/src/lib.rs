use android_dm_engine::{
    DeviceInfo, DpmCommand, DpmReleaseCommand, DpmResult, Engine, GeneratedKey,
    GoogleAdapterRequest, GoogleAdapterResult, Intent, KeyBacking, ManagementRole, NetworkState,
    Notification, OsEvent, PackageInstallRequest, PackageInstallResult, Platform, PlatformError,
    ProvisioningRequest, ProvisioningResult, ScheduledWork, SigningAlgorithm,
};
use jni::errors::{Error as JniError, ThrowRuntimeExAndDefault};
use jni::objects::{Global, JClass, JObject, JString, JValue, JValueOwned};
use jni::signature::MethodSignature;
use jni::strings::{JNIStr, JNIString};
use jni::sys::{jint, jstring};
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
fn bridge_error(message: impl Into<String>) -> PlatformError {
    PlatformError::new("platform_bridge", message)
}
fn bridge_jni_error(error: JniError) -> PlatformError {
    bridge_error(error.to_string())
}
fn from_json<T: DeserializeOwned>(raw: &str) -> Result<T, PlatformError> {
    serde_json::from_str(raw).map_err(|error| bridge_error(error.to_string()))
}
fn to_json(value: &impl Serialize) -> Result<String, PlatformError> {
    serde_json::to_string(value).map_err(|error| bridge_error(error.to_string()))
}
struct JniPlatform {
    vm: JavaVM,
    class: Global<JClass<'static>>,
}
impl JniPlatform {
    fn new(env: &mut Env<'_>) -> Result<Arc<Self>, PlatformError> {
        let vm = env.get_java_vm().map_err(bridge_jni_error)?;
        let class = env
            .find_class(jni_str!("app/mattrax/android/PlatformBridge"))
            .map_err(bridge_jni_error)?;
        let class = env.new_global_ref(class).map_err(bridge_jni_error)?;
        Ok(Arc::new(Self { vm, class }))
    }
    fn attach<T>(
        &self,
        callback: impl FnOnce(&mut Env<'_>) -> Result<T, PlatformError>,
    ) -> Result<T, PlatformError> {
        let mut outcome = None;
        let result: Result<(), JniError> = self.vm.attach_current_thread(|env| {
            outcome = Some(callback(env));
            Ok(())
        });
        match result {
            Ok(()) => outcome.unwrap_or_else(|| Err(bridge_error("JNI callback did not run"))),
            Err(error) => Err(bridge_jni_error(error)),
        }
    }
    fn read_string(env: &mut Env<'_>, value: JValueOwned) -> Result<String, PlatformError> {
        let object = value.l().map_err(bridge_jni_error)?;
        JString::cast_local(env, object)
            .map_err(bridge_jni_error)?
            .try_to_string(env)
            .map_err(bridge_jni_error)
    }
    fn call_no_arg(&self, method: &'static JNIStr) -> Result<String, PlatformError> {
        self.attach(|env| {
            let result = env
                .call_static_method(&self.class, method, jni_sig!("()Ljava/lang/String;"), &[])
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }
    fn call_args(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        args: &[&str],
        read: bool,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let strings = args
                .iter()
                .map(|arg| env.new_string(arg).map_err(bridge_jni_error))
                .collect::<Result<Vec<_>, _>>()?;
            let values = strings.iter().map(JValue::from).collect::<Vec<_>>();
            let result = env
                .call_static_method(&self.class, method, signature, &values)
                .map_err(bridge_jni_error)?;
            if read {
                Self::read_string(env, result)
            } else {
                Ok(String::new())
            }
        })
    }
    fn call_one(&self, method: &'static JNIStr, arg: &str) -> Result<String, PlatformError> {
        self.call_args(
            method,
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &[arg],
            true,
        )
    }
    fn call_void_one(&self, method: &'static JNIStr, arg: &str) -> Result<(), PlatformError> {
        self.call_args(method, jni_sig!("(Ljava/lang/String;)V"), &[arg], false)?;
        Ok(())
    }
    fn call_json<T: DeserializeOwned>(
        &self,
        argument: &impl Serialize,
        method: &'static JNIStr,
    ) -> Result<T, PlatformError> {
        from_json(&self.call_one(method, &to_json(argument)?)?)
    }
    fn call_action(&self, method: &'static JNIStr) -> Result<(), PlatformError> {
        let parsed: ActionResult = from_json(&self.call_no_arg(method)?)?;
        if parsed.ok {
            Ok(())
        } else {
            Err(PlatformError::new(
                parsed
                    .code
                    .unwrap_or_else(|| "device_action_failed".to_owned()),
                parsed
                    .message
                    .unwrap_or_else(|| "platform action failed".to_owned()),
            ))
        }
    }
    fn call_str_bool(
        &self,
        method: &'static JNIStr,
        first: &str,
        second: bool,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(first).map_err(bridge_jni_error)?;
            let result = env
                .call_static_method(
                    &self.class,
                    method,
                    jni_sig!("(Ljava/lang/String;Z)Ljava/lang/String;"),
                    &[JValue::from(&arg), JValue::Bool(second)],
                )
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }
}
fn decode_b64(text: &str) -> Result<Vec<u8>, PlatformError> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|error| bridge_error(format!("invalid base64 from PlatformBridge: {error}")))
}
fn encode_b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
fn parse_backing(text: &str) -> Result<KeyBacking, PlatformError> {
    KeyBacking::parse(text).ok_or_else(|| bridge_error("unknown key backing from PlatformBridge"))
}
#[derive(Deserialize)]
struct GenerateResponse {
    public_key_der_b64: String,
    backing: String,
}
#[derive(Deserialize)]
struct DnsResponse {
    records: Vec<String>,
}
#[derive(Deserialize)]
struct ActionResult {
    ok: bool,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}
#[async_trait::async_trait]
impl Platform for JniPlatform {
    async fn keystore_generate(
        &self,
        alias: &str,
        prefer_strongbox: bool,
    ) -> Result<GeneratedKey, PlatformError> {
        let raw = self.call_str_bool(jni_str!("keystoreGenerate"), alias, prefer_strongbox)?;
        let parsed: GenerateResponse = from_json(&raw)?;
        Ok(GeneratedKey {
            public_key_spki: decode_b64(&parsed.public_key_der_b64)?,
            backing: parse_backing(&parsed.backing)?,
        })
    }
    async fn keystore_sign(
        &self,
        alias: &str,
        data: &[u8],
        algorithm: SigningAlgorithm,
    ) -> Result<Vec<u8>, PlatformError> {
        let raw = self.call_args(
            jni_str!("keystoreSign"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            &[alias, &encode_b64(data), algorithm.as_str()],
            true,
        )?;
        decode_b64(&raw)
    }
    async fn keystore_public_key(&self, alias: &str) -> Result<Vec<u8>, PlatformError> {
        decode_b64(&self.call_one(jni_str!("keystorePublicKey"), alias)?)
    }
    async fn keystore_backing(&self, alias: &str) -> Result<KeyBacking, PlatformError> {
        parse_backing(&self.call_one(jni_str!("keystoreBacking"), alias)?)
    }
    async fn keystore_delete(&self, alias: &str) -> Result<(), PlatformError> {
        self.call_void_one(jni_str!("keystoreDelete"), alias)
    }
    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError> {
        self.call_json(command, jni_str!("dpmApply"))
    }
    async fn dpm_release(&self, command: &DpmReleaseCommand) -> Result<DpmResult, PlatformError> {
        self.call_json(command, jni_str!("dpmRelease"))
    }
    async fn management_role(&self) -> Result<ManagementRole, PlatformError> {
        ManagementRole::parse(&self.call_no_arg(jni_str!("managementRole"))?)
            .ok_or_else(|| bridge_error("unknown management role from PlatformBridge"))
    }
    async fn device_info(&self) -> Result<DeviceInfo, PlatformError> {
        from_json(&self.call_no_arg(jni_str!("deviceInfo"))?)
    }
    async fn device_reboot(&self) -> Result<(), PlatformError> {
        self.call_action(jni_str!("deviceReboot"))
    }
    async fn device_lock(&self) -> Result<(), PlatformError> {
        self.call_action(jni_str!("deviceLock"))
    }
    async fn device_wipe(&self) -> Result<(), PlatformError> {
        self.call_action(jni_str!("deviceWipe"))
    }
    async fn schedule(&self, work: &ScheduledWork) -> Result<(), PlatformError> {
        self.call_void_one(jni_str!("schedule"), &to_json(work)?)
    }
    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError> {
        self.call_void_one(jni_str!("notify"), &to_json(notification)?)
    }
    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError> {
        let raw = self.call_one(jni_str!("dnsLookup"), name)?;
        Ok(from_json::<DnsResponse>(&raw)?.records)
    }
    async fn network_state(&self) -> Result<NetworkState, PlatformError> {
        from_json(&self.call_no_arg(jni_str!("networkState"))?)
    }
    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError> {
        self.call_json(request, jni_str!("startProvisioning"))
    }
    async fn google_adapter(
        &self,
        request: &GoogleAdapterRequest,
    ) -> Result<GoogleAdapterResult, PlatformError> {
        self.call_json(request, jni_str!("googleAdapter"))
    }
    async fn install_package(
        &self,
        request: &PackageInstallRequest,
    ) -> Result<PackageInstallResult, PlatformError> {
        self.call_json(request, jni_str!("installPackage"))
    }
}
static ENGINE: OnceLock<Mutex<Option<Engine>>> = OnceLock::new();
fn engine_slot() -> &'static Mutex<Option<Engine>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}
fn current_engine() -> Option<Engine> {
    engine_slot().lock().ok().and_then(|guard| guard.clone())
}
fn throw_java(env: &mut Env<'_>, class: &JNIStr, message: &str) {
    let _ = env.throw_new(class, JNIString::new(message));
}
fn throw_runtime(env: &mut Env<'_>, message: impl std::fmt::Display) {
    throw_java(
        env,
        jni_str!("java/lang/RuntimeException"),
        &message.to_string(),
    );
}
fn throw_illegal(env: &mut Env<'_>, message: impl std::fmt::Display) {
    throw_java(
        env,
        jni_str!("java/lang/IllegalArgumentException"),
        &message.to_string(),
    );
}
fn java_string(env: &mut Env<'_>, value: &str) -> jstring {
    match JString::from_str(env, value) {
        Ok(string) => string.into_raw(),
        Err(error) => {
            throw_runtime(env, error);
            std::ptr::null_mut()
        }
    }
}
fn read_arg(env: &mut Env<'_>, value: JString<'_>) -> Option<String> {
    match value.try_to_string(env) {
        Ok(value) => Some(value),
        Err(error) => {
            throw_illegal(env, error);
            None
        }
    }
}
fn parse_arg<T: DeserializeOwned>(env: &mut Env<'_>, raw: &str) -> Option<T> {
    match serde_json::from_str(raw) {
        Ok(value) => Some(value),
        Err(error) => {
            throw_illegal(env, error);
            None
        }
    }
}
fn snapshot_json(env: &mut Env<'_>, snapshot: &android_dm_engine::Snapshot) -> jstring {
    match serde_json::to_string(snapshot) {
        Ok(json) => java_string(env, &json),
        Err(error) => {
            throw_runtime(env, error);
            std::ptr::null_mut()
        }
    }
}
fn require_engine(env: &mut Env<'_>) -> Option<Engine> {
    let engine = current_engine();
    if engine.is_none() {
        throw_java(
            env,
            jni_str!("java/lang/IllegalStateException"),
            "engine is not started",
        );
    }
    engine
}
fn status_result(env: &mut Env<'_>, result: Result<(), String>) -> jni::errors::Result<jint> {
    match result {
        Ok(()) => Ok(0),
        Err(error) => {
            throw_runtime(env, error);
            Ok(-1)
        }
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeStart<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    data_dir: JString<'caller>,
) -> jint {
    unowned_env
        .with_env(|env| -> jni::errors::Result<jint> {
            let Some(data_dir) = read_arg(env, data_dir) else {
                return Ok(-1);
            };
            let result = (|| {
                let platform = JniPlatform::new(env).map_err(|error| error.to_string())?;
                let engine = Engine::new(PathBuf::from(data_dir), platform)
                    .map_err(|error| error.to_string())?;
                engine.start().map_err(|error| error.to_string())?;
                let mut slot = engine_slot().lock().map_err(|error| error.to_string())?;
                if let Some(previous) = slot.take() {
                    let _ = previous.stop();
                }
                *slot = Some(engine);
                Ok(())
            })();
            status_result(env, result)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeStop<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
) -> jint {
    unowned_env
        .with_env(|env| -> jni::errors::Result<jint> {
            let result = (|| {
                let mut slot = engine_slot().lock().map_err(|error| error.to_string())?;
                match slot.take() {
                    Some(engine) => engine.stop().map_err(|error| error.to_string()),
                    None => Ok(()),
                }
            })();
            status_result(env, result)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeSubmitIntent<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    intent_json: JString<'caller>,
) -> jstring {
    unowned_env
        .with_env(|env| -> jni::errors::Result<jstring> {
            let Some(intent_json) = read_arg(env, intent_json) else {
                return Ok(std::ptr::null_mut());
            };
            let Some(intent): Option<Intent> = parse_arg(env, &intent_json) else {
                return Ok(std::ptr::null_mut());
            };
            let Some(engine) = require_engine(env) else {
                return Ok(std::ptr::null_mut());
            };
            Ok(snapshot_json(env, &engine.submit_intent(intent)))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeSnapshot<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
) -> jstring {
    unowned_env
        .with_env(|env| -> jni::errors::Result<jstring> {
            let snapshot = current_engine()
                .map(|engine| engine.snapshot())
                .unwrap_or_default();
            Ok(snapshot_json(env, &snapshot))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeOnEvent<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    event_json: JString<'caller>,
) -> jint {
    unowned_env
        .with_env(|env| -> jni::errors::Result<jint> {
            let Some(event_json) = read_arg(env, event_json) else {
                return Ok(-1);
            };
            let Some(event): Option<OsEvent> = parse_arg(env, &event_json) else {
                return Ok(-1);
            };
            let Some(engine) = require_engine(env) else {
                return Ok(-1);
            };
            let _ = engine.on_event(event);
            Ok(0)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
