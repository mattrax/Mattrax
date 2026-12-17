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
use jni::JNIEnv;
use jni::JavaVM;
use jni::errors::Error as JniError;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jint, jstring};
use serde::Deserialize;

const PLATFORM_BRIDGE_CLASS: &str = "app/mattrax/android/PlatformBridge";

fn bridge_error(message: impl Into<String>) -> PlatformError {
    PlatformError::new("platform_bridge", message)
}

fn bridge_jni_error(error: JniError) -> PlatformError {
    PlatformError::new("platform_bridge", error.to_string())
}

/// The JavaVM and cached PlatformBridge class, used from engine threads.
struct JniPlatform {
    vm: JavaVM,
    class: GlobalRef,
}

impl JniPlatform {
    fn new(env: &mut JNIEnv) -> Result<Arc<Self>, PlatformError> {
        let vm = env.get_java_vm().map_err(bridge_jni_error)?;
        let class = env
            .find_class(PLATFORM_BRIDGE_CLASS)
            .map_err(bridge_jni_error)?;
        let class = env.new_global_ref(class).map_err(bridge_jni_error)?;
        Ok(Arc::new(Self { vm, class }))
    }

    fn attach<T>(
        &self,
        callback: impl FnOnce(&mut JNIEnv) -> Result<T, PlatformError>,
    ) -> Result<T, PlatformError> {
        let mut env = self
            .vm
            .attach_current_thread_as_daemon()
            .map_err(bridge_jni_error)?;
        callback(&mut env)
    }

    fn read_string(env: &mut JNIEnv, value: JValueOwned) -> Result<String, PlatformError> {
        let object = value.l().map_err(bridge_jni_error)?;
        let string = JString::from(object);
        let rust: String = env.get_string(&string).map_err(bridge_jni_error)?.into();
        Ok(rust)
    }

    fn class_object(&self) -> JClass<'static> {
        // The global reference keeps the class alive for the JVM lifetime.
        unsafe { JClass::from_raw(self.class.as_obj().as_raw()) }
    }

    fn call_no_arg(&self, method: &str, signature: &str) -> Result<String, PlatformError> {
        self.attach(|env| {
            let class = self.class_object();
            let result = env
                .call_static_method(class, method, signature, &[])
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }

    fn call_str_arg(
        &self,
        method: &str,
        signature: &str,
        argument: &str,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(argument).map_err(bridge_jni_error)?;
            let class = self.class_object();
            let result = env
                .call_static_method(class, method, signature, &[JValue::Object(&arg)])
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }

    fn call_void_str_arg(
        &self,
        method: &str,
        signature: &str,
        argument: &str,
    ) -> Result<(), PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(argument).map_err(bridge_jni_error)?;
            let class = self.class_object();
            let _ = env
                .call_static_method(class, method, signature, &[JValue::Object(&arg)])
                .map_err(bridge_jni_error)?;
            Ok(())
        })
    }

    fn call_str_bool_arg(
        &self,
        method: &str,
        signature: &str,
        first: &str,
        second: bool,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let arg = env.new_string(first).map_err(bridge_jni_error)?;
            let class = self.class_object();
            let result = env
                .call_static_method(
                    class,
                    method,
                    signature,
                    &[JValue::Object(&arg), JValue::Bool(u8::from(second))],
                )
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }

    fn call_two_str_and_str(
        &self,
        method: &str,
        signature: &str,
        first: &str,
        second: &str,
        third: &str,
    ) -> Result<String, PlatformError> {
        self.attach(|env| {
            let a = env.new_string(first).map_err(bridge_jni_error)?;
            let b = env.new_string(second).map_err(bridge_jni_error)?;
            let c = env.new_string(third).map_err(bridge_jni_error)?;
            let class = self.class_object();
            let result = env
                .call_static_method(
                    class,
                    method,
                    signature,
                    &[JValue::Object(&a), JValue::Object(&b), JValue::Object(&c)],
                )
                .map_err(bridge_jni_error)?;
            Self::read_string(env, result)
        })
    }
}

use jni::objects::JValueOwned;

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

#[async_trait::async_trait]
impl Platform for JniPlatform {
    async fn keystore_generate(
        &self,
        alias: &str,
        prefer_strongbox: bool,
    ) -> Result<GeneratedKey, PlatformError> {
        let raw = self.call_str_bool_arg(
            "keystoreGenerate",
            "(Ljava/lang/String;Z)Ljava/lang/String;",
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
            "keystoreSign",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            alias,
            &encode_b64(data),
            algorithm.as_str(),
        )?;
        decode_b64(&raw)
    }

    async fn keystore_public_key(&self, alias: &str) -> Result<Vec<u8>, PlatformError> {
        let raw = self.call_str_arg(
            "keystorePublicKey",
            "(Ljava/lang/String;)Ljava/lang/String;",
            alias,
        )?;
        decode_b64(&raw)
    }

    async fn keystore_backing(&self, alias: &str) -> Result<KeyBacking, PlatformError> {
        let raw = self.call_str_arg(
            "keystoreBacking",
            "(Ljava/lang/String;)Ljava/lang/String;",
            alias,
        )?;
        KeyBacking::parse(&raw)
            .ok_or_else(|| bridge_error("unknown key backing from PlatformBridge"))
    }

    async fn keystore_delete(&self, alias: &str) -> Result<(), PlatformError> {
        self.call_void_str_arg("keystoreDelete", "(Ljava/lang/String;)V", alias)
    }

    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError> {
        let command_json =
            serde_json::to_string(command).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            "dpmApply",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &command_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn dpm_release(&self, command: &DpmReleaseCommand) -> Result<DpmResult, PlatformError> {
        let command_json =
            serde_json::to_string(command).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            "dpmRelease",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &command_json,
        )?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn management_role(&self) -> Result<ManagementRole, PlatformError> {
        let raw = self.call_no_arg("managementRole", "()Ljava/lang/String;")?;
        ManagementRole::parse(&raw)
            .ok_or_else(|| bridge_error("unknown management role from PlatformBridge"))
    }

    async fn device_info(&self) -> Result<DeviceInfo, PlatformError> {
        let raw = self.call_no_arg("deviceInfo", "()Ljava/lang/String;")?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn schedule(&self, work: &ScheduledWork) -> Result<(), PlatformError> {
        let work_json =
            serde_json::to_string(work).map_err(|error| bridge_error(error.to_string()))?;
        self.call_void_str_arg("schedule", "(Ljava/lang/String;)V", &work_json)
    }

    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError> {
        let notification_json =
            serde_json::to_string(notification).map_err(|error| bridge_error(error.to_string()))?;
        self.call_void_str_arg("notify", "(Ljava/lang/String;)V", &notification_json)
    }

    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError> {
        let raw = self.call_str_arg("dnsLookup", "(Ljava/lang/String;)Ljava/lang/String;", name)?;
        let parsed: DnsResponse =
            serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))?;
        Ok(parsed.records)
    }

    async fn network_state(&self) -> Result<NetworkState, PlatformError> {
        let raw = self.call_no_arg("networkState", "()Ljava/lang/String;")?;
        serde_json::from_str(&raw).map_err(|error| bridge_error(error.to_string()))
    }

    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError> {
        let request_json =
            serde_json::to_string(request).map_err(|error| bridge_error(error.to_string()))?;
        let raw = self.call_str_arg(
            "startProvisioning",
            "(Ljava/lang/String;)Ljava/lang/String;",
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
            "googleAdapter",
            "(Ljava/lang/String;)Ljava/lang/String;",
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
            "installPackage",
            "(Ljava/lang/String;)Ljava/lang/String;",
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

fn throw_java(env: &mut JNIEnv, class: &str, message: &str) {
    let _ = env.throw_new(class, message);
}

fn java_string<'local>(env: &mut JNIEnv<'local>, value: &str) -> JString<'local> {
    match env.new_string(value) {
        Ok(string) => string,
        Err(error) => {
            throw_java(env, "java/lang/RuntimeException", &error.to_string());
            JString::default()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeStart(
    mut env: JNIEnv,
    _this: JObject,
    data_dir: JString,
) -> jint {
    let data_dir: String = match env.get_string(&data_dir) {
        Ok(value) => value.into(),
        Err(error) => {
            throw_java(
                &mut env,
                "java/lang/IllegalArgumentException",
                &error.to_string(),
            );
            return -1;
        }
    };
    let platform = match JniPlatform::new(&mut env) {
        Ok(platform) => platform,
        Err(error) => {
            throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
            return -1;
        }
    };
    let engine = match Engine::new(PathBuf::from(data_dir), platform) {
        Ok(engine) => engine,
        Err(error) => {
            throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
            return -1;
        }
    };
    if let Err(error) = engine.start() {
        throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
        return -1;
    }
    match engine_slot().lock() {
        Ok(mut slot) => {
            if let Some(previous) = slot.take() {
                let _ = previous.stop();
            }
            *slot = Some(engine);
            0
        }
        Err(error) => {
            throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeStop(
    mut env: JNIEnv,
    _this: JObject,
) -> jint {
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
        Ok(()) => 0,
        Err(error) => {
            throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeSubmitIntent(
    mut env: JNIEnv,
    _this: JObject,
    intent_json: JString,
) -> jstring {
    let intent_json: String = match env.get_string(&intent_json) {
        Ok(value) => value.into(),
        Err(error) => {
            throw_java(
                &mut env,
                "java/lang/IllegalArgumentException",
                &error.to_string(),
            );
            return std::ptr::null_mut();
        }
    };
    let intent: Intent = match serde_json::from_str(&intent_json) {
        Ok(intent) => intent,
        Err(error) => {
            throw_java(
                &mut env,
                "java/lang/IllegalArgumentException",
                &error.to_string(),
            );
            return std::ptr::null_mut();
        }
    };
    let Some(engine) = current_engine() else {
        throw_java(
            &mut env,
            "java/lang/IllegalStateException",
            "engine is not started",
        );
        return std::ptr::null_mut();
    };
    let snapshot = engine.submit_intent(intent);
    let json = match serde_json::to_string(&snapshot) {
        Ok(json) => json,
        Err(error) => {
            throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
            return std::ptr::null_mut();
        }
    };
    let output = java_string(&mut env, &json);
    output.into_raw()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeSnapshot(
    mut env: JNIEnv,
    _this: JObject,
) -> jstring {
    let snapshot = current_engine()
        .map(|engine| engine.snapshot())
        .unwrap_or_default();
    let json = match serde_json::to_string(&snapshot) {
        Ok(json) => json,
        Err(error) => {
            throw_java(&mut env, "java/lang/RuntimeException", &error.to_string());
            return std::ptr::null_mut();
        }
    };
    let output = java_string(&mut env, &json);
    output.into_raw()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_mattrax_android_Engine_nativeOnEvent(
    mut env: JNIEnv,
    _this: JObject,
    event_json: JString,
) -> jint {
    let event_json: String = match env.get_string(&event_json) {
        Ok(value) => value.into(),
        Err(error) => {
            throw_java(
                &mut env,
                "java/lang/IllegalArgumentException",
                &error.to_string(),
            );
            return -1;
        }
    };
    let event: OsEvent = match serde_json::from_str(&event_json) {
        Ok(event) => event,
        Err(error) => {
            throw_java(
                &mut env,
                "java/lang/IllegalArgumentException",
                &error.to_string(),
            );
            return -1;
        }
    };
    let Some(engine) = current_engine() else {
        throw_java(
            &mut env,
            "java/lang/IllegalStateException",
            "engine is not started",
        );
        return -1;
    };
    let _ = engine.on_event(event);
    0
}

// Keep the crate's direct serde_json/serde imports honest for type checks.
#[allow(dead_code)]
fn _json_types(value: &BTreeMap<String, serde_json::Value>) -> DpmScope {
    let _ = value;
    DpmScope::Device
}
