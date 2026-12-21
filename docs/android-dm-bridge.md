---
# Search title; the page heading below is what readers see.
title: "Android DM JNI bridge contract"
titleSuffix: "Mattrax Docs"
description: "The contract between the Mattrax Android engine, its JNI bindings and the device policy controller app. Change all three together."
---

# Android DM JNI and platform bridge contract

This file is the contract between `crates/android-dm-engine`, `crates/android-dm-jni`
and `apps/android`. Update all three together if it changes.

## Kotlin -> Rust JNI surface

Kotlin declares `object Engine` in package `app.mattrax.android` with these native methods:

```kotlin
external fun nativeStart(dataDir: String): Int
external fun nativeStop(): Int
external fun nativeSubmitIntent(intentJson: String): String
external fun nativeSnapshot(): String
external fun nativeOnEvent(eventJson: String): Int
```

Rust exports them from `crates/android-dm-jni` (cdylib) with JNI names:

- `Java_app_mattrax_android_Engine_nativeStart`
- `Java_app_mattrax_android_Engine_nativeStop`
- `Java_app_mattrax_android_Engine_nativeSubmitIntent`
- `Java_app_mattrax_android_Engine_nativeSnapshot`
- `Java_app_mattrax_android_Engine_nativeOnEvent`

All JSON is UTF-8. Returning `-1` / throwing a Java exception reports failure.

### Intents (Kotlin -> Rust)

```json
{"kind":"sync_now"}
{"kind":"unenroll"}
{"kind":"enroll_uri","uri":"mattrax://enroll?..."}
{"kind":"enroll_provisioning","extras":{"server":"...","token":"...","ca":"...","mode":"device_owner"}}
{"kind":"enroll_email","email":"alice@example.com","mode":"work_profile"}
{"kind":"enroll_callback","uri":"mattrax://enroll/callback?..."}
{"kind":"screen_opened"}
```

`nativeSubmitIntent` always returns a fresh snapshot JSON.

### OS events (Kotlin -> Rust)

```json
{"kind":"boot_completed"}
{"kind":"network_changed"}
{"kind":"package_changed","package":"com.example"}
{"kind":"profile_changed"}
{"kind":"periodic_tick"}
{"kind":"certificate_tick"}
```

### Snapshot (Rust -> Kotlin UI)

```json
{
  "enrolled": true,
  "server_url": "https://mdm.example",
  "tenant_name": "Acme",
  "tenant_id": "tnt_...",
  "device_id": "dev_...",
  "mode": "device_owner",
  "last_sync_at": "2026-01-01T00:00:00Z",
  "last_error": null,
  "last_error_detail": null,
  "sync_in_progress": false,
  "user_unenroll_allowed": true,
  "desired": [
    {"id": "pol_...:configuration", "token": "...", "state": "active"}
  ],
  "declarations": [
    {"id": "pol_...:activation", "token": "...", "state": "applied", "error": null}
  ],
  "certificate": {
    "alias": "dev-key-1",
    "backing": "strongbox",
    "expires_at": "2026-04-01T00:00:00Z"
  },
  "discovery": null,
  "enrollment_in_progress": null
}
```

`user_unenroll_allowed` reflects the evaluated
`management.userUnenrollDisabled` policy setting and is `true` when unset.

State strings for declarations: `inactive`, `active`, `applied`, `failed`,
`unsupported`, `released`. `failed` and `unsupported` carry a stable `error`
code or reason.

`last_error` is a stable machine-readable code. `last_error_detail` adds short
technical context for IT administrators, such as the DNS name that could not be
resolved or the server that returned an HTTP status. The Android UI turns the
pair into plain-language guidance while keeping both available as support
details.

## Rust -> Kotlin PlatformBridge

Kotlin declares `object PlatformBridge` in package `app.mattrax.android` with
`@JvmStatic` methods. Rust calls the static methods on class
`app/mattrax/android/PlatformBridge` through the cached `JavaVM` from its own
threads (attaching as daemon threads as needed). Each method is short and
never calls back into the engine.

| Kotlin method | Returns |
| --- | --- |
| `keystoreGenerate(alias: String, preferStrongBox: Boolean): String` | `{"public_key_der_b64":"...","backing":"strongbox"\|"tee"\|"software"}` |
| `keystoreSign(alias: String, dataB64: String, algorithm: String): String` | base64 DER signature; algorithm `SHA256withECDSA` |
| `keystorePublicKey(alias: String): String` | base64 SubjectPublicKeyInfo DER |
| `keystoreBacking(alias: String): String` | `strongbox` / `tee` / `software` |
| `keystoreDelete(alias: String)` | void |
| `managementRole(): String` | `device_owner` / `work_profile` / `none` |
| `deviceInfo(): String` | see below |
| `dpmApply(commandJson: String): String` | `{"ok":true,"observed":...}` or `{"ok":false,"code":"...","message":"..."}` |
| `dpmRelease(commandJson: String): String` | same |
| `deviceReboot(): String` | `{"ok":true}` or `{"ok":false,"code":"...","message":"..."}`; requires device owner |
| `deviceLock(): String` | same; device owner or profile owner |
| `deviceWipe(): String` | same; device owner factory resets, profile owner removes the work profile |
| `schedule(workJson: String)` | void |
| `notify(notificationJson: String)` | void |
| `dnsLookup(name: String): String` | `{"records":["..."]}` using Android resolver |
| `networkState(): String` | `{"online":true,"metered":false}` |
| `startProvisioning(json: String): String` | `{"ok":true}` or `{"ok":false,"unsupported":true,"reason":"..."}` |
| `googleAdapter(json: String): String` | `{"ok":true,...}` / `{"ok":false,"code":"play_services_missing"}` |
| `installPackage(json: String): String` | `{"ok":true,...}` / `{"ok":false,"unsupported":true,"code":"..."}` |

`deviceInfo` JSON:

```json
{
  "sdk_int": 34,
  "os_version": "14",
  "manufacturer": "Google",
  "model": "Pixel 8",
  "management_mode": "device_owner",
  "capabilities": ["play_services", "play_store", "strongbox", "package_installer"],
  "key_backing": "strongbox"
}
```

`dpmApply` JSON command. `setting` is a registry key from
`android-dm-policy`, `value` is the registry JSON value, `scope` is
`device` or `profile`:

```json
{
  "command_id": "unique-id",
  "scope": "device",
  "setting": "cameraDisabled",
  "value": true,
  "disruptive": false
}
```

`dpmRelease` JSON:

```json
{"command_id":"unique-id","scope":"device","setting":"cameraDisabled","restore":null}
```

`schedule` JSON:

```json
{"kind":"periodic_sync","interval_minutes":60}
{"kind":"certificate_renewal","at":"2026-01-01T00:00:00Z"}
```

`notify` JSON:

```json
{"id":"mattrax","title":"Mattrax","text":"Managed by Acme","ongoing":true}
```

Kotlin's DPM adapter must check role before applying; a device-wide setting in
work-profile mode returns `{"ok":false,"code":"unsupported_scope",...}`.
The device action calls follow the same role rules: `deviceReboot` requires
device owner, `deviceLock` works as device owner or profile owner, and
`deviceWipe` factory resets a device owner or removes a work profile. The Rust
engine checks the management role before sending an action, and Kotlin re-checks
the role before calling `DevicePolicyManager`.
No management logic lives in Kotlin: it executes typed commands and returns
results. All keys, aliases and values are validated in Rust.
