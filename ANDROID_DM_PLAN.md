# Android device management

This plan adds Android devices to Mattrax: a native Kotlin app in `apps/android`, a Rust engine embedded in it, Android policies that travel through configuration and deployments, and server endpoints for enrolling, syncing and unenrolling devices.

Android does not expose a self-hostable remote protocol comparable to Windows OMA-DM. The management surface is `DevicePolicyManager` (DPM), called by a device policy controller (DPC) running as device owner or profile owner. So “the protocol” here is ours.

Two ideas shape it:

- **Declarative management.** The server describes declarations — configurations, the conditions under which they activate, and management settings. The active set is a manifest. A check-in compares manifest and declaration tokens and returns only what changed. The device keeps evaluating conditions and applying declarations while offline.
- **Rust owns the MDM runtime.** Rust runs the protocol, TLS, certificate lifecycle, sync, manifest and policy evaluation, condition monitoring and scheduling decisions. Kotlin supplies the things only Android can do — DPM, Keystore, provisioning, notifications and the foreground service — and Compose displays state supplied by Rust. The UI has no management logic.

The model is borrowed from Apple's declarative device management, not wire-compatible with it. There is no Google Play Services dependency in the core.

## Shape

```
tenant config + policies
        │
        │ compile and validate
        ▼
declarations ── manifest ── active deployment
                               │
       mttx / console ── admin API ──┐
                                     ├── Mattrax server: depot, storage, PKI
       Android app ──── mTLS ────────┘
       ├─ Rust runtime: TLS, sync, SSE, declarations, conditions,
       │               policy planning, certificate renewal, state
       ├─ JNI bridge: Keystore, DPM, scheduler, notifications, facts
       └─ Kotlin shell: Compose, DeviceAdminReceiver, foreground service,
                        provisioning, WebView, Google adapters
```

One management listener on the server is dedicated to devices and terminates mTLS itself. The tenant API keeps its normal authentication and proxy setup.

## Crates and the JNI boundary

| Piece | Responsibility |
| --- | --- |
| `crates/android-dm-policy` | Policy types, validation, canonicalisation, activation predicates and the setting registry. No I/O, database or Android code. Shared by configuration, server, CLI and engine. |
| `crates/android-dm-declarations` | Declaration, manifest and status types: immutable configuration, activation and management declarations with stable identifiers and content tokens. Shared by server and engine. |
| `crates/android-dm-protocol` | Versioned wire types for enrollment, sync, commands, certificates and SSE frames. |
| `crates/android-dm-engine` | Device runtime. Owns HTTP/TLS, SSE, sync, manifest cache, policy evaluation, command execution planning, certificate renewal, persistence and timers. Depends on the OS through a typed `Platform` interface. |
| JNI adapter | Implements `Platform` by calling Kotlin and exposes lifecycle calls, state snapshots and user intents to the app. `unsafe` is confined here. |
| `apps/android` | Compose UI, DPC receiver and Kotlin platform adapters. |

The engine has one owner of state. Kotlin does not keep a second model of enrollment, policies or certificates. The JNI surface is small:

- Kotlin to Rust: `start`, `stop`, `submit(intent)`, `snapshot()`, and callbacks for OS events such as boot, network change, package change or a WorkManager firing.
- Rust to Kotlin through `Platform`: Keystore operations, DPM commands, scheduling, notifications, DNS lookup, current connectivity, provisioning hand-off, and the optional Google adapters.
- Rust to UI: typed state snapshots. Compose renders them and sends intents such as “sync now”, “unenroll” or “enrollment callback received”.

The platform interface is implemented twice: once over JNI for Android, once in memory for Rust tests. The engine runs its own Tokio runtime inside the app process. It persists state in a SQLite database in app-private storage and writes state before external effects. Certificate private keys stay in Android Keystore; Rust stores only the signed certificate chain and key alias.

Rust calls Java from its own threads, so the JNI adapter caches the `JavaVM` and attaches threads as needed. Calls are short: a Keystore signature, a DPM call, a network-state query. They never call back into the engine while holding a Java lock. Platform commands carry generated typed payloads rather than untyped JSON.

## Policies become declarations

A policy file describes settings and a condition. The server compiles it into declarations, and a manifest selects which declarations a device should hold.

- **Declaration identifier** is stable and logical. A policy keeps the same identifier across edits; changing its content changes its token.
- **Declaration token** is a hash of the canonical declaration content. Tokens are what manifests and check-ins compare.
- **Configuration declaration** carries typed settings, for example camera disabled and status bar disabled. It never carries DPM calls or API constants.
- **Activation declaration** carries a predicate over device facts and references configuration declarations. On the device it continuously answers “should this be active?”
- **Management declaration** is the declarative slot for management-wide settings that are not specific to one device. It is active when its own activation predicate holds. The per-device user-unenroll permission is not a declaration; it is device state changed through an endpoint.
- **Manifest** is the immutable set of declaration identifiers and tokens assigned to a device. It has its own token. The token changes only when that set changes.

A policy identity is `pol_` + ULID, generated by the server the first time it sees a source. The source key is an explicit `id` when present, otherwise the path relative to the configuration root. A policy revision is the combination of the declaration tokens it compiled to. The server, not the CLI, assigns identities and tokens, and both validate with the same crate.

A file like `mdm/policies/hello_android.yaml` has a type, optional conditions and a payload. It compiles into an activation declaration and a configuration declaration. The payload names intended settings, grouped by area; exact names belong to `android-dm-policy`. The setting registry records accepted values, scope (device or profile), supported management modes, minimum Android API level, whether the value can be released and whether applying it is disruptive. The server uses the registry to validate and preview; the engine is the only place that turns a setting into DPM actions.

Initial areas are device restrictions, passwords and biometrics, encryption and storage, connectivity, work-profile rules, app restrictions and permissions, update controls and kiosk controls. Installing software is the separate **software** concept; a policy may constrain apps, but distributing packages is not a setting.

### Conditions and combining settings

The first condition language is a conjunction of typed constraints over facts the device reports, such as Android version range, management mode and selected capabilities. `os_version: "> 10"` is parsed and compared as a version or API level, never as a string. Conditions are data; there is no scripting. Unknown facts or operators make a declaration unsupported rather than quietly false.

Declarations have no precedence. When several active configurations set the same setting, the device combines their values by taking the most restrictive value. Each setting in the registry declares either a merge operation that yields a most-restrictive value, or that differing values are a conflict.

Where an order exists, the merge is a join: associative, commutative and idempotent, so the result never depends on declaration order or arrival order. Disabling a capability beats enabling it; a longer minimum password beats a shorter one; a shorter timeout beats a longer one; disabled features and blocked packages are unioned; allowlists are intersected. The registry defines and tests the operation per setting rather than deriving it from the field's type.

Some settings have no single most-restrictive value. Their combination rules are still explicit and live in the same registry:

| Family | How active configurations combine |
| --- | --- |
| Wi-Fi network configurations | Union, keyed by network identity (SSID and security type). Two policies configuring the same network differently conflict unless their conditions are disjoint. |
| Always-on VPN and global HTTP proxy | Conflict unless equal or conditions are disjoint. Android permits one always-on VPN per user or profile and one global proxy per scope, so different configurations cannot both apply. |
| Installed CA certificates | Union. Every active policy contributes its anchors; removing a policy removes its contribution. |
| Managed app configuration and arbitrary system settings | Registry-known keys use their defined most-restrictive join. Unknown or app-defined keys with differing values conflict unless conditions are disjoint. |
| OS update freeze periods and install windows | Conflict unless equal or conditions are disjoint. Schedules are operational plans, not ordered constraints. |
| Allowed apps, accounts, kiosk packages and allowlist exceptions | Intersect across active configurations. If the intersection is empty, report a conflict instead of applying an empty allowlist. |
| Denylists, disabled sets and blocked exceptions | Union across active configurations. |
| Delegated DPM grants | Union of (package, scope) grants. Every grant declared by an active policy applies. |

The compiler reports conflicting settings, policies, values and conditions and refuses to publish the deployment; it does not choose between conflicting alternatives. If the conditions are disjoint, a policy for Android 11–13 and one for Android 14+ may set different values. The setting-registry audit still has to classify every setting into one of these rules before the schema is frozen.

A field omitted from a configuration is unmanaged. If the engine owned that setting and no active configuration owns it now, it releases it where Android permits. Some DPM values cannot be read back or restored to a previous default, so the engine keeps a ledger of what it set and reapplies it after boot, OS update and app update. If a new declaration contains a setting or predicate the engine does not understand, the engine does not partially apply it: it reports the declaration unsupported and leaves its previous state intact. The server shows why the device has not converged.

### Monitoring without the server

The engine knows which facts each activation depends on. When a fact changes, it re-evaluates activations and reconciles settings without contacting the server. Kotlin forwards the Android events that can change facts: boot completed, OS or app update, profile or user changes, package changes where relevant, and a periodic fallback tick for changes without a callback. The engine also evaluates on every start and sync. A temporary loss of network does not stop activation or deactivation.

## Identity, certificates and transport

The server has a private PKI rooted in a Mattrax root CA. Devices trust that root and authenticate with a client certificate issued to them. The certificate identifies a device together with a server-side issuance record; the server never authorises from certificate subject text alone.

### Hierarchy and lifetime

| Certificate | Lifetime | Renewal |
| --- | --- | --- |
| Mattrax root CA | 10 years | Rare manual or scheduled rotation with cross-signing. It is the trust anchor and does not change on the leaf cadence. |
| Per-tenant issuing CA | 1 year | Scheduler renews at two thirds of life. Old issuers stay trusted until their last leaf certificates expire. |
| Server TLS certificate for the management listener | 90 days | Scheduler renews at 60 days and reloads listeners atomically. |
| Device client certificate | 90 days | Device renews at 60 days. An expired certificate remains usable for renewal for 90 days. |

The root is generated once at startup; a replacement is cross-signed by the old root when it eventually rotates. Each tenant has its own issuing CA so a tenant compromise or deletion has a bounded blast radius. The server TLS certificate is one certificate for the management hostname, signed by the root. Client certificates are issued under the tenant's CA. On every authenticated request the server looks up the issued-certificate record by issuer and serial, checks that it is active and belongs to the device's tenant, and binds the request to that device. A certificate signed by a stolen CA key but absent from the issuance table is still rejected.

Root and issuer private keys are encrypted with the server's master key and stored in blob storage; metadata and lifecycle state live in the depot. A depot lease ensures one replica generates or rotates a key because blob storage has no compare-and-swap. Server-global keys live outside tenant prefixes. A tenant's issuer and compiled declarations live under its tenant prefix so tenant purge removes them. The root key is loaded only by the PKI worker; issuer keys are decrypted for short-lived signing. A key-store interface leaves room for a KMS or HSM. Until then, possession of both the storage objects and `MATTRAX_SECRET_KEY` means possession of the CA, and losing either means every device must re-enroll.

### Device keys and TLS in Rust

The device generates its key in Android Keystore through the JNI bridge. It prefers StrongBox, falls back to TEE-backed Keystore, and only then to software-backed Keystore. Key backing is reported so an administrator can see a software fallback; an optional policy can later refuse it. Attestation can verify backing cryptographically, but is not required.

The private key never leaves Keystore. Rust builds the CSR using a signing callback to Keystore. Rustls uses a custom signing key that calls the same callback for TLS handshakes. The signed certificate chain is kept in the engine's store; it does not need to be imported into Keystore, and each certificate generation has its own key alias. After renewal is confirmed, the old alias is deleted. The Java-side Keystore adapter is limited to key generation, signing, public key or certificate lookup, backing detection and deletion.

Rust owns the TLS client: certificate validation, hostname verification, the root pin, client-certificate selection and signing. It does not use Android's TLS stack. After enrollment it trusts only the Mattrax root it received, plus normal hostname verification. Before enrollment there is no root yet, so two bootstrap paths exist:

- For an administrator-issued link, the link carries the root public-key pin. Rust validates the server chain up to a self-signed root presented in the chain and checks that pin, then stores the root certificate.
- For email discovery, the `.well-known` response is fetched using public roots over public TLS and delivers the root certificate, which the app stores. QR/provisioning and discovery are described below.

App backup is disabled so keys and enrollment state do not leave through cloud backup. DNS for discovery goes through Android's resolver so VPN and Private DNS apply; Rust asks Kotlin for a CNAME lookup rather than bypassing the platform resolver.

### Renewal and expired certificates

The engine computes renewal time from the certificate's actual lifetime. A daily OS-scheduled tick and every successful sync trigger renewal once two thirds of the lifetime has passed. Retries back off with jitter. The server still accepts the old certificate while a new one is issued.

Normal management requests reject expired certificates. A second listener accepts a certificate expired within 90 days but exposes only the renewal exchange, so no normal route can accidentally accept it. A revoked certificate cannot renew, and an expired certificate is never accepted for sync, reports or wake. Beyond 90 days past expiry the device must enroll again.

Renewal keeps the old certificate usable until the new one is proven usable:

1. The device generates a new Keystore key and CSR and calls renew over mTLS using its current certificate, valid or expired within grace.
2. The server verifies the old identity and creates a pending certificate for the new key. The old certificate stays valid for normal sync.
3. The device stores the new chain and calls confirm on the normal listener with the new certificate. Only confirm accepts a pending certificate for that device.
4. On confirm the new certificate becomes active and the old one is replaced. The device deletes the old key. Confirmation is idempotent, so a lost response is safe.

At most one pending generation exists per device. A stolen key from an expired certificate can attempt renewal during grace, so renewal is rate-limited, visible to administrators, requires the old key and a new key, and is refused for revoked or unenrolled devices. Server and issuer rotation use the same overlap rule: old material is retired only once no leaf it issued can still be accepted.

### Network boundary

mTLS terminates in the Mattrax server, not at a TLS-terminating proxy. A proxy that forwards a client-certificate header cannot be trusted by the management API. The management listener may sit behind an L4 load balancer. The renewal listener is another port on the same host. Enrollment responses tell the app both endpoints.

Revocation is checked from the issuance record on every request. Devices verify short-lived server certificates against the pinned root; server key compromise is handled by rotation.

## Enrollment

There are three ways an Android device gets a DPC and reaches the same enrollment exchange:

- **Administrator provisioning.** A QR code, zero-touch configuration or managed Google Play enrollment installs the DPC and gives it provisioning extras or a short-lived token.
- **In-app enrollment with email discovery.** The user installs the app, enters an email address, authenticates in a WebView and approves enrollment.
- **An administrator link into an installed app.** `mattrax://enroll` carries a one-time token, server address and CA pin.

Android grants management privileges, not Mattrax. The app cannot make itself device owner on an already-provisioned device: that needs a factory reset and a provisioning flow (QR, zero-touch or Google enrollment). A work profile can be created through Android's provisioning flow on supported releases, which the app can start where the platform permits. Once Android has made the app device owner or profile owner, the same in-app enrollment continues. The email and WebView flow does not replace the OS role grant.

### Email discovery and the WebView flow

For an email at a domain, the user’s organisation publishes a DNS name and a discovery document:

1. The app normalises the email domain and resolves `androidenrollment.<domain>`. It expects a CNAME to the tenant's enrollment host, for example `acme.enroll.mattrax.app` (a direct address is accepted for a single-tenant server).
2. It requests `https://<target>/.well-known/mattrax-android-enrollment?domain=<domain>`. This endpoint uses a publicly trusted TLS certificate because the app has no Mattrax CA pin yet. The target host and domain map to a tenant; the server checks that the domain is configured for that tenant and does not echo arbitrary input.
3. The document returns the tenant identity and display name, the management server URL and renewal endpoint, the Mattrax root certificate and its pin, supported modes, and the enrollment-session endpoint. It contains no secrets. The app shows which tenant and server it found before continuing.
4. The app selects a mode, generates a Keystore key and CSR, generates a PKCE verifier and state value, and starts an enrollment session on the management endpoint. The server holds the CSR hash, mode, PKCE challenge and state and returns an authorization URL.
5. The app opens that URL in a WebView. The user signs in with the existing account login (email code now, SSO later) and sees which tenant, device and mode they are approving. Embedded WebViews are restricted by some identity providers, so the same URL must also work in a system browser or Custom Tabs; both return through the same callback.
6. After approval the server redirects to `mattrax://enroll/callback` with a one-time code and state. The app passes them to Rust, which exchanges the code and PKCE verifier for the signed certificate and device identity, stores the chain and root, and performs the first sync.

For now any authenticated account may approve an enrollment regardless of its role in the tenant. The approver is recorded, but no separate enrollment permission is checked. This is deliberately temporary and tracked as a follow-up in `TODO`. Matching the email domain only finds the server. The enrollment request is bound to the CSR key hash, session, PKCE verifier and one-time code, and expires quickly. A callback intercepted by another app that also registers the custom scheme lacks the verifier held by the app. None of this grants management privilege; Android's role grant is checked separately before the app applies any policy.

Discovery needs a publicly trusted certificate on the enrollment host. A self-hosted server with only the Mattrax private CA cannot bootstrap trust from DNS alone; it uses an administrator link or QR that carries the CA pin.

### Administrator-issued links and provisioning

An administrator can create a one-time enrollment token from the CLI or console. The installed app can receive it as:

`mattrax://enroll?v=1&server=https%3A%2F%2Fmdm.acme.example&ca=<root-spki-pin>&token=<one-time-token>&mode=work_profile`

The QR, zero-touch and managed Google Play paths use Android's provisioning extras to install the DPC. Those extras carry the same server, token, mode and CA pin, or a `mattrax://enroll` URI containing them. The custom URI is also useful when the DPC is already installed and only enrollment remains, for example after an expired token or a cancelled enrollment. It is not a substitute for Android's provisioning mechanism when the app lacks the role.

The token is stored hashed at rest, expires quickly, is rate-limited, and is consumed on first sync. Repeating `POST /enroll/sessions` and completion with the same token and key is idempotent so a lost response does not require a new QR. A different key cannot reuse the token. Repeating with the same token and key returns the same device rather than creating another.

## `mattrax://enroll` URI

The app registers the `mattrax` scheme with host `enroll` and handles both the start resource and its callback. Custom schemes cannot be verified as owned by the app, so any app may also register this scheme. The app treats every parameter as untrusted, asks the user to confirm the server, tenant and mode, and never enrolls solely from a link. Passwords, PKCE verifiers and private keys never appear in a URI. Tokens do, so they are short-lived, one-time and not logged.

### `mattrax://enroll`

With no parameters this opens the setup screen. The recognised parameters are:

| Parameter | Required | Meaning |
| --- | --- | --- |
| `v` | Yes | URI version. This document defines `1`. An unknown newer version is refused with an update message. |
| `email` | Discovery flow | Email address to prefill and start discovery with. The domain is extracted, not trusted as authorisation. |
| `token` | Token flow | One-time administrator enrollment token. Mutually exclusive with `email`. |
| `server` | With `token` | HTTPS origin of the Mattrax management server. No path, query, fragment or credentials. |
| `ca` | With `token` | Unpadded base64url SHA-256 of the root CA's SubjectPublicKeyInfo. Rust uses it to bootstrap trust as described above. |
| `mode` | With `token`; optional with discovery | `work_profile` or `device_owner`. The token or server policy must allow it; a mismatch is an error, not an override. |

`email` and `token` are the two flow selectors and cannot both be present. A token link always states its origin and CA pin. There is no free-form redirect, callback URL or server-supplied script parameter. Duplicate or conflicting recognised parameters, invalid values, plain HTTP, oversized values and unknown versions are rejected. Unrecognised parameters are ignored so a newer link can still open an older app. The parser is in Rust and is covered by the protocol tests.

Examples:

```text
mattrax://enroll
mattrax://enroll?v=1&email=alice%40example.com
mattrax://enroll?v=1&email=alice%40example.com&mode=work_profile
mattrax://enroll?v=1&server=https%3A%2F%2Fmdm.acme.example&ca=...&token=...&mode=device_owner
```

### `mattrax://enroll/callback`

This is generated only by the server's authorization flow and delivered to the WebView or browser redirect.

| Parameter | Meaning |
| --- | --- |
| `v` | `1`. |
| `session` | Enrollment session identifier. |
| `state` | Random state sent when the session started. Must match the session. |
| `code` | One-time authorization code, exchanged together with the PKCE verifier. |
| `error` | Present instead of `code` when authorisation was denied or failed. Carries a short code, not localised detail. |

The app sends the full callback to Rust. A callback for an unknown session, a mismatched state or an expired session is discarded and shown as a failed enrollment, not used to start a different one.

## The device protocol

Device routes live under a versioned prefix such as `/mdm/v1` on the management listener. They never accept tenant or device identity from the request body. The client-certificate record supplies both.

| Route | Client certificate | Purpose |
| --- | --- | --- |
| `GET` public `/.well-known/mattrax-android-enrollment` | None; public TLS | Tenant discovery document. |
| `POST /enroll/sessions` | None; management TLS validated against the discovered or pinned root | Start token or browser-auth enrollment with CSR and PKCE challenge. |
| `POST /enroll/sessions/{id}/complete` | None; same TLS, authorised by session, code and verifier | Finish enrollment and receive device ID and certificate chain. |
| `POST /sync` | Active, unexpired | Manifest, status, facts and acknowledgements in one exchange. |
| `POST /certificates/renew` | Current, or expired within 90 days, on the renewal listener | Submit a new CSR and receive a pending certificate. |
| `POST /certificates/confirm` | Pending certificate | Activate the pending certificate and replace the old one. |
| `POST /unenroll/...` | Active or unenrolling | Device-initiated unenroll requests and completion reports. |
| `GET /events` | Active | Server-sent wake hints. |

### Manifest check-in

The engine stores the current manifest and every declaration it references, keyed by identifier and token. It reports `manifest_token` on every sync. The server keeps manifests by token; a tenant-wide manifest is currently the same set for every Android device, and per-device manifests from assignments can be added without changing the exchange.

If the device's token equals the desired manifest token, the response says unchanged and contains no manifest or declarations. If not, the response contains the new manifest and only the declarations present in the new manifest whose identifier and token are absent from the device's manifest. Removed declarations are implied by the manifest difference. The device commits manifest and declarations atomically, then evaluates and applies them. If a response is lost, the next check-in reports the old token and the server sends the same change again. If the response arrived but its status report was lost, the server sees the new token and sends no declarations.

When the device reports a manifest token the server no longer retains, the server sends the whole manifest and all referenced declarations. Manifests and declarations are retained while a deployment or a device can still refer to them, so a normal deployment or rollback stays incremental.

Status follows the same idea. Each declaration has a state such as inactive, active and applied, failed with a stable error code, unsupported or released. The device computes a status token and reports the statuses only when that token changes, or when the server asks because it has no matching report. The response acknowledges the token. A new sync also carries changed facts used for server previews and future assignment; facts are never trusted for authorisation.

The sync response also carries per-device settings that are not declarations, currently the user-unenroll permission. The engine caches the latest value for the UI and enforcement; the server remains the authority for online requests.

Commands are separate from declarations. A queued unenroll, and later actions such as lock or wipe, has an identifier and an idempotent acknowledgement. Policy convergence is not a command: it is the result of reconciling active configurations.

### Wake channel: SSE

A change to desired state, a queued command or a revocation writes a durable wake row in the same transaction. Each server replica tails wake rows and fans them out to its open SSE responses. The endpoint is a normal authenticated `GET` with `Accept: text/event-stream`; events carry an id and a wake reason, never policy or secrets. A heartbeat comment keeps the connection alive. The client reconnects with backoff. On connect or reconnect it always syncs immediately, so an event is only an optimisation and a missed one is harmless.

SSE is cheaper than long-polling for this one-way signal. An idle device holds one stream and receives a few bytes per heartbeat; long-polling repeats a full HTTP request every timeout. WebSockets add bidirectional framing and ping handling that nothing here needs. Heartbeat length is a tradeoff between idle radio wakeups and NAT timeouts. The management listener is direct, so response buffering in an HTTP proxy is not in the path; if one is placed in front later it must disable buffering for this route, or the app falls back to periodic sync.

A connection only exists while the process holding it is alive. Android requires a foreground service with an ongoing notification to keep it, and Doze, OEM process killers and force-stop can still stop it. The Kotlin persistent part is deliberately tiny: a boot receiver, a foreground service and WorkManager jobs whose only jobs are to start the Rust runtime and forward events. Rust owns the socket, reconnect logic, sync and everything else. When no stream is running, periodic sync and sync on boot, network return, app update and user action still converge state. WorkManager timing is not exact. There is no FCM dependency, so wake-up is best-effort near-instant rather than guaranteed.

### Unenroll

Server-initiated unenroll is a durable command, not immediate certificate revocation. The admin request and a wake row commit together. A connected device is woken; an offline device sees the command at its next sync. The certificate must stay usable until the device can receive the command.

The device releases managed settings and accounts. Work-profile unenroll removes the work profile and its data. Device-owner unenroll clears device ownership and returns to setup; factory reset is a separate explicit option, not the default. Cleanup happens before the app deletes its key.

Work-profile removal destroys the DPC and its data, so completion cannot always be reported. The device acknowledges receipt before destructive cleanup; the server marks it `unenrolling`. A final acknowledgement or later check-in marks it `unenrolled`. If the profile is gone and can never report, the server moves it to an unconfirmed terminal state after a configurable window. The admin UI distinguishes pending, unconfirmed and complete. An admin may cancel while the command is still undelivered.

User-initiated unenroll is allowed by default. An administrator can turn it off for one device outside the deployment through `PUT /tenants/{tenant}/devices/{device}/user-unenroll`, with `mttx devices user-unenroll <id> allow|server-only` as its CLI. The value is stored on the device record, delivered in sync responses, and causes a wake when it changes. The admin UI greys the button out with a reason when it is off. The server also rejects a user unenroll request when it is off, so the disabled button is not the enforcement. The app acts on the last value it received, which may be stale offline. When allowed, it notifies the server best-effort before deleting its certificate; if that cannot be delivered, the device is unenrolled locally and the server sees an offline device until an administrator clears or unenrolls it.

## Discovered and Google-provided enrollment

The same enrollment session endpoint serves all provisioning sources. A provisioning integration only needs to get the DPC running with a token, server and mode.

### Google without the Android Management API

Google's Android Management API is a hosted policy executor: it drives Google's Android Device Policy app and requires Google Play Services. Using it would move policy execution out of our DPC and engine, so Android DM does not use it.

Managed Google Play app delivery is separate from that API. A custom DPC EMM can use Google's Play EMM APIs to bind an enterprise, make apps available, and have them installed and updated through Managed Google Play. The DPC stays the policy executor; Google provides the Play enterprise, app catalogue and installation channel. This requires Mattrax to be accepted into Google's Android Enterprise EMM programme, and the device must have Google Play Services and Play Store. Google Play is the delivery and licensing channel, so there is no way to install Managed Google Play apps on a device without Play Services.

| Capability | Device without Play Services | Device with Play Services |
| --- | --- | --- |
| Policy, declarations, manifests, sync, SSE, mTLS and Keystore | Yes | Yes |
| Self-hosted signed APK installation | Yes, where Android permits PackageInstaller | Yes, where Android permits PackageInstaller |
| Managed Google Play apps and Google enterprise enrollment | No | Yes, through the EMM adapter |
| Zero-touch provisioning | No | Yes, through Google's provisioning service and partner setup |

- **Zero-touch.** Mattrax registers as a zero-touch partner with Google. An administrator assigns devices to a Mattrax configuration, either in Google's portal or through its provisioning API. During setup Google's flow installs the DPC and supplies provisioning data; the DPC then follows the normal enrollment session. This uses Google's provisioning infrastructure and has an external partner prerequisite; ongoing management traffic does not depend on Play Services.
- **Managed Google Play.** The optional adapter uses the Play EMM APIs, not the Android Management API, for enterprise binding, app approval and installation. Devices need Play Services. If a device is managed through the Android Management API instead, our declarations do not apply; that is a separate backend and not part of this engine.
- **Self-hosted APK.** The server hosts signed APK releases and their checksums. Android provisioning installs the DPC from that URL. Device owner can install and update apps silently through `PackageInstaller`; other modes may show a user prompt or be refused by the OS. This path works without Google Play Services.

The core policy, certificate, sync, SSE and Keystore paths require no Google libraries. A device without Play Services loses only the Google-backed providers. Software remains separate from policy: a software item selects a distribution provider, and its install commands and observed package state are reported to the server. Managed Google Play and self-hosted APK are two providers behind that boundary, not two policy schemas. Google's EMM programme and zero-touch approvals are external prerequisites for enabling these adapters in production. The adapters are implemented now, behind configuration that defaults to off; approval is not a prerequisite for building or testing them.

### Missing capabilities are explicit failures

The engine reports device capabilities such as Play Services and Play Store, and the server tracks whether the tenant has a Managed Google Play enterprise binding and whether the Google adapter is enabled. The adapter is disabled by default on every deployment until an operator configures the Google integration and its credentials. While it is disabled, a Play-backed item fails with `managed_google_play_unavailable` even on a device that has Play Services, exactly as it does when a required integration is absent. Google adapter code is isolated from the core path so a device without the libraries can still start, enrol and manage policies; no Google class is loaded unless the capability and configuration are both present.

A software item names its provider explicitly. If it requires Managed Google Play and the device lacks Play Services, or the tenant has no working Play binding, neither the server nor the engine substitutes another provider. The item finishes in an unsupported or failed state with a stable reason such as `play_services_missing` or `managed_google_play_unavailable`, naming the item and telling the administrator to deploy a self-hosted APK for that device. It is never reported as converged, while unrelated software and policies continue. Switching to an APK is an explicit change to what is deployed, not an automatic fallback.

The server uses the device's last reported capabilities to flag software and settings that will fail before rollout. Device detail and `mttx devices get` show the reason after a device reports it. A policy setting that itself needs Play declares that capability in the setting registry and fails at declaration level with the same reason and remediation. Play-backed software is therefore usable where it is available and visibly broken, with a way forward, where it is not.

## Server state, APIs and background work

Device state lives in the depot; blobs, compiled declarations and cached manifests live in storage under the tenant prefix.

Depot additions include enrollments and auth sessions, devices and latest reports, issued certificates, durable commands, policy and declaration records, manifest records with their tokens, wake rows, and PKI metadata and leases. Enrollment binding, sync state changes, command acknowledgement, unenroll queuing and wake insertion are single transactions. New methods get contract coverage against SQLite and MySQL. Tenant purge removes tenant policy material, issuer keys and device rows; server-global PKI stays.

Admin API additions, using existing tenant authentication and pagination:

- `GET /tenants/{tenant}/devices` — filterable, paginated summaries: mode, state, last check-in, manifest token, desired and reported policy state, convergence and pending commands.
- `GET /tenants/{tenant}/devices/{device}` — reported facts, declaration statuses and errors, certificate status and recent enrollment or check-in information.
- `POST /tenants/{tenant}/devices/{device}/unenroll` — queue unenroll, optionally request factory reset; idempotent.
- `POST /tenants/{tenant}/devices/{device}/unenroll/cancel` — cancel only while undelivered.
- `PUT /tenants/{tenant}/devices/{device}/user-unenroll` — set `{"allowed": false}` or `{"allowed": true}` for this device, independent of deployments. A change is stored on the device record and wakes the device so its UI updates.
- Enrollment creation returning the token, QR/provisioning data and, where applicable, a `mattrax://enroll` link. `mttx enrollment` is its CLI home.

The existing `mttx devices list`, `get` and `unenroll` stubs call these endpoints with shared types. `mttx devices user-unenroll <id> allow|server-only` calls the permission endpoint. Output says when unenroll is pending rather than implying the device has acted.

A background worker in `mattrax serve`, claimed through the depot so replicas do not race, initialises missing PKI, renews issuers and the server certificate before thresholds, tails wake rows, and cleans expired sessions, pending certificates and old manifests. Failure to renew before expiry must be operationally visible. Policy compilation and declaration generation happen when a deployment is created; checks synchronously read immutable results.

## Android app

The Kotlin app is a small shell around the Rust runtime:

- Compose screens show setup, discovery results, enrollment progress and the WebView authorization flow, then the enrolled screen: server and tenant, device ID, management mode, last sync and error, declaration status, Sync now and Unenroll. Unenroll is disabled with an explanation when the per-device permission forbids it. Compose renders a snapshot and submits intents; it holds no engine state of its own.
- A `DeviceAdminReceiver` exists because Android requires one. The DPM adapter executes typed commands, applies and releases settings, checks the actual device-owner or profile-owner role, and reports results and capabilities. Work-profile commands run in the work-profile context; device-wide commands are reported unsupported when the app is only a profile owner.
- The Keystore adapter generates hardware-preferred keys, signs for CSRs and TLS, reports backing and deletes aliases. The provisioning adapter passes extras and launches placeholders for OS flows it cannot perform itself.
- The background shell is the foreground service, boot receiver and WorkManager jobs described above.
- Optional adapters for zero-touch, Managed Google Play and package installation report into the same `Platform` interface. They are capability-gated and loaded separately from the core path. Absence of Google Play Services removes those capabilities and produces explicit unsupported results for items that require them.

The app targets Android 11 and later for QR work-profile enrollment and device owner, with older releases supported only where the features exist. Work-profile mode applies only profile-scoped settings; device-owner mode applies device and profile settings. Org-owned devices with both a work profile and a device owner can reuse the same scopes later.

The engine's SQLite store holds manifest and declaration cache, status, facts, schedules and installation identifiers. The database and exported configuration files stay in app-private storage with backup disabled. Tokens, PKCE verifiers and session codes are never put in logs or in the saved UI state.

## Delivery order

1. **Declarations and contracts.** Policy to declaration compilation, declaration/manifest/status types, activation evaluation, most-restrictive merges and the unmergeable-conflict report, setting registry, deployment storage. Start with the three settings in `hello_android.yaml` and the manifest diff rules.
2. **PKI and device channel.** Root and tenant issuers, server certificate rotation, depot leases, normal and renewal TLS listeners, enrollment sessions, token flow, sync, certificate issue, renewal and confirmation. Integration tests cover expired-only-on-renewal, 90-day grace, revocation and lost responses.
3. **Rust engine and server management.** Manifest cache and sync, status, fact monitoring, unenroll queue and per-device user-unenroll setting, engine persistence, admin endpoints and CLI. The engine is exercised with a fake platform before JNI exists.
4. **Android shell, one mode at a time.** Compose, JNI bridge, DPM adapter, Keystore signer, Rust TLS client and SSE, administrator provisioning first with device owner, then work-profile provisioning and profile rules. Direct APK hosting and self-updates belong here.
5. **In-app enrollment.** DNS discovery, well-known endpoint, enrollment auth sessions, WebView and callback handling, PKCE, `mattrax://enroll`, and the platform limitation checks around role granting.
6. **Background and platform breadth.** Foreground service lifecycle, WorkManager, boot and network triggers, then zero-touch and Managed Google Play adapters with capability detection and explicit unsupported results on devices or tenants without them. Build and test the adapters now with the integration disabled by default; enable them per deployment when Google approval and credentials are available.
7. **Policy breadth and software.** More setting families, software providers, app status, pre-rollout capability warnings and any attestation.

## Limits worth keeping visible

- Android grants management privilege only through device-owner or profile-owner provisioning. In-app enrollment cannot replace a factory reset for device owner.
- Work-profile and device-owner setup is controlled by Android and OEM flows and needs testing on supported releases and real devices.
- Device owner can be removed by factory reset; a work profile can be removed by the user. This is management, not theft-proofing.
- A setting a device or mode cannot support must show as not applied, never as converged.
- Without FCM, a wake stream needs a visible foreground service and is best-effort. This is a platform constraint, not an implementation gap.
- Managed Google Play apps and zero-touch need Google Play Services or Google's provisioning infrastructure. A software item that requires Play fails explicitly on a device without it and requires a self-hosted APK deployment; there is no automatic fallback. Policy management and other software are unaffected.
- The 90-day grace deliberately keeps an expired key useful for renewal for that period. The renewal-only listener, revocation record, rate limit and new-key requirement contain the exposure.
- Root CA material is online in encrypted storage. Storage and master-secret compromise together compromise the CA; a KMS/HSM signer is the upgrade path.
- DNS discovery chooses a server; it does not grant access and is not a substitute for checking the tenant in the login flow. Android's resolver may be subject to local DNS policy, as with any discovery mechanism.

## Decisions from review

- Rust owns the MDM runtime, TLS, sync, policy evaluation and certificate lifecycle. Kotlin is a thin OS adapter and UI. Rust signs with Android Keystore through JNI.
- One stable root and a per-tenant issuing CA.
- 90-day device certificates, renewal at 60 days, and a 90-day expired-certificate grace only on the renewal listener.
- The device protocol is declaration- and manifest-based, with device-side conditions and status reported when it changes.
- User unenroll is allowed by default. A per-device endpoint and CLI command outside deployments can restrict unenroll to server-initiated only.
- Conflicting active settings combine to the most restrictive value where the setting defines one. Wi-Fi and CA sets and delegated DPM grants union; always-on VPN, proxy and update schedules conflict; allowlists intersect (an empty intersection conflicts) and denylists union; known app and system keys use their defined join and unknown differing keys conflict.
- For now any authenticated account can approve an enrollment; enrollment permissions are a recorded follow-up.
- The Android Management API is not used. Managed Google Play apps use the Play EMM APIs with our DPC only when Play Services, a tenant enterprise binding, EMM access and the server integration are enabled. The Google adapters are implemented but disabled by default until Google approval and credentials exist. While disabled, affected software fails visibly and requires a self-hosted APK deployment. Self-hosted APKs and the core work without Google Play Services.
- Direct server connection with SSE and no Firebase. The persistent Android component is only the foreground service and Rust runtime; sync and policy work use normal HTTP.
- Android 11 and later as the baseline for QR work-profile and device-owner flows.

## Follow-ups and external prerequisites

- Add enrollment authorization and roles. Until then any authenticated account can approve an enrollment.
- Oscar is seeking Google approval for the Android Enterprise EMM programme, Play EMM API access and the zero-touch partner programme. This is not a code blocker: the adapters are implemented and shipped disabled until approval and credentials exist. Failure of an approval would leave only self-hosted APK distribution, while the core protocol and policy engine remain unaffected.
