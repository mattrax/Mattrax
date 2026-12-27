//! JNI bridge for the Android device management engine.
//!
//! Kotlin's `app.mattrax.android.Engine` forwards lifecycle calls, intents and OS
//! events here. Rust calls the static `app.mattrax.android.PlatformBridge` methods
//! from its own threads, caching the `JavaVM` and attaching worker threads as
//! daemon threads through the `jni` crate.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use android_dm_engine::{
    DeviceInfo, DpmCommand, DpmReleaseCommand, DpmResult, Engine, GeneratedKey,
    GoogleAdapterRequest, GoogleAdapterResult, Intent, KeyBacking, ManagementRole, NetworkState,
    Notification, OsEvent, PackageInstallRequest, PackageInstallResult, Platform, PlatformError,
    ProvisioningRequest, ProvisioningResult, ScheduledWork, SigningAlgorithm,
};
use android_dm_protocol::inspect_enroll_uri;
use jni::errors::{Error as JniError, ThrowRuntimeExAndDefault};
use jni::objects::{Global, JClass, JObject, JString, JValue, JValueOwned};
use jni::signature::MethodSignature;
use jni::strings::{JNIStr, JNIString};
use jni::sys::{jint, jstring};
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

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

/// The JavaVM and cached PlatformBridge class, used from engine threads.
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
        let string = JString::cast_local(env, object).map_err(bridge_jni_error)?;
        string.try_to_string(env).map_err(bridge_jni_error)
    }

    fn call_no_arg(&self, method: &'static JNIStr) -> Result<String, PlatformError> {
        self.call_strings(
            method,
            jni_sig!("()Ljava/lang/String;"),
            &[],
            Self::read_string,
        )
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

    /// Call a static PlatformBridge method whose arguments are all strings and
    /// convert its return value with `read`.
    fn call_strings<T>(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        arguments: &[&str],
        read: impl FnOnce(&mut Env<'_>, JValueOwned) -> Result<T, PlatformError>,
    ) -> Result<T, PlatformError> {
        self.attach(|env| {
            let strings = arguments
                .iter()
                .map(|argument| env.new_string(argument).map_err(bridge_jni_error))
                .collect::<Result<Vec<_>, _>>()?;
            let values = strings.iter().map(JValue::from).collect::<Vec<_>>();
            let result = env
                .call_static_method(&self.class, method, signature, &values)
                .map_err(bridge_jni_error)?;
            read(env, result)
        })
    }

    /// Call a `(String) -> String` PlatformBridge method.
    fn call_str_arg(
        &self,
        method: &'static JNIStr,
        argument: &str,
    ) -> Result<String, PlatformError> {
        self.call_strings(
            method,
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &[argument],
            Self::read_string,
        )
    }

    /// Call a `(String) -> void` PlatformBridge method.
    fn call_void_str_arg(
        &self,
        method: &'static JNIStr,
        argument: &str,
    ) -> Result<(), PlatformError> {
        self.call_strings(
            method,
            jni_sig!("(Ljava/lang/String;)V"),
            &[argument],
            |_, _| Ok(()),
        )
    }

    /// Call a `(String) -> String` PlatformBridge method with a JSON request
    /// and parse its JSON response.
    fn call_json<T: DeserializeOwned>(
        &self,
        method: &'static JNIStr,
        request: &impl Serialize,
    ) -> Result<T, PlatformError> {
        from_json(&self.call_str_arg(method, &to_json(request)?)?)
    }

    fn call_str_bool_arg(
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
        let raw = self.call_str_bool_arg(jni_str!("keystoreGenerate"), alias, prefer_strongbox)?;
        let parsed: GenerateResponse = from_json(&raw)?;
        let public_key_spki = decode_b64(&parsed.public_key_der_b64)?;
        let backing = parse_backing(&parsed.backing)?;
        Ok(GeneratedKey {
            public_key_spki,
            backing,
        })
    }

    async fn keystore_sign(
        &self,
        alias: &str,
        data: &[u8],
        algorithm: SigningAlgorithm,
    ) -> Result<Vec<u8>, PlatformError> {
        let raw = self.call_strings(
            jni_str!("keystoreSign"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            &[alias, &encode_b64(data), algorithm.as_str()],
            Self::read_string,
        )?;
        decode_b64(&raw)
    }

    async fn keystore_public_key(&self, alias: &str) -> Result<Vec<u8>, PlatformError> {
        decode_b64(&self.call_str_arg(jni_str!("keystorePublicKey"), alias)?)
    }

    async fn keystore_backing(&self, alias: &str) -> Result<KeyBacking, PlatformError> {
        parse_backing(&self.call_str_arg(jni_str!("keystoreBacking"), alias)?)
    }

    async fn keystore_delete(&self, alias: &str) -> Result<(), PlatformError> {
        self.call_void_str_arg(jni_str!("keystoreDelete"), alias)
    }

    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError> {
        self.call_json(jni_str!("dpmApply"), command)
    }

    async fn dpm_release(&self, command: &DpmReleaseCommand) -> Result<DpmResult, PlatformError> {
        self.call_json(jni_str!("dpmRelease"), command)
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
        self.call_void_str_arg(jni_str!("schedule"), &to_json(work)?)
    }

    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError> {
        self.call_void_str_arg(jni_str!("notify"), &to_json(notification)?)
    }

    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError> {
        let raw = self.call_str_arg(jni_str!("dnsLookup"), name)?;
        let parsed: DnsResponse = from_json(&raw)?;
        Ok(parsed.records)
    }

    async fn network_state(&self) -> Result<NetworkState, PlatformError> {
        from_json(&self.call_no_arg(jni_str!("networkState"))?)
    }

    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError> {
        self.call_json(jni_str!("startProvisioning"), request)
    }

    async fn google_adapter(
        &self,
        request: &GoogleAdapterRequest,
    ) -> Result<GoogleAdapterResult, PlatformError> {
        self.call_json(jni_str!("googleAdapter"), request)
    }

    async fn install_package(
        &self,
        request: &PackageInstallRequest,
    ) -> Result<PackageInstallResult, PlatformError> {
        self.call_json(jni_str!("installPackage"), request)
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "the JNI shell holds its one engine handle behind a std lock, outside the simulated world"
)]
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

fn current_engine() -> Option<Engine> {
    ENGINE.lock().ok().and_then(|guard| guard.clone())
}

fn throw_java(env: &mut Env<'_>, class: &JNIStr, message: &str) {
    let _ = env.throw_new(class, JNIString::new(message));
}

fn throw_runtime(env: &mut Env<'_>, message: &str) {
    throw_java(env, jni_str!("java/lang/RuntimeException"), message);
}

fn throw_illegal_argument(env: &mut Env<'_>, message: &str) {
    throw_java(env, jni_str!("java/lang/IllegalArgumentException"), message);
}

fn java_string(env: &mut Env<'_>, value: &str) -> jstring {
    match JString::from_str(env, value) {
        Ok(string) => string.into_raw(),
        Err(error) => {
            throw_runtime(env, &error.to_string());
            std::ptr::null_mut()
        }
    }
}

/// Run a JNI entry point, turning a pending JNI error into a Java
/// `RuntimeException` and the default return value.
fn enter_jni<T: Default>(
    mut unowned_env: EnvUnowned<'_>,
    body: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<T>,
) -> T {
    unowned_env
        .with_env(body)
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// Read a JSON string argument, throwing `IllegalArgumentException` when it
/// is not a valid string or does not parse.
fn read_json_arg<T: DeserializeOwned>(env: &mut Env<'_>, value: JString<'_>) -> Option<T> {
    let raw = match value.try_to_string(env) {
        Ok(raw) => raw,
        Err(error) => {
            throw_illegal_argument(env, &error.to_string());
            return None;
        }
    };
    match serde_json::from_str(&raw) {
        Ok(value) => Some(value),
        Err(error) => {
            throw_illegal_argument(env, &error.to_string());
            None
        }
    }
}

/// The running engine, throwing `IllegalStateException` when there is none.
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

/// Map a lifecycle result to the `0`/`-1` status Kotlin expects, throwing
/// `RuntimeException` on failure.
fn status_result(env: &mut Env<'_>, result: Result<(), String>) -> jint {
    match result {
        Ok(()) => 0,
        Err(error) => {
            throw_runtime(env, &error);
            -1
        }
    }
}

/// Serialise a value into a Java string, throwing `RuntimeException` and
/// returning null on failure.
fn json_string(env: &mut Env<'_>, value: &impl Serialize) -> jstring {
    match serde_json::to_string(value) {
        Ok(json) => java_string(env, &json),
        Err(error) => {
            throw_runtime(env, &error.to_string());
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeStart<'caller>(
    unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    data_dir: JString<'caller>,
) -> jint {
    enter_jni(unowned_env, |env| {
        let data_dir: String = match data_dir.try_to_string(env) {
            Ok(value) => value,
            Err(error) => {
                throw_illegal_argument(env, &error.to_string());
                return Ok(-1);
            }
        };
        let result = (|| {
            let platform = JniPlatform::new(env).map_err(|error| error.to_string())?;
            let engine = Engine::new(PathBuf::from(data_dir), platform)
                .map_err(|error| error.to_string())?;
            engine.start().map_err(|error| error.to_string())?;
            let mut slot = ENGINE.lock().map_err(|error| error.to_string())?;
            if let Some(previous) = slot.take() {
                let _ = previous.stop();
            }
            *slot = Some(engine);
            Ok(())
        })();
        Ok(status_result(env, result))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeStop<'caller>(
    unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
) -> jint {
    enter_jni(unowned_env, |env| {
        let result = match ENGINE.lock() {
            Ok(mut slot) => match slot.take() {
                Some(engine) => engine.stop(),
                None => Ok(()),
            },
            Err(error) => Err(android_dm_engine::EngineError::new(
                "engine_lock",
                error.to_string(),
            )),
        };
        Ok(status_result(
            env,
            result.map_err(|error| error.to_string()),
        ))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeSubmitIntent<'caller>(
    unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    intent_json: JString<'caller>,
) -> jstring {
    enter_jni(unowned_env, |env| {
        let Some(intent) = read_json_arg::<Intent>(env, intent_json) else {
            return Ok(std::ptr::null_mut());
        };
        let Some(engine) = require_engine(env) else {
            return Ok(std::ptr::null_mut());
        };
        Ok(json_string(env, &engine.submit_intent(intent)))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeSnapshot<'caller>(
    unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
) -> jstring {
    enter_jni(unowned_env, |env| {
        let snapshot = current_engine()
            .map(|engine| engine.snapshot())
            .unwrap_or_default();
        Ok(json_string(env, &snapshot))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeInspectEnrollUri<'caller>(
    unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    uri: JString<'caller>,
) -> jstring {
    enter_jni(unowned_env, |env| {
        let raw = match uri.try_to_string(env) {
            Ok(raw) => raw,
            Err(error) => {
                throw_illegal_argument(env, &error.to_string());
                return Ok(std::ptr::null_mut());
            }
        };
        Ok(json_string(env, &inspect_enroll_uri(&raw)))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeOnEvent<'caller>(
    unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    event_json: JString<'caller>,
) -> jint {
    enter_jni(unowned_env, |env| {
        let Some(event) = read_json_arg::<OsEvent>(env, event_json) else {
            return Ok(-1);
        };
        let Some(engine) = require_engine(env) else {
            return Ok(-1);
        };
        let _ = engine.on_event(event);
        Ok(0)
    })
}
