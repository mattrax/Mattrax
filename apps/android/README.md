# Mattrax Android device management

Android shell around the Rust MDM engine described in `docs/android-dm-bridge.md`.
Rust owns enrollment, standard HTTPS with application-layer encrypted envelopes,
sync, SSE, declarations and policy evaluation. Kotlin supplies Android
capabilities and renders the Rust snapshot.

## Build

Requires JDK 17+ (for example `/opt/homebrew/opt/openjdk@21`), Android SDK
platform 36 with build-tools 36.0.0, NDK 27.2.12479018 and `cargo-ndk`.

```sh
export JAVA_HOME=/opt/homebrew/opt/openjdk@21 ANDROID_HOME=$HOME/Library/Android/sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/27.2.12479018
cargo ndk --platform 30 -t arm64-v8a -t armeabi-v7a -t x86_64 \
  -o apps/android/app/src/main/jniLibs build --release --locked -p android-dm-jni
cd apps/android && ./gradlew testDebugUnitTest assembleRelease
```

The native library lives at `app/src/main/jniLibs/<abi>/libandroid_dm_jni.so`;
without it the app starts and reports `engine_unavailable`. Release signing
uses `ANDROID_KEYSTORE_FILE`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`
and `ANDROID_KEY_PASSWORD`, falling back to debug signing when absent. The
release workflow reads `ANDROID_KEYSTORE_BASE64` and
`ANDROID_PLAY_SERVICE_ACCOUNT_JSON_BASE64` from the `release` environment,
attaches the signed APK/AAB to the GitHub Release and uploads the AAB to Google
Play: stable releases roll out on production and pre-releases go to internal
testing. The version code is derived from the release version (see
`.github/scripts/resolve-version.sh`), so each version can be uploaded once.

## Layout

```
app/src/main/java/app/mattrax/android/
  EngineHost.kt                 Engine, JNI, AppContext, MdmApplication, lifecycle
  Support.kt                    JSON/error helpers, ManagementRole, EffectLedger
  PlatformBridge.kt             @JvmStatic methods called by Rust
  KeystoreAdapter.kt            Keystore EC P-256 keys and signing
  DpmAdapter.kt, DpmPureParsers.kt   typed DPM execution and pure parsers
  NetworkAdapter.kt, DnsMessage.kt   DNS CNAME/A lookup and network state
  NotificationAdapter.kt        notification channels and posts
  ScheduleAdapter.kt            WorkManager periodic sync worker
  ProvisioningExtras.kt         provisioning allow-list and intent extractor
  ProvisioningAdapter.kt, GoogleAdapter.kt
  PackageInstallerAdapter.kt    self-hosted APK installs
  MdmService.kt, Receivers.kt   foreground service, boot/admin/install receivers
  MainActivity.kt, MdmViewModel.kt, Snapshot.kt, MdmApp.kt
  EnrollUriInspector.kt, EnrollmentIntents.kt
app/src/test/java/...           unit tests for pure Kotlin helpers
app/src/main/res/xml/           device admin, backup and network config
```

## Behavior

- All state comes from `nativeSnapshot()`; `MdmViewModel` polls while visible.
  `PlatformBridge` implements every method in `docs/android-dm-bridge.md`.
- Keystore prefers StrongBox, then TEE/software, and reports actual backing.
- DPM validates role/scope before applying and maps failures to stable error
  codes. `EffectLedger` records concrete Android objects for release.
- Google Play checks inspect package names only; the optional
  `PlayEmmBackend` loads reflectively when enabled and fails explicitly.
- `installPackage` accepts app-private `apk_path` or HTTPS `url` verified
  against `checksum`, staged through `PackageInstaller`.
- `PeriodicSyncWorker` forwards ticks to Rust.
- On Android 13+, notification permission is requested from an in-app card
  after enrollment rather than on startup; the foreground service still runs
  without it.
- Backup is disabled, cleartext traffic is blocked, and no token, verifier,
  key or enrollment code is logged or persisted in UI state.
- Enrollment links are inspected without exposing tokens, confirmed locally,
  then exchanged through the authorisation WebView or browser callback. Links
  name a tenant by its enrollment URL (`url`); provisioning extras
  (`url`, `key`, `mode`) are allow-listed.
