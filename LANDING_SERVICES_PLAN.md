# Mattrax Services Plan

## Purpose

Mattrax Services is the hosted part of Mattrax, served from the `/services/*` routes of the `apps/landing` Worker. It vendor-signs tenants' APNs certificate requests and sends email for them, and it will host future features such as remote control. Each Mattrax tenant uses it through a persistent link, and billing is attached to that link.

## Goals

- A tenant links to Services once. Every later call is signed by the tenant's own key.
- Services are optional. A standalone self-hosted server keeps working without them, but setup is harder: the operator needs their own Apple MDM vendor certificate and SMTP, and gets none of the future Services features. Self-hosting the Services Worker itself is out of scope; Services exists to be the hosted part.
- Billing lives only in the Worker and Stripe. The Mattrax server never talks to Stripe and never polls entitlements.
- APNs pushes go straight from the Mattrax server to Apple.
- No long-lived secrets for vendor signing. The vendor private key lives in AWS KMS and the Worker reaches it through OIDC.
- The vendor certificate never lapses unnoticed: daily renewal reminders start 30 days ahead, and Worker health fails 7 days ahead so uptime monitoring catches a missed renewal.
- Every signature we design is post-quantum: link and platform requests are signed with ML-DSA-65. Apple requires the vendor and push certificates to be RSA, so they stay RSA.

## New concepts

These need approval before they go into the Concepts list in `AGENTS.md`. They are added there once implementation of this plan is approved.

- **Services account:** a person's login on mattrax.app, verified by email code. It is one Stripe customer and owns self-hosted tenant links. Hosted Cloud tenants have no Services account, so Cloud customers never see one. It is separate from a tenant's Accounts, which administer the tenant through the tenant's own server.
- **Tenant link:** the persistent connection between one tenant and Mattrax Services. Its ID (`tl_...`) identifies the tenant in Services. The server holds its private key.
- **Service outbox:** the server's queue of Services writes that can wait. Each row is one call. It retries the call until it succeeds or expires, and its ID makes the call idempotent.

## Decisions

### Identity

- **The unit is the tenant.** Links, subscriptions, rate limits and audit are tenant-scoped. One server can host many tenants.
- **A Services account** is one person, verified by email code, and one Stripe customer. It can own many tenants. No teams yet.
- **One ID:** the link ID (`tl_...`) is the tenant's ID in Services. It never changes, including when the link is re-keyed.
- **Each link has an ML-DSA-65 key pair** (FIPS 204, pure ML-DSA, empty context string). The server generates and keeps the private key, stored as encrypted PKCS#8 the same way as tenant APNs keys. Services stores only the 1952-byte public key. The Worker verifies with Workers WebCrypto, which supports ML-DSA-65 behind the `webcrypto_modern_algorithms` compatibility flag (keys imported as `raw-public`). The server signs with `aws-lc-rs`, using a version whose ML-DSA API is in `aws_lc_rs::signature`. This is a new dependency (the workspace uses `ring` today), scoped to `api-backend` and `services-sdk`. Keys are generated in seed form so they export to PKCS#8, and the public key sent to Services is the raw key, not SPKI.
- **A key's fingerprint** is `sha256:` followed by the lowercase hex SHA-256 of the raw public key. It identifies a key that has no link yet, and the CLI shows it during linking.
- **IDs and codes.** `tl_` IDs carry 128 random bits, because some endpoints are public. User codes are 8 characters from an unambiguous base32 alphabet. Re-key codes are 128 random bits in base32 groups, which is too many to guess, so they need no attempt counter. Services account login codes are 8 digits. The Worker allows at most 20 wrong attempts a day per email and IP prefix, and 200 a day per email from any IP, so a stranger cannot lock an owner out without also guessing from the owner's own network.
- **Link kinds.** Each link is `self_hosted` or `hosted`. Lookups by public key always include the kind: a key already used by a link of the other kind, or by another link, gets `409 public_key_in_use`. Account and `/tenant-links` routes only touch `self_hosted` links, and `/internal/cloud` routes only touch `hosted` links, so a leaked platform key cannot reach a self-hosted link.

### Abuse protection

Linking a self-hosted tenant requires a Stripe payment method, so every self-hosted tenant costs an attacker a card, and every call is attributable to a paying customer. Stripe Radar screens the card when Checkout saves it. Hosted Cloud tenants are created by our own Cloud server, and the Cloud server keeps their APNs certificates on our infrastructure, so they need no card up front.

Only three endpoints are reachable without a link or payment:

- `POST /auth/email/start` sends a Services account login code. It is the only way to make anyone send email through us without paying. The email has a fixed template that holds only a code, so it is of little use for spam.
- `POST /tenant-links` with `{ public_key, local_tenant_id, tenant_name, server_origin, server_version }` creates a pending link. A pending link expires an hour after it is created.
- `POST /tenant-links/:id/rekey` replaces a link's key. It needs a one-time code that only the link's owner can create, and the code is too long to guess.

All caps are counted in D1. The Workers rate limit binding only supports 10- and 60-second windows, so it only absorbs per-IP bursts on these three endpoints.

| Cap | Counts | Limit |
| --- | --- | --- |
| Services login codes per recipient and IP prefix (/24 or /64) | `account_login_codes` | 5 an hour, 10 a day |
| Services login codes per recipient, from any IP | `account_login_codes` | 100 a day |
| Services login codes per IP prefix | `account_login_codes` | 30 a day |
| Services login codes, total | `account_login_codes` | 1,000 a day, well under the SES daily quota |
| Pending links per IP prefix | `tenant_links` | 20 a day |
| Pending links, total | `tenant_links` | 2,000 a day |
| Tenant emails per tenant, except `login_code` | audit events | 500 a day, or 50 a day while the subscription is `trialing` |
| Tenant emails per tenant and recipient, except `login_code` | audit events | 20 a day |
| `login_code` emails per tenant (event `login_code_sent`) | audit events | 200 a day |
| `login_code` emails per tenant and recipient | audit events | 10 a day |
| Tenant emails per recipient across all tenants, except `login_code` | audit events | 50 a day |
| APNs signatures per tenant | audit events | 10 a day |

`login_code` has its own buckets and is exempt from the cross-tenant cap. Anyone can ask a tenant's server for login codes, so this stops them from using up the tenant's other email, and stops one tenant from using up another tenant's admin's login emails. The Mattrax server must also rate-limit its own login-code requests.

Each email request has exactly one recipient. To reach several admins, the server queues one outbox row per admin.

A request over a cap gets `429 rate_limited` with `retry-after` and stays queued in the server's outbox.

**The SES daily sending quota is shared by every tenant**, so it is an outage risk, not only an abuse risk.
- If SES reports a quota or throttling error, the Worker answers `503 services_unavailable` with a `retry-after` at the next UTC midnight, so queued emails wait rather than fail.
- The Worker records every email it sends as an audit event, including its own (re-key notices, renewal reminders, alerts). We raise the SES quota in AWS if it ever becomes an issue.

### Vendor key in AWS KMS

The Apple MDM vendor private key is generated inside KMS as a non-exportable `RSA_2048` `SIGN_VERIFY` key. It never exists outside KMS, not even on a laptop.

The key is a **multi-Region primary key** (`MultiRegion: true`, so its ID starts with `mrk-`). KMS only allows this to be set when a key is created, so we set it now. Today there is one copy, in `us-east-1`. Later we can add `AWS::KMS::ReplicaKey` copies in other regions. Each copy has the same key material, so a signature from any region verifies against the same vendor certificate, and the Worker can sign in the region nearest to it. The IAM role is global, and its policy can then list the replica ARNs.

- The Worker uses a Cloudflare `federatedCredential` binding (`provider: "aws"`). Cloudflare exchanges the Worker's OIDC token for a 15-minute STS session and signs the request with SigV4 outside the Worker. The Worker never holds an AWS key, a JWT or temporary credentials.
- The IAM role trusts `oidc.cloudflare.com/accounts/<account>/federated` with `sub = worker:<worker id>` and `sts:RoleAuthorizedByIdp = true`. Its permissions are `kms:Sign` and `kms:GetPublicKey` on the vendor key ARN, `ses:SendEmail` from `hello@mattrax.app` and `services@mattrax.app` on the `mattrax.app` identity, and `cloudtrail:LookupEvents`. `GetPublicKey` is used only when building a CSR.
- The Worker signs the SHA-256 digest of the tenant CSR with `RSASSA_PKCS1_V1_5_SHA_256` and `MessageType: DIGEST`. The signature is deterministic, so signing the same CSR twice gives the same plist.
- The key ARN is a `text` binding. The vendor certificate is public and lives in D1 (see renewal below).
- **Monitoring.** CloudTrail records every `kms:Sign` call, which gives an independent audit of vendor signing. The Worker's daily cron polls CloudTrail with `LookupEvents` for any `kms:Sign` by a caller other than the Worker's role and for any `PutKeyPolicy`, `ReplicateKey`, `CreateGrant`, `ScheduleKeyDeletion` or `DisableKey` on the vendor key, and emails `hello@mattrax.app` through SES. This replaces CloudWatch alarms and SNS. CloudTrail's default 90-day event history records the KMS events; no trail or S3 bucket is needed.
- **Renewal keeps the same key.** Apple issues the vendor certificate for whatever CSR we upload, and nothing ties a certificate to a fresh key. We create a new key only if the old one may have been misused, for example if CloudTrail shows `kms:Sign` calls we cannot account for. Rotating on a schedule would buy little: KMS never exports the key, so the remaining risk is someone misusing the role, and a new key does nothing about that.
- **The infrastructure is in the repository.** `apps/landing/infra/` holds a CloudFormation template deployed by the Infra GitHub Actions workflow through AWS OIDC. The stack lives in `us-east-1` and needs no Terraform state. The template defines:
  - the Cloudflare OIDC provider;
  - the IAM role, trusting only this Worker;
  - the multi-Region KMS key, with `DeletionPolicy: Retain` and `UpdateReplacePolicy: Retain`. Its key policy:
    - keeps the account root as administrator, which KMS requires;
    - explicitly denies `kms:Sign` to every principal except the Worker's role, using `ArnNotEquals aws:PrincipalArn`, so an IAM grant elsewhere cannot sign;
    - denies `kms:ScheduleKeyDeletion`, `kms:ReplicateKey`, `kms:UpdatePrimaryRegion` and `kms:CreateGrant` to everyone except a named break-glass role. A replica key has its own key policy, so unrestricted replication would let someone sign with the same key material elsewhere;
  - no CloudTrail trail; the Worker's cron reads CloudTrail's default 90-day event history with `LookupEvents`.
  The Worker ID and Cloudflare account ID are template parameters. The GitHub Actions role (`mattrax-gh-actions`) and repository variable `AWS_ROLE_ARN` are one-time setup, documented in `infra/README.md`. Whoever can merge to `main` controls the vendor key's trust policy, so `apps/landing/infra/` has a CODEOWNERS entry and `main` requires review.
- **Local development and tests** use an in-memory `Vendor` layer with a generated test key. `federated_credential` bindings only work against the deployed Worker.

### Vendor certificate renewal

Apple's MDM Vendor CSR Signing certificate lasts a year and can only be issued in the Apple Developer portal. The App Store Connect API's certificate types do not include it, so renewal cannot be fully automated without scripting the portal behind an Apple ID and two-factor login. That would be fragile and would need a stored Apple session secret.

The Worker does everything except the one upload to Apple:

1. A daily cron trigger checks the live certificate. When there is no live certificate, or it expires within 30 days, and no CSR is pending, the Worker builds a CSR for the KMS public key, has KMS sign it, and stores it in `vendor_certificates`.
2. While a CSR is pending, the cron emails the operator (`OPERATOR_EMAIL`, a constant set to `hello@mattrax.app`) every day. Each email contains a fresh upload link, `/services/vendor#token=<random>`, valid for 3 days. The token is in the URL fragment, so it never reaches server logs or `Referer` headers; the page sends it in the upload request. Only the token's hash is stored, in `vendor_upload_tokens`. The page offers the CSR for download and a form to upload the certificate Apple returns. The upload is how the operator marks renewal as done.
3. The operator downloads the CSR, uploads it in the Apple Developer portal and downloads the `.cer` Apple returns.
4. The operator uploads the certificate with `POST /services/vendor/certificate`, which requires an unexpired upload token. The Worker accepts the certificate only if:
   - it chains to an Apple WWDR intermediate and the Apple root. `apple.ts` bundles every current WWDR intermediate and picks the one that issued the certificate, and the plist chain uses that same intermediate;
   - it is an MDM vendor certificate, identified by the Apple extension that marks it. We confirm the exact OID against the first real certificate;
   - its subject carries our Apple Team ID (`APPLE_TEAM_ID`, a constant in `constants.ts`). The CSR is public, so another Apple team could submit it in its own portal and get a valid certificate for our key; this check rejects that certificate;
   - its public key equals the public key in the pending CSR, so the upload needs no KMS call;
   - it is already valid (`notBefore` is in the past) and expires later than the live certificate.
5. Once it passes, the Worker makes it live in one `db.batch` (clear the old live row, set the new one), deletes the upload tokens and emails the operator. Push certificates that tenants already hold keep working, because Apple checks the vendor signature only when a push certificate is issued.

`GET /services/vendor/csr` needs no authentication: the CSR contains only the public key, and it is served from D1, so requests never call KMS. The upload is limited by size and per IP.

Worker health still fails 7 days before expiry, as a backstop if the emails are missed.

### Secrets

Two Cloudflare secrets remain, both for Stripe, which has no workload identity:

- a **Stripe restricted API key**, limited to the resources we use;
- the **Stripe webhook signing secret**. The webhook handler verifies `Stripe-Signature` and handles only these events:
  - `checkout.session.completed`;
  - `customer.subscription.created`, `customer.subscription.updated` and `customer.subscription.deleted`.

  Stripe can deliver events late or out of order, so the handler never stores status from an event body. It fetches the subscription from the API and stores its current status. Two handlers running at once could still store an older status last, so the stored status is only a cache:
  - before refusing a call with `billing_required`, the Worker fetches the subscription again (or, if it has none yet, the link's Checkout session) and stores the result, at most once a minute per link (`stripe_checked_at`), so a refused server that keeps calling cannot burn our shared Stripe rate limit;
  - the daily cron lists every subscription through Stripe's paginated list API and stores each status.

### Billing

- Each tenant has at most one live Stripe subscription, meaning one whose status is not `canceled` or `incomplete_expired`. Price IDs come from Worker config.
  - Every Checkout session sets `client_reference_id` and `subscription_data.metadata.link_id` to the link ID, so any Stripe object leads back to its link.
  - A link stores its `checkout_session_id` and reuses it while Stripe reports it `open`, rather than creating a second session.
  - If a subscription arrives for a link that already has a different live subscription, or for a link that is revoked or no longer exists, the Worker cancels it immediately.
- **Self-hosted linked to Services:** $10 per tenant per month, with no device charge. A payment method is required when linking, and the first 30 days are free, so an unused or experimental tenant costs nothing. Stripe models the free period as `trial_period_days: 30`. The UI says "free until <date>" and never "trial".
- **Hosted Mattrax Cloud:** the first 5 active devices per tenant are always free, and each device after that is $3 per month. This is a Stripe graduated price: $0 for units 1–5, then $3. A device is active in a billing period if it made any authenticated management check-in (MDM, DDM, or Windows or Android sync) during it, and a device that unenrolls mid-period still counts for that period. There is no free period and no per-tenant charge.
- **Cloud never blocks enrollment.** A Cloud tenant with no billing can keep enrolling past 5 devices. The Cloud UI shows an "Add billing" banner to the tenant's admins, and they get a `cloud_device_limit` email when the tenant first goes over 5. Adding billing redirects to Stripe Checkout and back, and "Manage billing" opens the Stripe Customer Portal. Cloud customers only ever see Stripe pages, never mattrax.app.
- **We mirror Stripe's subscription status rather than building our own state machine.** The Worker stores `stripe_status`. Every response to a signed request carries a `Mattrax-Billing-Status` header, so the server keeps its warnings current without extra calls. The Worker decides:
  - **Self-hosted links:** `trialing` and `active` are allowed, and `past_due` is allowed with a warning. Every other status, including none and any status we don't recognise, is refused with `billing_required`. The header carries the Stripe status, or `none`.
  - **Hosted links are always allowed.** The header is `active` or `past_due` while those are the subscription's status, and `free` otherwise. A hosted tenant that stops paying drops back to the free tier, the same as one that never paid.
- **Login codes are never refused for billing.** `login_code` emails skip the billing check but still count against caps, so admins can always sign in to fix billing.
- Dunning uses Stripe's built-in Smart Retries and emails. When retries run out, Stripe sets the subscription to `unpaid`. We configure Stripe so that happens after 7 days.
- Cancellation happens at period end through the Customer Portal. Stripe keeps the status `active` until the period ends, so we need no extra logic. Pausing is disabled in the Portal configuration.
- **Resubscribing.** A self-hosted tenant with no live subscription (none, `canceled` or `incomplete_expired`) gets a new Checkout session, with no free period, from its page on mattrax.app. A tenant whose subscription is `unpaid` pays the open invoice through the Customer Portal, which is configured to show invoices; paying it makes the subscription `active` again.
- `GET /tenants/me` is never refused for billing. It only carries the billing header, so a server can always learn its state.
- **Unlinking or revoking** a tenant sets the link's status to `revoked` and keeps the row, so its subscription can still be found. The subscription is set to cancel at period end, and any open Checkout session is expired. A subscription that later arrives for a revoked link is cancelled immediately, the same as one for a missing link. A revoked link answers `link_revoked` and can never be re-keyed or reactivated; the tenant unlinks locally and links again to get a new one.
- Existing APNs certificates keep working until they expire. Refusing a call only stops *new* signing, email and future services.
- **Accepted risks:** one paying tenant can use up a person's cross-tenant cap of 50 emails a day, which blocks other tenants' non-login emails to that person for the day. Every send is attributable, and we revoke abusive links. A Cloud tenant can go over 5 devices and never add billing. We will tighten this later if it becomes a problem. Every self-hosted tenant gets its own 30 free days, including after an unlink and relink. APNs signing is allowed during the free period. That means someone could link, sign, cancel and get a year of push for free. Each attempt needs a card and leaves an audit trail, and we accept that risk to keep onboarding simple.

### Health checks

The Mattrax server's `GET /api/v1/health` reflects only whether the process can serve traffic: storage and the depot. It never fails because of Services, billing or certificate expiry. Docker and orchestrators restart a container whose health check fails, and a restart fixes none of those problems, so failing on them would only cause a restart loop.

The health endpoint is public, so it never shows per-tenant state. Per-tenant warnings (for example `apns_certificate_expiring`, `services_billing_required`, `services_outbox_stuck`) appear in the authenticated `GET /api/v1/tenants/{tenant}/services`, tenant settings and `mttx services status`. `mttx services retry` and the settings page's retry button ask the server to make a signed `GET /tenants/me`, which clears a stale error once the admin fixes billing. Linked tenants also get an `apns_certificate_expiring` email 30 days and 7 days before their push certificate expires.

Single-tenant and multi-tenant servers behave the same way.

The Worker's own `GET /services/api/v1/health` returns 503 when there is no live vendor certificate or it expires in less than 7 days. It reads only D1 and never calls KMS. A KMS outage shows up as failed signing calls, which return `services_unavailable`.

### Keeping Cloud code out of core

- Core Mattrax knows only about tenant service links, the outbox and health.
- An optional `cloud` feature, enabled in the hosted image, creates links for hosted tenants, shows the billing banner, starts Checkout and Portal sessions through the Worker, and reports device usage. Core handlers never call Stripe or Cloud database code, and the Cloud server never holds a Stripe key.
- The Cloud server proves who it is with an ML-DSA-65 **platform key**, signed the same way as tenant requests. The Worker config holds up to two platform public keys at once (`platform:1` and `platform:2`), so the key can be rotated without downtime. This adds no shared secret.

## Simplicity rules

1. One ID (`tl_...`) per tenant.
2. Stripe is the source of truth for billing. The Worker caches only `stripe_subscription_id`, `stripe_status` and the open `checkout_session_id`.
3. Services writes that can wait (email and APNs signing) go through the outbox, and the outbox row ID is the request's idempotency key. Link creation is idempotent by public key. Other calls are interactive, and the person retries them.
4. The audit log is the record of activity. Emails and signatures are audit events, and tenant caps count audit events.
5. Email templates live in code. We store only the template ID and redacted metadata.
6. A link has exactly one key at a time. Re-keying swaps it in one step, so there is no pending key.
7. Every state change is one conditional statement (`UPDATE ... WHERE <expected state>`), and the Worker treats `meta.changes = 0` as "someone else got there first". This covers approval, code attempts, activation, revocation and the re-key swap.

## Request signing

```text
X-Mattrax-Key-Id: <key id>
X-Mattrax-Request-Id: <outbox row ID, or random for other requests>
X-Mattrax-Timestamp: 1760000000
X-Mattrax-Server-Version: <version>      (optional; the Worker records it on the link)
Authorization: Mattrax-Signature ml-dsa-65=<base64url>
```

The key ID says which key signed and which endpoints it may call:

| Key ID | Signed by | May call |
| --- | --- | --- |
| `tl_...` | the link's current key | `/tenants/me*`. While the link is pending, only `GET /tenants/me`, which answers `link_not_active`. |
| `sha256:<hex>` | a new key, whose public key is in the body | `POST /tenant-links`, `POST /tenant-links/:id/rekey` |
| `platform:1`, `platform:2` | the Cloud platform key | `/internal/cloud/*` |

For a `sha256:` key ID, the Worker computes the fingerprint of the public key in the body and rejects the request unless it matches the header, before verifying the signature.

The signature covers these lines, joined by `\n`:

```text
MATTRAX-SERVICES-SIG-V1
METHOD
request-target (the raw path and query as sent, including /services/api/v1)
timestamp
request-id
lowercase-hex-sha256(body)   (the hash of "" for an empty body)
key-id
```

- The first line separates these signatures from any other use of the key, so ML-DSA's context string stays empty.
- The Worker rejects a request whose signature does not verify (`401 signature_invalid`) or whose timestamp is more than 5 minutes off. A request signed by a link's previous key gets `403 link_key_replaced` instead; the previous key is used only to give that answer and never authorises anything.
- Within the 5-minute window, a captured read can be replayed. Requests travel over TLS and reads change nothing, so we accept that. Writes are idempotent by request ID.
- API paths use only `[A-Za-z0-9_/-]`, so URL normalization cannot change the signed target.
- A retry signs again with a fresh timestamp and the same request ID.

**Idempotency for tenant writes** (email and APNs signing):

1. The Worker looks up `(tenant_link_id, request_id)` in `audit_events`.
   - A `done` row with the same body hash: return its stored outcome, without counting against caps.
   - A row with a different body hash: `409 request_id_reused`.
   - A `pending` row reserved less than 2 minutes ago: `409 request_in_progress`, which the server retries.
   - A `pending` row older than that was left by a Worker that died. The Worker takes it over by updating `reserved_at` only if it still has the old value.
2. If there is no row, the Worker reserves one with a single statement. (The link and billing checks run before this, because the cap depends on billing status.) `INSERT ... SELECT ... WHERE (SELECT count(*) ...) < :cap ON CONFLICT (tenant_link_id, request_id) WHERE request_id IS NOT NULL DO NOTHING`. The conflict target repeats the partial index's condition. The `SELECT` must keep a `WHERE` clause (at least `WHERE true`), or SQLite misreads `ON CONFLICT` as part of the `SELECT`. D1 runs it as one atomic statement, so the cap check cannot race. If `meta.changes` is 0, the Worker looks up the row again: if one exists it answers as in step 1, and otherwise the cap is full.
3. When the work finishes, the row becomes `done` and stores its outcome. If the work fails, the Worker deletes the row, so the retry can reserve again.

The stored outcome is the email's message ID, or a hash of the plist. An APNs replay re-signs the CSR, which gives the same plist because signing is deterministic.

## Flows

### Linking a self-hosted tenant

1. `mttx init` offers to link the new tenant. Admins can also run `mttx services link` later. Either way, the CLI calls `POST /api/v1/tenants/{tenant}/services/link` on the Mattrax server. The server refuses if the tenant already has an active link; the admin unlinks first.
2. The server generates a key pair, stores it in the tenant's `tenant_service_links` row with status `pending` (replacing a revoked or replaced row; a pending row is handled as described after step 8), and calls `POST /tenant-links` with tenant and server metadata and the public key. The Worker stores a `pending` link and returns `link_id`, `authorize_url` and an 8-character `user_code`. A repeated call with the same public key returns the same self-hosted link with a new user code and resets the attempts, or only `link_id` once the link is approved or active. The server passes all three, plus the key fingerprint, to the CLI.
3. The CLI shows the user code and fingerprint, then opens the browser.
4. The person signs in by email code and types the user code on the authorize page. A link that someone else sends them is useless on its own. The page also shows the server origin and fingerprint. After 5 wrong codes the pending link expires at once; the server sees `link_not_found` and the admin runs `link` again. Once a link is approved, only the approving account may act on it, and other accounts get `forbidden` without using up attempts.
5. Approving records the person's account on the link, in one statement guarded by `status = 'pending' AND account_id IS NULL`. From then on only that account can continue it: if it returns to the authorize page, it gets the same Checkout URL back without retyping the code. Approval moves the link's expiry to an hour from approval.
6. The Worker sends the person to Stripe Checkout (subscription mode, 30-day trial). The session expires 50 minutes after approval; Stripe allows 30 minutes to 24 hours. The Worker creates the Stripe customer with `customer:<account id>` as the idempotency key, and stores it with `UPDATE accounts SET stripe_customer_id = ? WHERE stripe_customer_id IS NULL`, so two approvals cannot leave two customers.
7. The Worker marks the link `active` when it sees the completed Checkout session, from either of two places: `GET /services/checkout/return?session_id=...`, which fetches the session from Stripe, or the `checkout.session.completed` webhook. The activation statement also stores the session's subscription ID and the subscription's current status, so the link is billable from the first call. Activation is idempotent, so whichever arrives first wins. A completed session activates its link even if the link's expiry has passed. Before answering `link_not_found` for an expired link that has a `checkout_session_id`, the Worker fetches that session and activates the link instead if it is complete. Denying the link, or leaving it pending until it expires, makes it unusable. The cron deletes it 24 hours after it expires, so a late Checkout completion still finds it.
8. Meanwhile the server polls `GET /tenants/me` with key ID `tl_...`, signed with the new key. Polling runs in the server's background, so it carries on if the CLI exits.
   - `link_not_active` means keep polling.
   - `link_not_found` means the link was denied or expired: the server deletes its pending row and the CLI reports the failure.

   Running `mttx services link` again over a pending row first makes one signed `GET /tenants/me` with the old key. On `link_not_active` it replaces the row; if the link is active it adopts it and finishes; on `link_not_found` it deletes the row and starts over. The server deletes a pending row only when it sees `link_not_found`, never by age, so a slow Checkout cannot leave a paid link without its key.
   - Once the link is active, the server marks its row `active` and the CLI finishes.

### Re-keying a link

A link is re-keyed when its server lost the key, or when the tenant moves to a new server. The link keeps its ID, subscription and history, and gets no new free period. Revoked links cannot be re-keyed.

1. The owner signs in on mattrax.app and chooses "Re-key" on an `active` tenant's page. The Worker shows a one-time code, valid for an hour, and stores only its hash on the link. Creating a new code replaces the old one.
2. The admin runs `mttx services link --rekey tl_... --code <code>` against whichever server should hold the link. That server refuses if it already has an active link for that tenant with a different link ID.
   - It saves the new private key first: into a new `pending` row (replacing a pending, revoked or replaced row), or, when re-keying its own active link in place, into a `next_private_key` column next to the current one.
   - Only then does it call the Worker. On success it makes the new key current and marks the row `active`. On `code_invalid` it discards the new key; an active link keeps its old key.
3. That server generates a key and calls `POST /tenant-links/:id/rekey`, signed with the new key. The body holds the public key, the code, and the server's origin and local tenant ID.
4. The Worker reads the link (for the old origin), then swaps the key in one statement: `UPDATE tenant_links SET public_key = ?, previous_public_key = public_key, rekey_code_hash = NULL, ... WHERE id = ? AND kind = 'self_hosted' AND status = 'active' AND rekey_code_hash = ? AND rekey_code_expires_at > ?`. If it changed no row, the Worker reads the link again. If the link's `public_key` already equals the key in the body, an earlier attempt succeeded and the response was lost, so it answers success. Otherwise the code was wrong, expired or already used, and it answers `code_invalid`. The code works once, and a retry of a successful swap is harmless.
5. The Worker emails the owner, from its own address, naming the old and new origins and linking to revoke.
6. The server stores the link as `active`. The old server, if it still runs, gets `link_key_replaced` on its next call. It marks its row `replaced`, fails its pending outbox rows and shows a warning.

Only the owner can start a re-key, so a stranger who knows the link ID cannot spam the owner or block recovery.

**Hosted Cloud tenants** re-key through `POST /internal/cloud/tenants/:id/rekey`, signed by the platform key, because they have no owner. The body names the fingerprint of the key being replaced, and the swap only happens if it still matches, so a replayed request cannot switch back to an older key. As with self-hosted links, a retry whose key is already installed succeeds.

### Hosted Cloud tenant

1. When a Cloud tenant is created, the Cloud module generates the tenant's link key and calls `POST /internal/cloud/tenants`, signed with the platform key. The Worker creates an `active` link with no account and no subscription. A repeated call with the same public key returns the same hosted link. The tenant uses Services right away on the free tier.
2. When an admin chooses "Add billing", the Cloud module calls `POST /internal/cloud/tenants/:id/checkout`. The Worker creates a Stripe customer for the tenant if it doesn't have one (idempotency key `customer:<link id>`, stored with `UPDATE ... WHERE stripe_customer_id IS NULL`), opens or reuses a Checkout session for the graduated device price, and returns its URL. Cloud redirects the admin there and back.
3. "Manage billing" calls `POST /internal/cloud/tenants/:id/portal` and redirects to the Stripe Customer Portal it returns.
4. Once the tenant has a subscription, the Cloud module reports usage with `PUT /internal/cloud/tenants/:id/usage` every hour, and once more within minutes of each period ending.
   - Each report carries the count of distinct devices active in the billing period. The Worker returns the current period's start and end, read from the subscription item, so the Cloud module counts in Stripe's period without talking to Stripe.
   - The Worker accepts a `period_start` equal to the subscription item's current period start, or any earlier start within the last 35 days, which is as far back as Stripe accepts meter events. It timestamps the meter event at the earlier of now and one second before that period ends.
   - Each meter event's `identifier` is `<link id>:<period start>:<report time>`, so no two reports collide. The meter uses `last` aggregation, so repeats are harmless and the bill reflects the latest count. Stripe keeps the usage history.

### APNs CSR signing

1. `mttx apple apns setup` generates the APNs key and CSR on the server and queues an `apns_sign` outbox row that expires after 24 hours.
2. The outbox sends `POST /tenants/me/apns/sign`. The Worker checks the link, billing and cap, signs with KMS, records an `apns_signed` audit event and returns the plist.
3. The server stores the plist on the outbox row, and the CLI reads it from `GET /api/v1/tenants/{tenant}/services/outbox/{id}`. The admin uploads it to Apple and imports the resulting certificate.

### Email

- **Choosing a transport.** A tenant sends email through SMTP when SMTP is configured, and otherwise through Services when it is linked.
- **Queued emails.** The server queues an `email` outbox row with `template_id` and `params` and tries to send it right away. If that attempt fails, the row is retried for 24 hours.
- **Login codes** are sent synchronously with one attempt. A failure returns an error to the person signing in; the code expires after 10 minutes anyway.
- **On the Worker,** each send:
  1. checks the link and billing (login codes skip the billing check);
  2. reserves an audit event against the caps (see Idempotency);
  3. validates the params against the template's schema;
  4. adds tenant and server context;
  5. sends through SES v2 using the AWS federated credential binding;
  6. marks the event `done` with the message ID, or deletes it if sending failed.

### Failure

The server reacts to each error code as follows:

| Code | Server reaction |
| --- | --- |
| Success | Clear the link's error fields. |
| `billing_required`, `services_unavailable`, network errors | Keep the outbox row, retry with exponential backoff, record the error and show a warning in tenant settings and the CLI. |
| `rate_limited`, `request_in_progress` | Wait for `retry-after`, then retry. |
| `link_not_active` | Keep polling while linking. Otherwise treat it as an error and warn. |
| `link_not_found` on a pending row | Delete the pending row. The admin links again. |
| `link_revoked` | Mark the row `revoked`, fail the tenant's pending outbox rows, and show a warning until an admin unlinks or links again. |
| `link_key_replaced` | Mark the row `replaced`, clear its private key, fail the tenant's pending outbox rows, and show a warning: another server now holds the link. |
| `signature_invalid` | Fail the row, and set a link-level error so a warning shows. This happens after a second re-key, when the Worker no longer remembers this server's key. |
| `request_id_reused`, `invalid_template_params`, `invalid_request`, `public_key_in_use` | Fail the row without retrying. These are bugs. |
| `code_invalid` | Report it to the admin. When re-keying, discard the new key. |
| `link_not_found` on an active row | Warn and keep the row. Never delete an active link's key. |

The admin fixes billing on the tenant's mattrax.app page, then runs `mttx services retry` or waits for the next backoff.

## Worker schema (D1)

Timestamps are Unix seconds.

```sql
CREATE TABLE accounts (
  id                 TEXT PRIMARY KEY,            -- acc_...
  email              TEXT NOT NULL UNIQUE,        -- lowercase, verified
  stripe_customer_id TEXT UNIQUE,
  created_at         INTEGER NOT NULL
);

CREATE TABLE account_sessions (
  token_hash TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL                     -- 30 days; logout deletes the row
);

CREATE TABLE account_login_codes (
  id          TEXT PRIMARY KEY,
  email       TEXT NOT NULL,
  ip_prefix   TEXT NOT NULL,                      -- /24 or /64 of the requester
  code_hash   TEXT NOT NULL,
  attempts    INTEGER NOT NULL DEFAULT 0,         -- the code is dead after 5 wrong attempts
  created_at  INTEGER NOT NULL,
  expires_at  INTEGER NOT NULL,
  consumed_at INTEGER
);
CREATE INDEX account_login_codes_email ON account_login_codes (email, created_at);
CREATE INDEX account_login_codes_ip ON account_login_codes (ip_prefix, created_at);
CREATE INDEX account_login_codes_created ON account_login_codes (created_at);
-- Wrong attempts per email per day are summed from attempts on that email's codes.

CREATE TABLE tenant_links (
  id                       TEXT PRIMARY KEY,      -- tl_...
  kind                     TEXT NOT NULL CHECK (kind IN ('self_hosted','hosted')),
  account_id               TEXT REFERENCES accounts(id), -- self-hosted links only; set on approval
  stripe_customer_id       TEXT UNIQUE,           -- hosted links only; self-hosted links bill through their account
  local_tenant_id          TEXT NOT NULL,
  tenant_name              TEXT NOT NULL,         -- 1-64 printable characters
  server_origin            TEXT NOT NULL,
  server_version           TEXT,                  -- updated from a header on every signed call
  public_key               BLOB NOT NULL UNIQUE,  -- raw ML-DSA-65, 1952 bytes
  previous_public_key      BLOB,                  -- only used to answer link_key_replaced
  status                   TEXT NOT NULL CHECK (status IN ('pending','active','revoked')),
  user_code_hash           TEXT,                  -- while pending
  user_code_attempts       INTEGER NOT NULL DEFAULT 0,
  expires_at               INTEGER,               -- while pending
  rekey_code_hash          TEXT,                  -- one-time re-key code from the owner
  rekey_code_expires_at    INTEGER,
  checkout_session_id      TEXT,                  -- open Checkout session, reused until it completes or expires
  stripe_subscription_id   TEXT UNIQUE,
  stripe_status            TEXT,
  stripe_checked_at        INTEGER,               -- last fetch before a billing refusal
  created_ip_prefix        TEXT NOT NULL,         -- for the pending-link caps
  created_at               INTEGER NOT NULL       -- activation, re-key and revocation times are in audit_events
);
CREATE INDEX tenant_links_account ON tenant_links (account_id);

CREATE TABLE audit_events (
  id             TEXT PRIMARY KEY,
  occurred_at    INTEGER NOT NULL,
  account_id     TEXT,
  tenant_link_id TEXT,
  actor          TEXT NOT NULL,                   -- account:<id> | server:<link> | platform | stripe | system
  event          TEXT NOT NULL,                   -- e.g. link_activated, link_rekeyed, email_sent, login_code_sent, apns_signed
  state          TEXT NOT NULL DEFAULT 'done' CHECK (state IN ('pending','done')),
  reserved_at    INTEGER,                         -- while pending; used to take over stale reservations
  request_id     TEXT,                            -- server outbox row ID, for idempotency
  body_sha256    TEXT,
  outcome        TEXT,                            -- e.g. email message ID or plist hash
  recipient      TEXT,                            -- email events only
  metadata       TEXT NOT NULL DEFAULT '{}'       -- redacted, never codes or tokens
);
CREATE INDEX audit_events_tenant ON audit_events (tenant_link_id, event, occurred_at);
CREATE INDEX audit_events_recipient ON audit_events (recipient, occurred_at) WHERE recipient IS NOT NULL;
CREATE UNIQUE INDEX audit_events_request ON audit_events (tenant_link_id, request_id) WHERE request_id IS NOT NULL;

CREATE TABLE vendor_certificates (
  id              TEXT PRIMARY KEY,
  csr_der         BLOB NOT NULL,
  certificate_der BLOB,                           -- NULL while waiting for Apple
  not_after       INTEGER,
  live            INTEGER NOT NULL DEFAULT 0,     -- at most one row is live
  created_at      INTEGER NOT NULL,
  activated_at    INTEGER
);
CREATE UNIQUE INDEX vendor_certificates_live ON vendor_certificates (live) WHERE live = 1;

CREATE TABLE vendor_upload_tokens (
  token_hash TEXT PRIMARY KEY,
  expires_at INTEGER NOT NULL                     -- 3 days after the email that carried it
);
```

A hosted link is created already `active`, with no account. A self-hosted link has no account until someone approves it.

A daily cron deletes old rows: email audit events after 90 days, other audit events after 2 years, login codes and sessions once expired, pending links 24 hours after they expire, expired re-key codes and expired upload tokens. The same cron handles vendor certificate renewal, the email quota check and re-fetching every subscription.

## Server schema (SQLite and MySQL depot)

Shown in SQLite form. The MySQL migration follows the existing convention in `crates/depot-mysql/migrations`: `VARCHAR(n)` keys and timestamps, `VARBINARY`/`BLOB` for key material, InnoDB, `utf8mb4_bin`.

```sql
CREATE TABLE tenant_service_links (
  tenant_id             TEXT PRIMARY KEY REFERENCES tenants(id), -- one link per tenant
  link_id               TEXT NOT NULL UNIQUE,
  status                TEXT NOT NULL CHECK (status IN ('pending','active','revoked','replaced')),
  encrypted_private_key BLOB,                     -- ML-DSA-65 PKCS#8; cleared once replaced
  next_private_key      BLOB,                     -- new key while re-keying in place
  billing_status        TEXT,                     -- last Mattrax-Billing-Status seen
  last_success_at       TEXT,
  last_error_code       TEXT,
  last_error_message    TEXT,
  last_error_at         TEXT,
  created_at            TEXT NOT NULL
);

CREATE TABLE service_outbox (
  id              TEXT PRIMARY KEY,               -- sent as X-Mattrax-Request-Id
  tenant_id       TEXT NOT NULL REFERENCES tenants(id),
  kind            TEXT NOT NULL CHECK (kind IN ('email','apns_sign')),
  payload         TEXT NOT NULL,                  -- encrypted
  state           TEXT NOT NULL CHECK (state IN ('pending','done','failed')),
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at TEXT NOT NULL,
  locked_until    TEXT,                           -- lease, so only one server replica sends a row
  expires_at      TEXT NOT NULL,
  last_error      TEXT,
  result          TEXT,                           -- e.g. signed plist
  created_at      TEXT NOT NULL
);
CREATE INDEX service_outbox_due ON service_outbox (state, next_attempt_at);
```

`done` outbox rows are deleted after 7 days and `failed` rows after 30 days.

## API

Base path: `/services/api/v1`. Errors are `{ code, message }`. `crates/services-sdk` is generated from the OpenAPI document.

**Error codes:**

| Code | Status |
| --- | --- |
| `invalid_request` (malformed body, bad CSR, tenant name out of range, vendor certificate failed a check), `invalid_template_params` | 400 |
| `signature_invalid`, `unauthenticated` | 401 |
| `billing_required` | 402 |
| `link_revoked`, `link_not_active`, `link_key_replaced`, `code_invalid` (user code, re-key code or upload token), `forbidden` | 403 |
| `link_not_found` | 404 |
| `request_id_reused`, `request_in_progress`, `public_key_in_use`, `key_mismatch` (hosted re-key `replaces` is stale) | 409 |
| `too_large` | 413 |
| `rate_limited` | 429 |
| `services_unavailable` | 503 |

**Public**

- `GET /health`
- `GET /services/vendor/csr` (outside the versioned API)
- `POST /services/vendor/certificate` (outside the versioned API; requires an upload token in the request body)
- `POST /auth/email/start`, `POST /auth/email/verify`, `GET /auth/session`, `POST /auth/logout`
- `GET /tenant-links/:id/summary` (for the authorize page; answers only for pending links)
- `POST /stripe/webhook` (verified with `Stripe-Signature`)
- `GET /services/checkout/return?session_id=...` (outside the versioned API; Stripe's success URL, which activates the link and redirects to the tenant's page)

**Browser session.** The session is a `__Host-` cookie with `HttpOnly`, `Secure` and `SameSite=Lax`, so it survives the return from Stripe and links in email. Every browser POST, including `/auth/*`, must carry an `Origin` header equal to `PUBLIC_URL`, so another site cannot sign someone into an attacker's account.

- `POST /tenant-links/:id/approve` with `{ user_code }` returns `{ checkout_url }`
- `POST /tenant-links/:id/deny` with `{ user_code }` (or from the approving account) makes the pending link expire at once
- `GET /account`, `GET /account/tenants`, `GET /account/tenants/:id`
- `POST /account/portal` returns a Stripe Customer Portal URL for the account's subscriptions
- `POST /account/tenants/:id/checkout` returns a Checkout URL for a tenant with no live subscription
- `POST /account/tenants/:id/rekey-code` returns a one-time re-key code
- `POST /account/tenants/:id/revoke`

**Signed by a new key**

- `POST /tenant-links` creates a pending link
- `POST /tenant-links/:id/rekey` with `{ public_key, code, server_origin, local_tenant_id }` swaps the link's key

**Signed by the tenant key**

- `GET /tenants/me` returns link state. Billing status comes in the `Mattrax-Billing-Status` header, as on every signed response. The manage page is always `https://mattrax.app/services/account/tenants/<link id>`, so it is not stored or returned.
- `POST /tenants/me/apns/sign` with `{ csr_der }` returns `{ plist }`
- `POST /tenants/me/email` with `{ template_id, params }` sends the email and returns `{ message_id }`
- `DELETE /tenants/me` unlinks the tenant

**Signed by the Cloud platform key**

- `POST /internal/cloud/tenants` with `{ public_key, local_tenant_id, tenant_name, server_origin, server_version }` creates a hosted link
- `POST /internal/cloud/tenants/:id/checkout` returns a Stripe Checkout URL
- `POST /internal/cloud/tenants/:id/portal` returns a Stripe Customer Portal URL
- `POST /internal/cloud/tenants/:id/rekey` with `{ public_key, replaces }` replaces a hosted link's key
- `PUT /internal/cloud/tenants/:id/usage` with `{ period_start, active_devices }` returns the current `{ period_start, period_end }`

**Mattrax server**

- `POST /api/v1/tenants/{tenant}/services/link` starts linking and returns `authorize_url`, `user_code` and the fingerprint. With `{ rekey_of, code }` it re-keys an existing link instead and returns once the link is active.
- `GET /api/v1/tenants/{tenant}/services` returns link state, warnings, error and outbox count
- `GET /api/v1/tenants/{tenant}/services/outbox/{id}` returns an outbox row's state and result
- `POST /api/v1/tenants/{tenant}/services/retry`
- `DELETE /api/v1/tenants/{tenant}/services`
- CLI: `mttx services link [--rekey tl_... --code <code>] | status | retry | unlink`

**UI**

- Worker: `/services/vendor` (vendor certificate renewal, needs an upload token), `/services/login`, `/services/authorize/:id`, `/services/account`, `/services/account/tenants/:id`
- Server: a Services section in tenant settings that shows link state, warnings, queued items and a retry button. It shows local state, and the retry button asks the server to contact Services.

## Templates

These ship first:

- `login_code` goes only to emails listed as accounts in the tenant's configuration. The Worker cannot see that configuration and trusts the server here. Every link is tied to a card, and the per-tenant-and-recipient cap limits any harm.
- `apns_certificate_expiring`
- `cloud_device_limit`, sent to a Cloud tenant's admins when the tenant first goes over 5 devices.

Services account login codes, re-key notices, vendor renewal reminders and quota alerts are the Worker's own emails, not tenant templates, so no tenant can send them.

`admin_invite` and `security_notice` come later. A breaking change to a template's params needs a new template ID.

Self-hosted tenant emails are sent from `services@mattrax.app` with the display name "Self-hosted Mattrax" and no reply-to, so no tenant needs DNS setup. Their subjects say they come from a self-hosted Mattrax server, and the body opens with a notice naming the server and saying Mattrax does not run it, with an address for reporting abuse. Keeping them apart from `hello@mattrax.app` means they are never mistaken for Mattrax's own mail and cannot harm its reputation. Mattrax Cloud tenants send from `hello@mattrax.app` as "Mattrax", like the Worker's own email.

The tenant name appears only in the body, never in the sender name or subject. A tenant can choose its own name, and putting it in the sender would let someone send "PayPal Security" email from our domain. Every email has an HTML part and a plain text part from one layout in `src/services/email-layout.ts`; tenant-chosen text is escaped and never becomes a link.

## Worker configuration

| Name | Kind | Purpose |
| --- | --- | --- |
| `webcrypto_modern_algorithms` | compatibility flag | ML-DSA-65 in WebCrypto |
| `DB` | D1 | everything in the schema above |
| `PUBLIC_URL` | text | links in email and the `Origin` check |
| `AWS` | federated credential (`aws`, `us-east-1`) | KMS, SES and CloudTrail calls |
| `VENDOR_KEY_ARN` | text | the multi-Region KMS key |
| `PLATFORM_KEYS` | text (JSON object) | up to two Cloud platform public keys, by key ID |
| `STRIPE_PRICE_SELF_HOSTED`, `STRIPE_PRICE_CLOUD_DEVICE` | text | Stripe price IDs |
| `STRIPE_API_KEY`, `STRIPE_WEBHOOK_SECRET` | secret | the two Stripe secrets |
| `BURST_LIMIT` | rate limit binding | per-IP bursts on the three open endpoints |
| daily | cron trigger | renewal, vendor key check, cleanup, subscription re-sync |

Non-secret deployment constants (`MATTRAX_SENDER`, `SELF_HOSTED_SENDER`, `OPERATOR_EMAIL`, `APPLE_TEAM_ID`, `AWS_REGION`, `VENDOR_ROLE_NAME`) live in `src/services/constants.ts`.

## Work order

1. **Vendor signing on KMS.**
   - Add `apps/landing/infra/` (the CloudFormation template, Infra GitHub Actions workflow, README and CODEOWNERS entry) and the `federatedCredential` binding.
   - Swap the `Vendor` layer to KMS.
   - Add `vendor_certificates`, `vendor_upload_tokens`, the renewal cron and the vendor endpoints.
   - Add the expiry check to Worker health.
   - Remove the existing unauthenticated APNs signing flow in the same change, so KMS signing is never reachable without a link. That means every existing Services route, table, binding, secret and request field that this plan does not describe.

   The cron treats "no live row" as "renewal due" and produces the first KMS CSR straight away. APNs signing returns `services_unavailable`, and Worker health returns 503, until that certificate is uploaded, so uptime alerts are paused until then.
2. **Server warnings.** Add per-tenant warnings to the server's tenant Services endpoint, starting with APNs certificate expiry. This is independent of Services and can ship at any point.
3. **Services accounts:** email-code login and the login caps.
4. **Linked and billed tenants:**
   - tenant links with user codes;
   - request signing;
   - `GET /tenants/me`;
   - Stripe Checkout, the verified webhook and the Customer Portal, with billing enforced;
   - the server outbox, APNs signing and email;
   - re-keying;
   - `aws-lc-rs`, checked on every release target, including Windows and arm64 Linux;
   - the depot migration that drops the APNs table's old link columns.

   These ship together because a link cannot activate without Checkout, and signing and email go through the outbox.
5. **Cloud:** hosted provisioning, the free-tier banner, Checkout and Portal redirects, and usage metering.