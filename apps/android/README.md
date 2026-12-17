# Mattrax Android device management

Android shell around the Rust MDM engine described in `ANDROID_DM_PLAN.md`
and `docs/android-dm-bridge.md`. Rust owns enrollment, TLS/mTLS, sync, SSE,
declarations, policy evaluation and certificate lifecycle. Kotlin supplies
Android capabilities and renders the Rust snapshot.

## Build

Requirements:

- JDK 17+ (for example `/opt/homebrew/opt/openjdk@21`).
- Android SDK platform 35 and build-tools 35.0.0 (`ANDROID_HOME` or `local.properties`).
- Android NDK 27.2.12479018 and `cargo-ndk`.

```sh
export JAVA_HOME=/opt/homebrew/opt/openjdk@21
export ANDROID_HOME=$HOME/Library/Android/sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/27.2.12479018

cargo ndk --platform 30 \
  -t arm64-v8a -t armeabi-v7a -t x86_64 \
  -o apps/android/app/src/main/jniLibs \
  build --release --locked -p android-dm-jni

cd apps/android
./gradlew testDebugUnitTest
./gradlew assembleRelease
```

The native library must exist at
`app/src/main/jniLibs/<abi>/libandroid_dm_jni.so`. Without it the app starts
and shows `engine_unavailable` instead of crashing.

Release signing uses `ANDROID_KEYSTORE_FILE`, `ANDROID_KEYSTORE_PASSWORD`,
`ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`; when they are absent builds
fall back to debug signing. CI accepts `ANDROID_KEYSTORE_BASE64` and publishes
the signed APK/AAB. Google Play publishing additionally needs
`ANDROID_PLAY_SERVICE_ACCOUNT_JSON_BASE64`; uploads go to the internal track
on `main` and on `workflow_dispatch` when `publish_play_store` is true.

## Layout

```
app/src/main/java/app/mattrax/mdm/
  Engine.kt, EngineHost.kt      JNI object and lifecycle wrapper
  PlatformBridge.kt             @JvmStatic methods called by Rust
  KeystoreAdapter.kt            Keystore EC P-256 keys and signing
  DpmAdapter.kt                 typed DPM command execution/release
  DpmPureParsers.kt             pure value parsers covered by unit tests
  ManagementRole.kt             device_owner / work_profile / none
  NetworkAdapter.kt, DnsMessage.kt   resolver CNAME/A lookups + network state
  NotificationAdapter.kt        notification channels and posts
  ScheduleAdapter.kt, Workers.kt     WorkManager periodic/certificate jobs
  ProvisioningAdapter.kt, ProvisioningExtras.kt, ProvisioningIntentExtractor.kt
  GoogleAdapter.kt              capability-gated, reflection-isolated adapter
  PackageInstallerAdapter.kt, InstallResultReceiver.kt
  MdmService.kt, BootReceiver.kt, MdmDeviceAdminReceiver.kt
  MainActivity.kt               intent/URI routing and Compose host
  MdmViewModel.kt, Snapshot.kt  snapshot state holder and JSON parser
  MdmApp.kt                     setup/discovery/enrollment/enrolled UI
  EnrollUriInspector.kt, EnrollmentIntents.kt
  Json.kt                       shared JSON parsing and error helpers
app/src/test/java/...           unit tests for pure Kotlin helpers
app/src/main/res/xml/           device admin, backup and network config
```

## Bridge and architecture

- All management state comes from `nativeSnapshot()`; `MdmViewModel` polls it
  while the screen is visible. Compose never evaluates policies or certificates.
- `PlatformBridge` exposes every `docs/android-dm-bridge.md` method with
  `@JvmStatic`. Calls are short and never call back into Rust.
- Keystore keys prefer StrongBox, then TEE/software Keystore, and report the
  actual backing. Signing accepts SHA-256/384/512 ECDSA.
- DPM commands validate role and scope first and map failures to stable
  `unsupported_scope` / `unsupported_setting` / `unsupported_api` /
  `invalid_value` codes. `EffectLedger` records the concrete Android objects
  created by DPM so release can undo them; it is not policy state.
- Google Play capability checks only inspect package names. The optional
  `PlayEmmBackend` is loaded reflectively only when Play Services is present
  and the request enables the integration; failures stay explicit.
- `installPackage` supports app-private `apk_path` or an HTTPS `url` checked
  against `checksum`, staged through `PackageInstaller`. Device owners request
  `USER_ACTION_NOT_REQUIRED`; other roles show Android's confirmation.
- `MdmService` owns the foreground notification and forwards package, profile
  and network events. `BootReceiver` forwards boot/app-update events and
  `EngineTickWorker` forwards `periodic_tick` / `certificate_tick` (minimum
  15-minute WorkManager interval). Rust owns sockets, timers and management
  logic.
- Backup is disabled in all domains and cleartext traffic is blocked. No token,
  verifier, key or enrollment code is logged or placed in saved UI state.
  Enrollment links are held in memory until confirmed; callbacks are forwarded
  directly.

## Enrollment and provisioning flows

- Email setup submits `enroll_email`; discovery results are shown for
  confirmation before opening the authorization WebView. The WebView uses a
  Custom Tabs fallback and intercepts `mattrax://enroll/callback` as
  `enroll_callback`.
- Provisioning extras (`server`, `token`, `ca`, `mode`) come from direct
  intent extras, admin extras bundles and `onProfileProvisioningComplete`
  before being forwarded as `enroll_provisioning`.
- Device owner cannot be granted from inside the app; the UI directs users to
  Android provisioning and allows launching the managed-profile flow where
  supported. Unenroll is disabled when `user_unenroll_allowed` is false.
- Snapshot parsing accepts snake_case/camelCase aliases for discovery and
  enrollment fields; Rust remains authoritative. There is no separate
  discovery-confirmation intent, so the UI gates the WebView locally and
  retries `enroll_email` if discovery exists without an active session.

Setting notes:

- `usbFileTransferDisabled` uses `setUsbDataSignalingEnabled` on Android 12+ and
  `DISALLOW_USB_FILE_TRANSFER` on Android 11.
- `bluetoothDisabled`, `tetheringDisabled` and `storage.disableDownload` map to
  the closest user restrictions; `wifiDisabled` combines
  `DISALLOW_CHANGE_WIFI_STATE` with the WIFI_ON global setting.
- `wifi.networks` uses `WifiNetworkSuggestion` (OPEN, WPA2, WPA3, transition);
  WEP/enterprise report `unsupported_setting`.
- `encryptionPolicy` uses deprecated `setStorageEncryption` and cannot be
  released. `management.playIntegrityEnabled` fails explicitly while the
  optional integration is not packaged.
