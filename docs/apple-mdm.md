---
# Search title; the page heading below is what readers see.
title: "Apple MDM and DDM for iPhone, iPad and Mac"
titleSuffix: "Mattrax Docs"
description: "Manage iPhone, iPad and Mac with Mattrax: Apple MDM, Declarative Device Management (DDM), SCEP identity certificates and APNs, configured as code in Git."
---

# Apple MDM

Mattrax manages Apple devices through Apple's native MDM protocol, including
Declarative Device Management (DDM), SCEP identity certificates and APNs
wake-ups. Apple settings are configured in `mdm/mattrax.yaml` alongside
Android policies.

## Configuration

```yaml
tenant:
  name: Acme School Inc.
  apple:
    enrollment:
      max_devices: 100        # omit for unlimited
      asset_tag: false
      # code: !Secret acme-apple-enrollment-code@1

policies:
  - policies/hello_android.yaml
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/restrictions.mobileconfig
    raw: true
  - path: policies/apple/custom.json
    kind: declaration
  - path: policies/apple/root.pem
    kind: certificate
```

- Apple management is enabled by `tenant.apple`. Enrollment is enabled when
  `tenant.apple.enrollment` is present. Create an enrollment link with
  `POST /api/v1/tenants/{tenant}/enrollments` using `platform: apple`.
- A deployment with Apple policies or Apple enrollment requires the tenant to
  have an APNs certificate (see below). The certificate is not part of
  configuration.
- Policy entries are either a file path (the type comes from the extension:
  `.yaml`/`.yml`/`.json` are Android, `.mobileconfig`/`.plist` are Apple
  profiles) or an object with `path`, optional `kind`, `raw` and
  `conditions`.
- `kind` is `profile`, `declaration` or `certificate`. Declarations and
  certificates always need an explicit `kind`.
- Unsigned profiles are signed by the tenant's Apple CA. Devices show profiles
  signed by a private CA as unverified; use `raw: true` to send the bytes
  unchanged (for example after signing with a trusted certificate).
- Profile validation runs even with `raw: true`: files must be valid plists
  (or CMS-signed plists), stay under 1 MiB and must not contain a
  `com.apple.mdm` payload.
- Conditions support `os` (`macos`, `ios`, `ipados`, `tvos`,
  `visionos`) and `os_version` constraints such as `">= 14, < 18"`.
  Conditions choose which policies apply; they are never used for
  authorisation.
- Secrets are immutable and versioned. Every reference must name a version
  (`!Secret name@version` or `{"$secret": "name", "version": 2}`), and new
  deployments may only reference the latest live version. `mttx secret create
  name` prints the new reference.

## APNs certificate

The APNs push certificate is server state managed with `mttx apple apns`, not
configuration. It is the server's own credential for talking to Apple, and
Apple's flow to create or renew it takes several manual steps that do not fit a
reviewed configuration change. Importing a certificate makes it active
immediately, so a yearly renewal needs no deployment. The server pushes with
the most recently imported certificate.

Apple only accepts a push certificate request when it is signed by an Apple
MDM vendor certificate. Mattrax hosts a signing service at
`https://mattrax.app/services/api` which keeps the vendor key in the Worker and signs each tenant's public CSR after verifying a
person by email code and Turnstile. The tenant's private key never leaves the
tenant's server.

1. `mttx apple apns setup` asks for the Apple ID (or reuses the active
   certificate's Apple ID when renewing), generates an RSA-2048 key and CSR on
   the server, and opens a verification link.
2. In the browser, enter an email address, the emailed code, complete
   Turnstile and approve the request after checking the tenant, server origin
   and CSR fingerprint.
3. The CLI writes `apple-apns-csr.plist`. Upload it at
   <https://identity.apple.com/pushcert> with the same Apple ID. When renewing,
   choose **Renew** on the existing certificate. Download the resulting
   certificate.
4. `mttx apple apns import cert.pem` validates the certificate chain, dates,
   topic (`com.apple.mgmt.*`) and that it matches the pending key, then makes
   it the active certificate.

The topic is fixed for the life of a tenant's devices: a certificate with a
different topic means every enrolled device stops receiving pushes and has to
re-enroll. Import refuses a topic change with `409 apns-topic-change`; the CLI
explains this and asks before retrying with `--force`.

An admin who already has a certificate and key can skip setup with
`mttx apple apns import cert.pem --key key.pem --apple-id it@acme.example`.

`mttx apple apns status` (and `GET /api/v1/tenants/:tenant/apple/apns`) shows
the active certificate, any pending request and every imported certificate
with who imported it and when. When a signing request is pending, the status
endpoint polls the signing service on demand and the pending entry gains the
base64-encoded signed `plist` (or an `error` if it failed). It warns when the
certificate expires within 30 days. `mttx validate` and
`mttx deployment create` show the same warnings, and `mttx validate` warns when
Apple is configured but no certificate has been imported. Starting a request or
importing a certificate needs `apns:write`; viewing the status needs
`apns:read`.

## Self-hosting

The server talks to Apple directly over HTTP/2 for push notifications. Set:

- `MATTRAX_PUBLIC_URL` to the public HTTPS origin of the server. This is used
  in enrollment profile URLs, DDM declaration URLs and asset URLs.
- `MATTRAX_SERVICES_URL` to the CSR signing service. Defaults to
  `https://mattrax.app`; the client calls `/services/api/v1/apns/*` under
  it. Point it at your own deployment of `apps/landing` if you do not want to
  use the hosted service.
- `MATTRAX_DATABASE_URL` and `MATTRAX_STORAGE_URL` as usual. Apple CA keys,
  APNs pending keys and deployment declarations/assets are stored under
  `tenants/{tenant}/apple/`, so deleting a tenant removes them.

Each tenant gets its own RSA CA for Apple, generated on first use under a depot
lease and valid for five years. Its key is encrypted with the server master
key. When it rotates, old CAs stay trusted for existing identities.

## Running the CSR signing service

The signing service is part of the landing Worker (`apps/landing`), under
`/services/api`. It is written with Effect in `apps/landing/src/services` and
uses a D1 database, a Cloudflare Email Service `send_email` binding and
Turnstile. The API reference is at `/services/api/docs` and the OpenAPI
document at `/services/api/openapi.json`. The server calls it through
`crates/services-sdk`, which is generated from that document.

1. Create a D1 database, put its ID in `apps/landing/cloudflare.config.ts`
   and apply the migrations:
   `cf d1 migrations apply <database-id>` from `apps/landing`.
2. Configure the `EMAIL` binding's sender, `PUBLIC_URL` and the public
   `TURNSTILE_SITE_KEY` in `cloudflare.config.ts`.
3. Set the secrets `APPLE_VENDOR_CERT`, `APPLE_VENDOR_KEY` (PEM, PKCS#1 or
   PKCS#8) and `TURNSTILE_SECRET` on the Worker. The vendor certificate and
   key are the Apple MDM vendor identity that signs tenant CSRs; they never
   leave the Worker.
4. Deploy the landing Worker. Check `GET /services/api/health` returns 200;
   it fails if the vendor identity is missing or invalid.

The Worker rate limits link creation, email sends and code attempts per email,
per link and per IP. Codes, poll tokens and session tokens are stored only as
hashes, expire quickly, and are never logged.

## Protocol routes

Device-facing (outside bearer auth):

- `GET /enroll/apple/:token` and `GET /enroll/apple/:token/profile` — asks
  for the enrollment code if configured, then serves the tenant-CA-signed
  enrollment profile.
- `GET/POST /mdm/apple/scep/:token` — SCEP GetCACert, GetCACaps and
  PKIOperation. Challenges are single-use, short-lived and tied to one tenant
  and enrollment link.
- `GET/POST/PUT /mdm/apple/mdm` — check-in, command results and DDM. Every
  request must carry a valid `Mdm-Signature` CMS signature over the body; the
  signer certificate must chain to the tenant Apple CA and match an issuance
  record.
- `GET /mdm/apple/assets/:policy` — legacy profiles and certificate assets
  referenced by declarations. Authenticated with the same MDM request
  signature; URLs carry no device token.

Unknown or revoked certificates are rejected without unenrolling the device,
and transient server errors never unenroll a device.

## Observability

- `GET /api/v1/tenants/:tenant/apple/apns` reports the active certificate,
  expiry warnings, certificate history and the pending request, polling the signing service on demand
  for its signed plist.
- `GET /api/v1/tenants/:tenant/devices` shows Apple devices alongside Android
  devices, including their enrollment state, certificate, reported facts and
  device actions.
- `POST /api/v1/tenants/:tenant/devices/:device/actions` queues an action;
  `GET .../actions/:action` returns it and `DELETE .../actions/:action` cancels
  it before delivery. `DELETE /api/v1/tenants/:tenant/devices/:device` removes a
  device that is unenrolled or revoked, or an Apple device whose enrollment never
  finished; it returns `409 device-still-managed` otherwise.

### Apple device actions

| Action | iOS/iPadOS | macOS | MDM request and notes |
| --- | --- | --- | --- |
| `sync` | yes | yes | Sends an APNs push to the device and its user channels and queues a `DeviceInformation` refresh (including `IsSupervised`). The action is marked delivered when APNs accepts the push and completes when the device next checks in. It fails straight away, with the reason in `error`, when the push cannot be sent: the device has no push token, the tenant has no usable APNs certificate or APNs rejects the token. |
| `restart` | supervised only | yes | `RestartDevice`. iOS/iPadOS requires supervision; macOS does not. |
| `shutdown` | supervised only | yes | `ShutDownDevice`. iOS/iPadOS requires supervision; macOS does not. |
| `lock` | yes | yes | `DeviceLock` with optional `Message` and `PhoneNumber`. macOS also gets a server-generated 6-digit `PIN`. |
| `wipe` | yes | yes | `EraseDevice`. macOS gets a server-generated 6-digit `PIN`. |
| `unenroll` | yes | yes | `RemoveProfile` for `app.mattrax.profile`. |
| `clear_passcode` | if unlock token | if unlock token | `ClearPasscode` with the stored `UnlockToken`; not offered when the device has never reported one. |
| `enable_lost_mode` | supervised only | no | `EnableLostMode` with optional `Message`, `PhoneNumber` and `Footnote`; iOS/iPadOS only and requires supervision. |
| `disable_lost_mode`, `play_lost_mode_sound` | supervised only | no | `DisableLostMode` and `PlayLostModeSound`; iOS/iPadOS only and require supervision. |

Supervision is learned from the `IsSupervised` response to a `DeviceInformation`
query (queued after `TokenUpdate` and on `sync`) or from the DDM
`device.operating-system.supervised` status item. Until a device reports it,
supervised-only actions are not offered and a `DeviceInformation` refresh is
queued so the capability becomes known.

macOS lock and wipe PINs are encrypted at rest and only returned when creating
an action and from `GET .../actions/:action` to callers with
`devices:manage`. Each action maps to an `apple_commands` row with the same id,
so command results (`Acknowledged`, `Error`, `NotNow`) complete or fail the
action. Only one non-terminal action of each type may be pending per device.
- Server logs report APNs push failures, rejected tokens (which are cleared
  automatically), missing or invalid APNs certificates and tenant CA errors.
- Pending APNs requests and certificate history are in the depot; per-deployment
  compiled Apple declarations and assets are stored under
  `tenants/{tenant}/apple/` in blob storage.

## Real-device checklist

Manual checks on a real Mac and iPhone/iPad:

- [ ] `mttx validate` passes, shows the unverified-profile warning for unsigned
      profiles, rejects bad conditions and warns when no APNs certificate is
      imported.
- [ ] `mttx apple apns setup` opens the verification page; wrong code and
      failed Turnstile are rejected; approval produces a plist that Apple's
      Push Certificates Portal accepts.
- [ ] `mttx apple apns import cert.pem` validates the certificate, activates
      it and prints the topic, fingerprint and dates.
- [ ] After creating, approving and promoting a deployment, devices receive a
      push and check in.
- [ ] Enrollment page requires the configured code; the profile installs, SCEP
      issues a device identity certificate and the device completes
      `Authenticate` / `TokenUpdate`.
- [ ] DDM tokens and declaration-items include matching policies, and a device
      that changes OS version sees a new manifest token on its next sync.
- [ ] Legacy profiles and certificate assets fetch successfully with
      `Mdm-Signature`; a URL fetched without a signature or by a device that no
      longer matches conditions is rejected.
- [ ] Creating an `unenroll` device action from the CLI sends the queued
      command once and the device checks out.
- [ ] Renewing the APNs certificate with `setup` and `import` keeps the same
      topic, takes effect without a deployment and devices keep checking in
      without re-enrolling. Importing a certificate with a different topic is
      refused without `--force`.
- [ ] Certificate renewal on the device (SCEP RenewalReq) issues a new
      certificate from the same tenant CA.
