---
# Search title; the page heading below is what readers see.
title: "Open-source Android device management"
titleSuffix: "Mattrax Docs"
description: "How Mattrax manages Android devices: an open-source device policy controller, a Rust policy engine and a dedicated mTLS management channel."
---

# Android device management

Mattrax manages Android devices with a device policy controller (DPC) in
`apps/android`, a Rust runtime in `crates/android-dm-engine`, shared policy and
declaration crates, a dedicated mTLS management listener on the server and
admin API/CLI routes.

## Crates

| Crate | Purpose |
| --- | --- |
| `crates/android-dm-policy` | Policy documents, setting registry, merge rules, versioned condition predicates and conflict audit. |
| `crates/android-dm-declarations` | Immutable configuration, activation and management declarations; manifests and tokens; status reports; compilation. |
| `crates/android-dm-protocol` | Versioned wire types, discovery document, `mattrax://enroll` URI parser and SSE frames. |
| `crates/android-dm-engine` | Device runtime: TLS/mTLS, sync, manifest cache, policy evaluation, certificates, SSE, commands and persistence. |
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

Environment variables:

- `MATTRAX_MDM_LISTEN` — normal management listener address (default `0.0.0.0:9443`).
- `MATTRAX_MDM_RENEWAL_LISTEN` — renewal-only listener address (default `0.0.0.0:9444`).
- `MATTRAX_MDM_URL` — public HTTPS origin of the management listener (default `https://localhost:9443`).
- `MATTRAX_MDM_RENEWAL_URL` — public HTTPS origin of the renewal listener (default `https://localhost:9444`).
- `MATTRAX_MDM_HOSTNAME` — DNS name for the management TLS certificate (default `localhost`).
- `MATTRAX_MDM_SANS` — comma-separated additional SANs.
- `MATTRAX_PUBLIC_URL` — public API origin used for enrollment browser authorization pages.
- `MATTRAX_SECRET_KEY` — encrypts server secrets and PKI private keys at rest.

The server initialises a Mattrax root CA once, gives each tenant its own issuing
CA, and issues 90-day device certificates. Device certificates renew at 60
days, with a 90-day grace window accepted only on the renewal listener. Normal
management requests require an active, unexpired certificate that matches an
issuance record; revoked, retired and unknown certificates are rejected.
The background worker rotates PKI and cleans expired enrollment material,
pending certificates, old manifests and unconfirmed unenrolls.

Device routes live under `/mdm/v1` on the management listener, in addition to
public discovery at `/.well-known/mattrax-android-enrollment`. The main API
server also serves the discovery document for publicly trusted TLS setups.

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
