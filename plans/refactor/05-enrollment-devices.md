# 05. Enrollment and devices

Depends on:
- 02, for the approval flow and sign-in;
- 03, for the permissions;
- 04, for `tenants.enrollment_token`, `tenants.domain` and its TXT verification.

Part 10 merges the platform tables afterwards.

## Entry points

**1. The tenant's enrollment URL, `/enroll/:token`**

- **The token**
  - It lives in `tenants.enrollment_token` and is created with the tenant (part 04).
  - `POST /api/v1/tenants/:tenant/enrollment-token` rotates it (`devices:manage`). The old URL stops working at once.
  - `GET /tenants/:tenant` returns the URL to callers with `devices:manage`.
- **`GET /auth/enrollments/:token`** (`Public`) returns the tenant name, its sign-in options and the platforms it has enabled. It is `404` for an unknown token.
- **The `/enroll/:token` page** first shows the platform choice, with no sign-in:
  - **Apple:** a download button for the profile.
  - **Android:** a QR code and an app link that open the Mattrax app with the enrollment URL.
  - Sign-in happens only where it's needed: at the Apple profile download, or in the Android approval.
- **QR/NFC device-owner provisioning extras** carry the enrollment URL and the server's management-key pin. There are no per-enrollment tokens.

**2. Android work-email discovery (kept)**

- The app looks up `androidenrollment.<domain>` and fetches `/.well-known/mattrax-android-enrollment?domain=`.
- The server maps the domain through `tenants.domain` to the tenant. The domain is DNS-verified when a deployment is approved (part 04).
- Delete the duplicate discovery handler `local_discovery_document` (`management/device.rs:188`) and the `/mdm/v1/.well-known` alias. Keep `android_admin::discovery_document_for`.

**Removed:**

- **One-time enrollment links:**
  - `POST /tenants/:tenant/enrollments`, `enrollments:create` and `create_enrollment` (`enrollment.rs:44-187`);
  - the `enrollment_tokens` and `apple_enrollments` tables;
  - `mttx enrollment create` and `show`.
- **Config:** `tenant.apple.enrollment.code`, `tenant.android.enrollment.token_ttl_minutes`, `AppleEnrollmentDetails.code_required`, and the unused `tenant.apple.enrollment.asset_tag`.
- **The `androidenrollment` CNAME hint** moves to `mttx validate` and to the `GET /tenants/:tenant` warnings when `tenant.domain` is set.

## Who can enroll, and who the device belongs to

- Enrolling needs `devices:self-enroll` or `devices:manage` in the tenant.
- **My device or shared.** People with `devices:manage` choose **"My device"** or **"Shared device (no user)"**. People with only `devices:self-enroll` are always recorded as the user.
- **The device's user** is stored as `user`: `{provider, subject, email}`, JSON, nullable.
  - It replaces `devices.approved_by`, an email stored whatever the role (`management/enrollment.rs:331`).
  - Apple devices get the same column, and the API exposes `user` for both platforms.
  - `EnrollmentDecision.assigned_user` (accepted but ignored) is removed.
- **`max_devices` is tenant-wide.** It moves from `tenant.apple.enrollment.max_devices` (`config-schema:237-243`) to `tenant.max_devices`.
  - It's enforced in Android's completion transaction and Apple's Authenticate transaction.
  - The per-link copy (`apple_enrollments.max_devices`) goes.

## Android

Server flow:

1. **Start.** `POST /mdm/v1/enroll/sessions {enrollment_token | email, device_public_key, device: {model, os}}`.
   - The server resolves the tenant from the token, or from the email's domain.
   - It checks that `tenant.android.enrollment` is configured. Today it doesn't (`management/enrollment.rs:147-208`).
   - It stores an approval (part 02): kind `android`, with the device key, expiring after 15 minutes.
   - It returns `{id, tenant_id, user_code, authorization_url: {public}/approvals/{id}}`. The app shows `user_code` on screen and keeps `tenant_id` for completion.
2. **Approve.** The app opens `authorization_url` in a browser tab on the device.
   - The page says "Enroll a device (<model>, <os>)", using what the device reported, and asks the approver to type the code the device shows (part 02). An admin choosing "Shared device" confirms that choice explicitly.
   - The person signs in, chooses "My device" or "Shared device" if allowed, and approves with the POST (part 02).
   - The server then redirects to `mattrax://enroll/callback?id=`.
3. **Complete.** `POST /mdm/v1/enroll/sessions/:id/complete {tenant_id}` with a device-key proof over the ID: a JWS whose header embeds the device public key as `jwk`. The server takes the key from the proof and verifies the signature with it before any lookup.
   - If a device with `(tenant_id, key)` already exists (so the proof's key is that device's key), was created by this approval (`devices.approval_id = :id`) and is `enrolled`, the server returns it, whether or not the approval still exists. So a retry after a lost response succeeds even once the approval has expired.
   - A row for that key in any other case (another approval, or `unenroll_unconfirmed`, `unenrolled` or `revoked`) is refused with `device-retired`. The app generates a new device key for each enrollment attempt, so re-enrolling after unenroll or revoke is a new device with a new approval.
   - Otherwise the approval must exist, be in state `approved`, not have expired, and be for `tenant_id`, and the proof's key must equal the device public key stored in it. Each failure is a typed error (`approval-pending`, `approval-gone`, `wrong-tenant`, `wrong-key`). The row isn't taken: it expires as usual.
   - It creates the device: it records `user` (the stored identity, or none for shared) and enforces `max_devices`.
   - **Retries are idempotent through the device row.** This part adds `UNIQUE (tenant_id, device_public_key_spki)` to `devices` (SQLite and MySQL). In one depot transaction, the server looks up the device by that pair and applies the rule above: an `enrolled` row with `approval_id = :id` is returned, and any other row is `device-retired`. With no row, it locks the tenant row (`SELECT … FOR UPDATE` on MySQL; SQLite serialises writers), enforces `max_devices` and inserts with `approval_id = :id`. On a unique violation it re-reads the row and applies the same rule. The approval needs no extra state.
   - Apple's Authenticate uses the same tenant-row lock for `max_devices`.
   - The device key binds the approval and the completion. That replaces the HMAC-derived code, the stored `code_sha256`, and PKCE (`enrollment.rs:196-246,382-386`, `management/enrollment.rs:24,215-222`).

Device side (`crates/android-dm-protocol`, `crates/android-dm-engine`, `apps/android`):

- **Token enrollment becomes interactive, like email enrollment.** The app opens `authorization_url` and waits for `mattrax://enroll/callback`.
  - `EnrollmentStartResponse.code` (`android-dm-protocol/src/lib.rs:460`) goes, along with the immediate-code path in `enroll_token_inner` (`engine.rs:1260-1296`).
  - A long-lived tenant URL token must not enroll anyone without an approval.
- **Protocol.** Drop the PKCE fields and `code` from the start and complete messages. Add `device: {model, os}` to the start request, `user_code` to `EnrollmentStartResponse` (`android-dm-protocol/src/lib.rs:451-465`), and the proof to completion.
- **Showing the code.** The engine keeps `user_code` in its pending-enrollment state and `Snapshot`, and the enrollment screen (`MdmApp.kt`) shows it next to "Open in browser". It stays on screen when the person returns from the browser tab, which covers the app on the same device. An engine test checks that the code comes through.
- **Callback.** It carries `id`, instead of today's `v=2&session=` and `code`.

**Removed (server):**

- the `enrollment_sessions` table and `enrollment_session_find_by_token_key`;
- the `/enroll/:session[/context]` routes;
- `routes/enroll.tsx`, replaced by `/approvals/:id`.

## Apple

The link-token design (`apple_device/mod.rs:224-316`, `enrollment.rs:38-61,343-381,504-517`) is replaced. Each tenant has its own CA (`apple_ca`), so SCEP URLs carry the tenant ID, which isn't secret.

1. **Profile download.** `GET /enroll/:token/apple/profile` requires a signed-in person with `devices:self-enroll` or `devices:manage` in the token's tenant.
   - If nobody is signed in, the page sends them through the tenant's sign-in options first.
   - People with `devices:manage` choose "My device" or "Shared device" before downloading.
   - The profile's Profile Service URL is `POST /mdm/apple/enroll/:tenant?c=<challenge>`. The challenge is signed and encrypted: `{tenant, user | shared, exp: 15 min}`.
2. **Profile service.** The device posts its CMS-signed attributes (UDID, serial).
   - The server verifies them as today (b150f8f5).
   - It returns the SCEP and MDM payload, with a SCEP challenge (signed: `{tenant, udid, serial, user, exp}`) and the SCEP URL `/mdm/apple/scep/:tenant`.
3. **SCEP.** `GET` / `POST /mdm/apple/scep/:tenant` serves `GetCACaps` and `GetCACert` for the tenant's CA.
   - `PKCSReq` needs the challenge, which is single-use: `ephemeral_insert` kind `scep-challenge`, keyed by the challenge hash, expiring with it.
   - The issued certificate is bound to the challenge's UDID and serial.
   - Renewal keeps authenticating with the signer certificate (`enrollment.rs:603-614`).
4. **Authenticate.**
   - Checks the certificate binding against the device's UDID and serial (`SerialNumberMismatch`, as today).
   - Enforces `tenant.max_devices`.
   - Records `user` from the issued certificate's row.

**Schema:**

- Drop `apple_issued_certificates.enrollment_id`. Its existing `udid` and `serial_number` columns (`0001_init.sql:412-414`) carry the binding.
- Add `apple_issued_certificates."user"` (JSON, nullable), set from the SCEP challenge at `PKCSReq`. Authenticate copies it to the device.
- Drop `apple_devices.enrollment_id`, `apple_devices.enrollment_link_id` and its index, and `apple_user_channels.enrollment_id`.
- Drop `AppleCertificateBinding.enrollment_id` and the `apple_scep_challenges` table.

**Routes:**

| Today | After |
|---|---|
| `GET /enroll/apple/:token` | The web page `/enroll/:token` |
| `GET` / `POST /enroll/apple/:token/profile` | `GET /enroll/:token/apple/profile` and `POST /mdm/apple/enroll/:tenant` |
| `GET` / `POST /mdm/apple/scep/:token` | `GET` / `POST /mdm/apple/scep/:tenant` |

`create_deployment` still refuses Apple enrollment config without an APNs certificate (`handlers_deployments.rs:381-408`).

## Dead Android certificates

Nothing writes Android certificates. `current_certificate_id` is always `None` (`sql_impl.rs:3023`), and only `conformance.rs:1287` builds a `NewIssuedCertificate`. Drop:

- the Android `issued_certificates` table;
- `devices.current_certificate_id` and `pending_certificate_id`;
- `certificate_set_pending` and `certificate_activate`;
- the pending-certificate cleanup.

`worker.rs` `android_cleanup` (`sql_impl.rs:4098-4141`) loses its enrollment-session, token and certificate counts. `purge::run` handles expired approvals and markers (part 01).

## Tests

- **Rewrite:** `enrollment_ui.rs`, `android_enrollment.rs`, `apple_enrollment.rs`, `apple_device_binding.rs` and `device_routes.rs`, plus the engine tests (`android-dm-engine/src/tests.rs`).
- **New cases:**
  - token rotation;
  - "My device" vs "Shared device";
  - idempotent Android completion;
  - completion refused without the device-key proof;
  - approval refused with a wrong typed code;
  - SCEP challenge reuse refused;
  - `tenant.max_devices` on both platforms.
- **Update:** `concurrency.rs:107,292`. Add concurrent Android completions with the same key (one device) and concurrent enrollments at `max_devices` (never exceeded).