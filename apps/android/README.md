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
`mattrax-android-<version>.apk`, alongside a signed AAB for Google Play.

### CI signing and Google Play secrets

Configure these repository secrets for production signing and publishing:

| Secret | Purpose |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | Base64-encoded upload keystore (.jks/.keystore). |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore password. |
| `ANDROID_KEY_ALIAS` | Upload key alias. |
| `ANDROID_KEY_PASSWORD` | Upload key password. |
| `ANDROID_PLAY_SERVICE_ACCOUNT_JSON_BASE64` | Base64-encoded Google Play service account JSON key. |

Both the APK and AAB are signed with the upload key. The workflow uploads the
AAB to Google Play on pushes to `main` (internal track) and on
`workflow_dispatch` when `publish_play_store` is true (choose `play_track`).
Publishing is skipped with a notice until the Play service account secret is
configured, and fails clearly if the release signing secrets are missing.

The native library from `crates/android-dm-jni` must be built for the target
ABI and placed at
`app/src/main/jniLibs/<abi>/libandroid_dm_jni.so` before packaging. Without
it the app still starts; the UI shows an `engine_unavailable` error from the
fallback snapshot instead of crashing.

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
  Work-profile commands execute in the profile process context, which is the
  profile-owner context. Device owner settings use the device context.
- A small app-private `EffectLedger` remembers concrete Android objects
  created by DPM calls (CA cert bytes, delegated packages, suspended apps,
  grant entries) so `dpmRelease` can undo them. It is not policy or
  enrollment state.
- Google Play Services and Play Store capability detection only uses
  `PackageManager` package names; no Google classes are imported by the core
  path. `googleAdapter` checks Play Services, then the adapter-enabled flag
  in the request/config, and only then reflectively loads an optional
  `app.mattrax.mdm.google.PlayEmmBackend`. Missing Play Services returns
  `play_services_missing`; disabled integration returns
  `managed_google_play_unavailable`; an enabled device without a packaged
  backend returns `unsupported_api`. Nothing silently succeeds.
- `installPackage` supports the engine's `self_hosted_apk` request: a local
  app-private `apk_path`, or an HTTPS `url` downloaded into app-private cache
  and checked against `checksum` before staging. Device owners request
  `USER_ACTION_NOT_REQUIRED`; other modes let Android show its confirmation
  activity. `managed_google_play` requests route through `GoogleAdapter` and
  fail explicitly when Play Services or the integration is unavailable.
- The background shell only starts Rust and forwards events:
  `MdmService` holds the ongoing foreground notification (dataSync type),
  registers package/profile/network receivers and starts the engine;
  `BootReceiver` forwards boot and app-update events; WorkManager jobs
  forward `periodic_tick` and `certificate_tick` (WorkManager's minimum
  periodic interval is 15 minutes, so shorter requested intervals are
  clamped). Rust owns the socket, timers and management logic.
- Backup is disabled for all domains (`allowBackup=false`,
  `fullBackupContent=false`, `dataExtractionRules` exclusions) and cleartext
  traffic is blocked in the manifest and network security config.
- No token, verifier, key or enrollment code is logged or placed in saved UI
  state. A `mattrax://enroll` admin/email link is held only in memory for the
  confirmation dialog; its summary string never includes the token. The raw
  URI is forwarded to Rust as `enroll_uri` only after the user confirms.
  Callback URIs are forwarded directly as `enroll_callback`.

## Enrollment and provisioning flows

- Email flow: setup screen submits `enroll_email`. The engine discovers the
  tenant and starts an authorization session immediately, so the snapshot can
  contain both `discovery` and `enrollment_in_progress`. The UI first shows
  the discovery results for confirmation (tenant, server, mode) and only opens
  the authorization WebView after the user confirms. The WebView uses a Custom
  Tabs fallback; `mattrax://enroll/callback` navigations are intercepted and
  forwarded as `enroll_callback`.
- Provisioning extras (`server`, `token`, `ca`, `mode`) are extracted from
  direct intent extras, `EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE` and
  `onProfileProvisioningComplete`, and forwarded as `enroll_provisioning`.
- Device owner role cannot be granted from inside an installed app: the UI
  states that Android provisioning and a factory reset (QR, zero-touch or
  managed Google Play) are required. `startProvisioning` can launch Android's
  managed-profile flow where allowed and otherwise reports an explicit
  unsupported reason.
- Unenroll is disabled with an explanation when `user_unenroll_allowed` is
  false in the snapshot.

## Implementation notes / assumptions beyond the contract text

The bridge contract fixes method signatures and top-level snapshot fields but
does not define the inner shapes of `discovery` and
`enrollment_in_progress`. The snapshot parser accepts common snake_case and
camelCase aliases (for example `authorization_url`/`authorizationUrl`,
`tenant_name`/`tenantName`, `supported_modes`/`supportedModes`) and does not
require extra fields. Rust remains authoritative for validation.

The contract has no separate discovery-confirmation intent. The Rust engine
currently starts an authorization session as part of `enroll_email`, so the
UI gates the WebView behind a local discovery confirmation screen rather than
starting a second session by resubmitting `enroll_email`. If discovery is
present without an enrollment session (for example after an earlier failure),
confirming the discovery screen retries `enroll_email` once.

Setting translations worth knowing:

- `usbFileTransferDisabled` uses `DevicePolicyManager.setUsbDataSignalingEnabled`
  on Android 12+ and `UserManager.DISALLOW_USB_FILE_TRANSFER` on Android 11.
- `bluetoothDisabled`, `tetheringDisabled` and `storage.disableDownload` use
  the closest DPM user restrictions (`DISALLOW_BLUETOOTH`,
  `DISALLOW_CONFIG_TETHERING`, `DISALLOW_INSTALL_UNKNOWN_SOURCES`).
  `wifiDisabled` combines `DISALLOW_CHANGE_WIFI_STATE` with the WIFI_ON
  global setting where DevicePolicyManager permits it.
- `wifi.networks` uses `WifiNetworkSuggestion` (OPEN, WPA2, WPA3,
  WPA2/WPA3 transition); WEP and enterprise configs report
  `unsupported_setting` rather than pretending to apply.
- `kiosk.lockTask` configures lock-task features; actually entering lock task
  requires a foreground allowlisted activity with `startLockTask()`.
- `encryptionPolicy` calls deprecated `setStorageEncryption` and reports
  `unsupported_setting` on release (registry marks it non-releasable).
- `management.playIntegrityEnabled` explicitly fails with
  `play_services_missing` without Play Services and `unsupported_api` when
  the optional Play Integrity integration is not packaged.

No changes were made to `docs/android-dm-bridge.md` or any Rust crate.
