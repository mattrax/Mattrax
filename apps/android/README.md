# Mattrax Android device management

This is the Android shell around the Rust MDM engine described in
`ANDROID_DM_PLAN.md` and `docs/android-dm-bridge.md`. The Rust engine owns
enrollment, TLS/mTLS, sync, SSE, declarations, policy evaluation and
certificate lifecycle. Kotlin supplies Android capabilities and renders the
Rust snapshot.

## Build

Requirements:

- JDK 17 or newer (for example `/opt/homebrew/opt/openjdk@21`; set
  `JAVA_HOME` if `/usr/bin/java` is only the macOS stub).
- Android SDK with platform 35 and build-tools 35.0.0. Set `ANDROID_HOME`
  (or create `local.properties` with `sdk.dir=...`).
- Android NDK 27.2.12479018 and `cargo-ndk` for the Rust JNI library.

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

The release build is signed from `ANDROID_KEYSTORE_FILE`,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and
`ANDROID_KEY_PASSWORD` when all four are set. Without them it falls back to
the standard debug signing config so local and pull-request builds remain
installable. The CI workflow additionally accepts the keystore as
`ANDROID_KEYSTORE_BASE64` and publishes the signed release APK as the
`android` workflow artifact and as a GitHub Release asset
`mattrax-android-<version>.apk`.

Without the native library the app still starts; the UI shows an
`engine_unavailable` error from the fallback snapshot instead of crashing.

## Layout

```
app/src/main/java/app/mattrax/mdm/
  Engine.kt                     JNI object (loads libandroid_dm_jni)
  EngineHost.kt                 lifecycle wrapper used by the shell
  PlatformBridge.kt             @JvmStatic methods called by Rust
  KeystoreAdapter.kt            Android Keystore EC P-256 keys and signing
  DpmAdapter.kt                 typed DPM command execution/release
  DpmPureParsers.kt             pure value parsers covered by unit tests
  ManagementRole.kt             device_owner / work_profile / none
  NetworkAdapter.kt             Android resolver CNAME/A lookups + network state
  DnsMessage.kt                 pure DNS wire helpers
  NotificationAdapter.kt        notification channels and posts
  ScheduleAdapter.kt            WorkManager periodic/certificate jobs
  Workers.kt                    jobs that start Rust and forward ticks
  ProvisioningAdapter.kt        Android provisioning flow hand-off
  ProvisioningExtras.kt         pure provisioning allow-list
  ProvisioningIntentExtractor.kt Android intent/bundle extraction
  GoogleAdapter.kt              capability-gated, reflection-isolated adapter
  PackageInstallerAdapter.kt    self-hosted APK PackageInstaller sessions
  InstallResultReceiver.kt      PackageInstaller result/user-action receiver
  MdmService.kt                 foreground service and OS event forwarding
  BootReceiver.kt               boot / app-update event receiver
  MdmDeviceAdminReceiver.kt     required DeviceAdminReceiver
  MainActivity.kt               intent/URI routing and Compose host
  MdmViewModel.kt               snapshot state holder and intent submitter
  Snapshot.kt                   snapshot JSON parser
  MdmApp.kt                     Compose setup/discovery/enrollment/enrolled UI
  EnrollUriInspector.kt            pure URI classification for UI confirmation
  EnrollmentIntents.kt          exact bridge intent JSON builders
app/src/test/java/...           unit tests for pure Kotlin helpers
app/src/main/res/xml/           device admin, backup and network config
```

## Bridge and architecture

- `Engine` exposes the five JNI methods from the bridge contract. All
  management state comes from `nativeSnapshot()`; `MdmViewModel` stores the
  latest parsed snapshot and polls it while the screen is visible. Compose
  never evaluates policies or certificates.
- `PlatformBridge` exposes every method in `docs/android-dm-bridge.md` with
  `@JvmStatic`. Each call is short and does not call back into Rust.
- Keystore keys are generated StrongBox-first, then default Keystore
  (TEE where available, otherwise software-backed Keystore), and report the
  actual security level. Signing accepts `SHA256withECDSA` (and SHA-384/512).
- DPM commands check the actual role before running. Device-scope commands in
  work-profile mode and device-owner-only settings return
  `unsupported_scope`. Unknown settings return `unsupported_setting`, API
  gaps return `unsupported_api`, and invalid values return `invalid_value`.
