---
# Search title; the page heading below is what readers see.
title: "Open-source Android device management"
titleSuffix: "Mattrax Docs"
description: "How Mattrax manages Android devices: an open-source device policy controller, a Rust policy engine and application-layer encrypted management transport."
---

# Android device management

Mattrax manages Android devices with a device policy controller (DPC) in
`apps/android`, a Rust runtime in `crates/android-dm-engine`, shared policy and
declaration crates, application-layer encrypted device routes on the main
server port and admin API/CLI routes.

## Crates

| Crate | Purpose |
| --- | --- |
| `crates/android-dm-policy` | Policy documents, setting registry, merge rules, versioned condition predicates and conflict audit. |
| `crates/android-dm-declarations` | Immutable configuration, activation and management declarations; manifests and tokens; status reports; compilation. |
| `crates/android-dm-protocol` | Versioned wire types, discovery document, `mattrax://enroll` URI parser and SSE frames. |
| `crates/android-dm-engine` | Device runtime: standard HTTPS, application-layer envelope encryption, sync, manifest cache, policy evaluation, SSE, commands and persistence. |
| `crates/android-dm-jni` | JNI glue between the Rust runtime and the Kotlin app. |
| `apps/android` | Compose UI shell, DPC receiver, foreground service, provisioning and platform adapters. |

## Configuration

Android enrollment is enabled when `tenant.android.enrollment` is present in
the active deployment:

```yaml
tenant:
  name: Acme School Inc.
  android:
    enrollment:
      mode: device_owner      # device_owner or work_profile; defaults to device_owner
      token_ttl_minutes: 15   # optional default token lifetime
```

The management mode and default token lifetime come from this block rather than
from each enrollment request. A request can still override the lifetime.

## Deployment and policies

Android policies are files referenced from the tenant configuration:

```yaml
policies:
  - policies/hello_android.yaml
```

`mttx validate` and deployment creation validate them with the shared
`android-dm-policy` crate. When a deployment is created the server compiles
the policies into declarations, stores them under
`tenants/<tenant>/android/`, records the manifest in the depot and associates
it with the deployment. Conflicting settings that can both be active refuse
publication; conditions that are provably disjoint may set different values.

Bundles of active declarations combine using explicit registry rules:
disabling flags win, password length takes the maximum, timeouts the minimum,
denylists/blocked packages union, allowlists intersect (empty intersection is a
conflict), Wi-Fi networks and delegated grants union with per-identity conflict,
and schedules/always-on VPN/global proxy conflict unless equal.

Mattrax-defined settings in the `management` area control the app and runtime
rather than Android's device policy manager. Setting
`management.userUnenrollDisabled: true` prevents the device user from
unenrolling it from the app; when no active policy sets it, user-initiated
unenroll is allowed. Like other settings it supports conditions and merges
most-restrictively across policies.

## Server configuration

Android management uses the same HTTP server and port as the API and web UI
(`MATTRAX_LISTEN_ADDR`, default `0.0.0.0:9005`). Put a standard HTTPS reverse
proxy in front of it and set `MATTRAX_PUBLIC_URL` to that public HTTPS origin.
No extra Android ports or custom certificate authority are required.

The server generates a P-256 management encryption key once and stores its
private key encrypted with `MATTRAX_SECRET_KEY`. Devices authenticate with a
P-256 signing key in Android Keystore registered during enrollment. Every
post-enrollment request is wrapped in an authenticated encrypted envelope:
per-request ephemeral P-256 ECDH with the server management key, HKDF-SHA256,
XChaCha20-Poly1305 and an ECDSA signature from the device key. Responses and
SSE frames are encrypted with the derived response key.

Environment variables:

- `MATTRAX_PUBLIC_URL` — public HTTPS origin used in enrollment links, discovery
  and management URLs.
- `MATTRAX_SECRET_KEY` — encrypts the server management key and other secrets
  at rest.

Device identity keys do not expire. Revoking or unenrolling a device stops it
from syncing; re-enrolling creates a new identity. The background worker keeps
the management key available and cleans expired enrollment material.

## Admin API and CLI

- `GET /api/v1/tenants/{tenant}/devices` — paginated, filterable device summaries across Android and Apple, including each device's actions.
- `GET /api/v1/tenants/{tenant}/devices/{device}` — facts, declaration statuses, certificate, actions and `available_actions` computed from platform, OS, mode and state.
- `POST /api/v1/tenants/{tenant}/devices/{device}/actions` — queue an action. Returns `409 action-unsupported` when the device cannot run it and `409 action-pending` when a non-terminal action of the same type is already queued.
- `GET /api/v1/tenants/{tenant}/devices/{device}/actions/{action}` — fetch one action, including its macOS lock/wipe `pin` for callers with `devices:manage`.
- `DELETE /api/v1/tenants/{tenant}/devices/{device}/actions/{action}` — cancel an action before delivery (`409 action-already-delivered` once delivered).
- `DELETE /api/v1/tenants/{tenant}/devices/{device}` — remove a device record that is no longer managed (unenrolled, unenroll unconfirmed or revoked), along with its actions, certificates and platform rows. Returns `409 device-still-managed` otherwise.
- `POST /api/v1/tenants/{tenant}/enrollments` — create a one-time enrollment token or link for a platform (`android` or `apple`).

### Android device actions

| Action | Device owner | Work profile | Behaviour |
| --- | --- | --- | --- |
| `sync` | yes | yes | Wakes the device through the SSE wake channel and is delivered as a `sync` command on its next check-in. The agent re-applies every managed setting, then acknowledges with a full status report: `completed`, or `failed` with the reconcile error code. A device without a live SSE connection picks it up at its next periodic sync. |
| `restart` | yes | no | Queues `DevicePolicyManager.reboot`. |
| `lock` | yes | yes | Queues `DevicePolicyManager.lockNow`. `message` and `phone_number` are rejected on Android. |
| `wipe` | yes | yes | Queues `wipeData`. On a device owner it factory resets the device; on a work profile it removes the work profile, which is effectively an unenroll. |
| `unenroll` | yes | yes | Removes Mattrax management from the device. |
| `shutdown` | no | no | Unsupported on Android. |
| `clear_passcode`, `enable_lost_mode`, `disable_lost_mode`, `play_lost_mode_sound` | no | no | Apple-only actions. |

Actions are stored in the platform-neutral `device_actions` table and delivered in sync responses; device acknowledgements update the action and the device state.

CLI:

```sh
mttx enrollment show
mttx enrollment create --platform android
mttx devices list
mttx devices get <device-id>
mttx devices sync <device-id>...
mttx devices restart <device-id>...
mttx devices shutdown <device-id>...
mttx devices lock [--message <text>] [--phone <number>] <device-id>...
mttx devices wipe <device-id>...
mttx devices unenroll <device-id>...
mttx devices clear-passcode <device-id>...
mttx devices lost-mode enable [--message <text>] [--phone <number>] [--footnote <text>] <device-id>...
mttx devices lost-mode disable <device-id>...
mttx devices lost-mode sound <device-id>...
mttx devices remove <device-id>...
mttx devices action <device-id> <action-id>
mttx devices cancel-action <device-id> <action-id>
mttx policies validate mdm/policies/hello_android.yaml
```

Action and remove commands accept one or more device ids. Before acting they
fetch each device, show the planned action and check `available_actions`
client-side to report devices that cannot run it. `sync`, `restart`,
`shutdown`, `lock` and `lost-mode` ask for yes/no confirmation; `wipe`,
`unenroll`, `clear-passcode` and `remove` require typing the device names
(or ids when unnamed), comma-separated for fewer than four devices, or the
device count for four or more. Pass `--yes`/`-y` to skip confirmation; without
it the commands refuse to run when stdin is not a terminal. macOS lock and wipe
PINs are printed when the action is queued and can be fetched later with
`mttx devices action <device-id> <action-id>`. Bulk runs continue after a
failure, print a per-device result and a final `N succeeded, M failed`
summary, and exit non-zero if any device failed.

## Enrollment

- **Administrator token/link**: `POST /enroll/sessions` with a one-time token,
  CSR and PKCE challenge; completion returns the device identity and signed
  certificate chain. Repeating with the same token and key is idempotent.
- **Email discovery**: the app resolves `androidenrollment.<domain>`, fetches
  the discovery document over public TLS, then starts a browser enrollment
  session. The WebView/browser signs in with the existing email login flow,
  confirms the tenant and mode, and redirects to `mattrax://enroll/callback`.
- **Provisioning extras / QR**: carry `server`, `ca`, `token` and `mode` for
  zero-touch, managed Google Play or QR provisioning. Android grants device
  owner or profile owner; the app cannot grant management privilege itself.

## Google adapters

Google zero-touch and Managed Google Play adapters ship disabled by default and
are capability-gated. A device without Play Services reports
`play_services_missing`; a tenant without an enabled Google binding reports
`managed_google_play_unavailable`. Neither falls back automatically to another
provider; software requiring Play must be replaced with a self-hosted APK
deployment. The core protocol, policy, certificate and sync paths do not depend
on Google Play Services.
