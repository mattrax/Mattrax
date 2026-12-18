//! JNI bridge for the Android device management engine.
//!
//! Kotlin's `app.mattrax.android.Engine` forwards lifecycle calls, intents and OS
//! events here. Rust calls the static `app.mattrax.android.PlatformBridge` methods
//! from its own threads, caching the `JavaVM` and attaching worker threads as
//! daemon threads through the `jni` crate.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use android_dm_engine::{
    DeviceInfo, DpmCommand, DpmReleaseCommand, DpmResult, DpmScope, Engine, GeneratedKey,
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
use serde::Deserialize;

fn bridge_error(message: impl Into<String>) -> PlatformError {
    PlatformError::new("platform_bridge", message)
}

fn bridge_jni_error(error: JniError) -> PlatformError {
    PlatformError::new("platform_bridge", error.to_string())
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

    fn call_no_arg(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let result = env
                .call_static_method(&self.class, method, signature, &[])
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }

    fn call_action(&self, method: &'static JNIStr) -> Result<(), PlatformError> {
        let raw = self.call_no_arg(method, jni_sig!("()Ljava/lang/String;"))?;
        let parsed: ActionResult =
            serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))?;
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

    fn call_str_arg(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        argument: &str,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(argument).map_err(bridge_jni_error)?;
            let result = env
                .call_static_method(&self.class, method, signature, &[JValue::from(&arg)])
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }

    fn call_void_str_arg(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        argument: &str,
    ) -> Result<(), PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(argument).map_err(bridge_jni_error)?;
            let _ = env
                .call_static_method(&self.class, method, signature, &[JValue::from(&arg)])
                .map_err(bridge_jni_error)?;
            Ok(())
        })
    }

    fn call_str_bool_arg(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        first: &str,
        second: bool,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(first).map_err(bridge_jni_error)?;
            let result = env
                .call_static_method(
                    &self.class,
                    method,
                    signature,
                    &[JValue::from(&arg), JValue::Bool(second)],
                )
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }

    fn call_two_str_and_str(
        &self,
        method: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        first: &str,
        second: &str,
        third: &str,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let a = env.new_string(first).map_err(bridge_jni_error)?;
            let b = env.new_string(second).map_err(bridge_jni_error)?;
            let c = env.new_string(third).map_err(bridge_jni_error)?;
            let result = env
                .call_static_method(
                    &self.class,
                    method,
                    signature,
                    &[JValue::from(&a), JValue::from(&b), JValue::from(&c)],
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
        let raw = self.call_str_bool_arg(
            jni_str!("keystoreGenerate"),
            jni_sig!("(Ljava/lang/String;Z)Ljava/lang/String;"),
            alias,
            prefer_strongbox,
        )?;
        let parsed: GenerateResponse =
            serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))?;
        let public_key_spki = decode_b64(&parsed.public_key_der_b64)?;
        let backing = KeyBacking::parse(&parsed.backing)
            .ok_or_else(|| bridge_error("unknown key backing from PlatformBridge"))?;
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
        let raw = self.call_two_str_and_str(
            jni_str!("keystoreSign"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            alias,
            &encode_b64(data),
            algorithm.as_str(),
        )?;
        decode_b64(&raw)
    }

    async fn keystore_public_key(&self, alias: &str) -> Result<Vec<u8>, PlatformError> {
        let raw = self.call_str_arg(
            jni_str!("keystorePublicKey"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            alias,
        )?;
        decode_b64(&raw)
    }

    async fn keystore_backing(&self, alias: &str) -> Result<KeyBacking, PlatformError> {
        let raw = self.call_str_arg(
            jni_str!("keystoreBacking"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            alias,
        )?;
        KeyBacking::parse(&raw)
            .ok_or_else(|| bridge_error("unknown key backing from PlatformBridge"))
    }

    async fn keystore_delete(&self, alias: &str) -> Result<(), PlatformError> {
        self.call_void_str_arg(
            jni_str!("keystoreDelete"),
            jni_sig!("(Ljava/lang/String;)V"),
            alias,
        )
    }

    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError> {
        let command_json =
            serde_json::to_string(command).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            jni_str!("dpmApply"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &command_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn dpm_release(&self, command: &DpmReleaseCommand) -> Result<DpmResult, PlatformError> {
        let command_json =
            serde_json::to_string(command).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            jni_str!("dpmRelease"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &command_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn management_role(&self) -> Result<ManagementRole, PlatformError> {
        let raw = self.call_no_arg(jni_str!("managementRole"), jni_sig!("()Ljava/lang/String;"))?;
        ManagementRole::parse(&raw)
            .ok_or_else(|| bridge_error("unknown management role from PlatformBridge"))
    }

    async fn device_info(&self) -> Result<DeviceInfo, PlatformError> {
        let raw = self.call_no_arg(jni_str!("deviceInfo"), jni_sig!("()Ljava/lang/String;"))?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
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
        let work_json =
            serde_json::to_string(work).map_err(|error| bridge_error(error.to_string()))?;
        self.call_void_str_arg(
            jni_str!("schedule"),
            jni_sig!("(Ljava/lang/String;)V"),
            &work_json,
        )
    }

    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError> {
        let notification_json =
            serde_json::to_string(notification).map_err(|error| bridge_error(error.to_string()))?;
        self.call_void_str_arg(
            jni_str!("notify"),
            jni_sig!("(Ljava/lang/String;)V"),
            &notification_json,
        )
    }

    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError> {
        let raw = self.call_str_arg(
            jni_str!("dnsLookup"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            name,
        )?;
        let parsed: DnsResponse =
            serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))?;
        Ok(parsed.records)
    }

    async fn network_state(&self) -> Result<NetworkState, PlatformError> {
        let raw = self.call_no_arg(jni_str!("networkState"), jni_sig!("()Ljava/lang/String;"))?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError> {
        let request_json =
            serde_json::to_string(request).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            jni_str!("startProvisioning"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &request_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn google_adapter(
        &self,
        request: &GoogleAdapterRequest,
    ) -> Result<GoogleAdapterResult, PlatformError> {
        let request_json =
            serde_json::to_string(request).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            jni_str!("googleAdapter"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &request_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn install_package(
        &self,
        request: &PackageInstallRequest,
    ) -> Result<PackageInstallResult, PlatformError> {
        let request_json =
            serde_json::to_string(request).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            jni_str!("installPackage"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &request_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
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

fn java_string(env: &mut Env<'_>, value: &str) -> jstring {
    match JString::from_str(env, value) {
        Ok(string) => string.into_raw(),
        Err(error) => {
            throw_java(
                env,
                jni_str!("java/lang/RuntimeException"),
                &error.to_string(),
            );
            std::ptr::null_mut()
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
            let data_dir: String = match data_dir.try_to_string(env) {
                Ok(value) => value,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/IllegalArgumentException"),
                        &error.to_string(),
                    );
                    return Ok(-1);
                }
            };
            let platform = match JniPlatform::new(env) {
                Ok(platform) => platform,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/RuntimeException"),
                        &error.to_string(),
                    );
                    return Ok(-1);
                }
            };
            let engine = match Engine::new(PathBuf::from(data_dir), platform) {
                Ok(engine) => engine,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/RuntimeException"),
                        &error.to_string(),
                    );
                    return Ok(-1);
                }
            };
            if let Err(error) = engine.start() {
                throw_java(
                    env,
                    jni_str!("java/lang/RuntimeException"),
                    &error.to_string(),
                );
                return Ok(-1);
            }
            match engine_slot().lock() {
                Ok(mut slot) => {
                    if let Some(previous) = slot.take() {
                        let _ = previous.stop();
                    }
                    *slot = Some(engine);
                    Ok(0)
                }
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/RuntimeException"),
                        &error.to_string(),
                    );
                    Ok(-1)
                }
            }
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
            let result = match engine_slot().lock() {
                Ok(mut slot) => match slot.take() {
                    Some(engine) => engine.stop(),
                    None => Ok(()),
                },
                Err(error) => Err(android_dm_engine::EngineError::new(
                    "engine_lock",
                    error.to_string(),
                )),
            };
            match result {
                Ok(()) => Ok(0),
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/RuntimeException"),
                        &error.to_string(),
                    );
                    Ok(-1)
                }
            }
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
            let intent_json: String = match intent_json.try_to_string(env) {
                Ok(value) => value,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/IllegalArgumentException"),
                        &error.to_string(),
                    );
                    return Ok(std::ptr::null_mut());
                }
            };
            let intent: Intent = match serde_json::from_str(&intent_json) {
                Ok(intent) => intent,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/IllegalArgumentException"),
                        &error.to_string(),
                    );
                    return Ok(std::ptr::null_mut());
                }
            };
            let Some(engine) = current_engine() else {
                throw_java(
                    env,
                    jni_str!("java/lang/IllegalStateException"),
                    "engine is not started",
                );
                return Ok(std::ptr::null_mut());
            };
            let snapshot = engine.submit_intent(intent);
            let json = match serde_json::to_string(&snapshot) {
                Ok(json) => json,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/RuntimeException"),
                        &error.to_string(),
                    );
                    return Ok(std::ptr::null_mut());
                }
            };
            Ok(java_string(env, &json))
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
            let json = match serde_json::to_string(&snapshot) {
                Ok(json) => json,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/RuntimeException"),
                        &error.to_string(),
                    );
                    return Ok(std::ptr::null_mut());
                }
            };
            Ok(java_string(env, &json))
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
            let event_json: String = match event_json.try_to_string(env) {
                Ok(value) => value,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/IllegalArgumentException"),
                        &error.to_string(),
                    );
                    return Ok(-1);
                }
            };
            let event: OsEvent = match serde_json::from_str(&event_json) {
                Ok(event) => event,
                Err(error) => {
                    throw_java(
                        env,
                        jni_str!("java/lang/IllegalArgumentException"),
                        &error.to_string(),
                    );
                    return Ok(-1);
                }
            };
            let Some(engine) = current_engine() else {
                throw_java(
                    env,
                    jni_str!("java/lang/IllegalStateException"),
                    "engine is not started",
                );
                return Ok(-1);
            };
            let _ = engine.on_event(event);
            Ok(0)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

// Keep the crate's direct serde_json/serde imports honest for type checks.
#[allow(dead_code)]
fn _json_types(value: &BTreeMap<String, serde_json::Value>) -> DpmScope {
    let _ = value;
    DpmScope::Device
}
