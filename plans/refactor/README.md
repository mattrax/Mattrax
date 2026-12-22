# Refactor plan

Status: ready for review
Date: 2026-12-22

This folder replaces the earlier plans in the repository root: `AGENTS_PLAN.md`, `CLI_AUTH_DPOP_PLAN.md`, `OIDC_PLAN.md`, `PLATFORM_MERGE_PLAN.md`, `SERVER_SIMPLIFICATION_PLAN.md`, `SERVICES_BETTER_AUTH_PLAN.md` and `TENANT_FLOWS.md`. It describes one design. Each part file is a unit of work with its own dependencies and contracts, so parts can be ordered and run in parallel.

This is a greenfield project with no users. Every change is a hard break with no backwards compatibility or migration code. Schema changes edit `0001_init.sql` in `crates/depot-sqlite` and `crates/depot-mysql` directly. `0002_tenant_sso_domains.sql` is deleted, leaving one migration.

## Goals

- **The server stores no credentials and sends no email.** Every caller is an identity from a SAML or OIDC provider: people sign in through sign-in providers, and CI presents bearer tokens from token providers.
- **Sign in once per server.** `/login` works without a tenant. You then list and switch tenants, and can create one.
- **Access is RBAC in configuration.** Roles and access entries in each tenant's YAML decide what everyone can do.
- **The server is stateless.** Any number of replicas share the depot and storage.
- **Mattrax Cloud is just a server.** The same binary, with a few defaults turned on by the platform key.
- **Fewer moving parts.** Every table, route, flow and setting that the new model doesn't need is deleted, not kept around for later.

## The design in one page

**Sign-in has two levels, like AWS's root login and IAM Identity Center start URL.**

- **Server sign-in, `/login`.**
  - It uses the server's one provider:
    - Mattrax SSO when Cloud Services is on;
    - otherwise a SAML or OIDC provider set in env (`MATTRAX_SSO_*`).
  - On a self-hosted server, `MATTRAX_LOGIN_CLAIM` restricts it, for example to an IT group. Those people can create tenants.
- **Tenant sign-in, `/login/:tenant`.**
  - It offers the providers the tenant declares in `tenant.providers` (SAML or OIDC), plus the server provider if the tenant's access entries use it.
  - The CLI uses the tenant from `mattrax.yaml`. Enrollment URLs identify their tenant.

**A session belongs to the server, not to a tenant.**

- A session is one sign-in, identified by the provider's natural identity and the subject:
  - OIDC: issuer plus `client_id`;
  - SAML: metadata URL, or entity ID plus certificate fingerprint.
- Every tenant that declares the same provider identity, or uses the server provider, accepts the session. Its `tenant.access` decides the person's permissions on each request.
- A tenant can never mint a session for another tenant's provider, because the trust root is part of the identity.

**Credentials**

- The web UI uses an HttpOnly cookie.
- `mttx` uses a DPoP-bound token from the device flow.
- CI presents OIDC tokens from a token provider (an OIDC provider without `client_id`): GitHub Actions, AWS outbound federation, or any OIDC issuer.
- There are no third-party OAuth clients, refresh tokens, token scopes or admin token.

**How long sessions last**

- OIDC sessions are rechecked with the IdP every 5 minutes, using its refresh token.
- SAML sessions last the provider's `max_session_age` (default 12 hours). When one expires, the web UI and `mttx` sign in again on their own.
- Faster SAML deprovisioning through SCIM is a follow-up: #1118.

**Tenants**

- **Creating a tenant:** a person signed in through server sign-in creates it.
  - On Mattrax Cloud, and when linking on a self-hosted server, it is created by the Cloud Services link flow.
  - Its genesis configuration grants the creator (or the linked organisation) `administrator`.
- **Deployments:** approving a deployment activates it. Rolling back means approving an earlier one. An append-only activation log records who activated what.

**Cloud Services** (mattrax.app) is optional on self-hosted servers. When used, it provides:

- Mattrax accounts and organisations (Better Auth);
- Mattrax SSO (OIDC);
- billing per organisation;
- APNs CSR signing;
- a dashboard fed by the server heartbeats.

The server calls it synchronously, with no outbox, and its errors go straight to the user.

## Parts

| # | Part | Depends on | Can run in parallel with |
|---|---|---|---|
| 00 | [AGENTS.md](00-agents-md.md) | none | everything |
| 01 | [Server foundations](01-foundations.md) | none | 07, 08a |
| 02 | [Identity, sign-in and sessions](02-identity.md) | 01 | 03 (through the `Caller` contract), 07 |
| 03 | [RBAC: roles, permissions, access, bearer tokens](03-rbac.md) | 01 | 02, 07 |
| 04 | [Tenants and deployments](04-tenants-deployments.md) | 02, 03 | 07, 08a |
| 05 | [Enrollment and devices](05-enrollment-devices.md) | 02, 03, 04 | 06, 07 |
| 06 | [Server ↔ Cloud Services](06-services-server.md) | 01; 04 for linked creation and unlink on delete | 05, 07 (through the Services API contract) |
| 07 | [Cloud Services app (`apps/landing`)](07-services-app.md) | none (contract in 06) | everything |
| 08 | [CLI (`mttx`)](08-cli.md) | 08a: none. 08b: 02, 04, 06. 08c: 08a | server parts |
| 09 | [Web UI: dashboard](09-web-ui.md) | 02, 04. The approval, enrollment and link pages also need 05 and 06 | 07, 10, 12 |
| 10 | [Platform table merge](10-platform-merge.md) | 05 | 06, 07, 08, 09 |
| 12 | [Services UI](12-services-ui.md) | 07 steps 1–4; the link page needs 07 step 6 | every server part, 09 |
| 14 | [State machines](14-state-machines.md) | 14a (`crates/machine`, `machine::sim`, typed errors and client): 01 §8. Then each machine lands with its owning part, so 02, 04, 05, 08b, 10 and 13 depend on 14a | 03, 07, 12 |
| 13 | [Testing system](13-testing.md) | 01 §8, 14a; each property lands with its owning part | every part |
| 11 | [Docs, tests and final removals](11-docs-cleanup.md) | each part updates its own docs and tests; 11 is the final sweep | n/a |

```mermaid
graph LR
  P00[00 AGENTS.md]
  P01[01 Foundations] --> P02[02 Identity]
  P01 --> P03[03 RBAC]
  P02 --> P04[04 Tenants]
  P03 --> P04
  P02 --> P05[05 Enrollment]
  P03 --> P05
  P04 --> P05
  P04 --> P06[06 Services server]
  P01 --> P06
  P07[07 Services app] -.contract.- P06
  P02 --> P09[09 Web UI]
  P04 --> P09
  P05 --> P10[10 Platform merge]
  P08a[08a CLI config + DPoP] --> P08b[08b CLI auth + tenants]
  P08a --> P08c[08c hardware keys]
  P06 --> P08b
  P05 --> P09
  P06 --> P09
  P07 --> P12[12 Services UI]
  P01 --> P13[13 Testing system]
  P01 --> P14a[14a crates/machine + typed client]
  P14a --> P02
  P14a --> P04
  P14a --> P05
  P14a --> P08b
  P14a --> P10
  P14a --> P13
  P02 --> P08b
  P04 --> P08b
```

### Contracts that let parts run in parallel

- **`Caller` and permissions** (`03-rbac.md`). Part 02 produces a `Caller`. Part 03 turns a `Caller` plus the tenant's configuration into a permission set. Both sides can be built against the type before either is finished.
- **Server API** (`crates/api`). The target list of routes is in `02-identity.md`, `04-tenants-deployments.md`, `05-enrollment-devices.md` and `06-services-server.md`. The CLI and web UI build against it, and the OpenAPI document is the source of truth once each route lands.
- **Cloud Services API** (`06-services-server.md` § Contract). It defines the link flow URLs, the signed calls and the Mattrax SSO claims. Parts 06 and 07 build against it independently. `crates/services-sdk` is regenerated from the Services OpenAPI.

## Tracking

| Part | Status | Owner | Notes |
|---|---|---|---|
| 00 | not started | | |
| 01 | not started | | |
| 02 | not started | | |
| 03 | not started | | |
| 04 | not started | | |
| 05 | not started | | |
| 06 | not started | | |
| 07 | not started | | |
| 08a | not started | | |
| 08b | not started | | |
| 08c | not started | | |
| 09 | not started | | |
| 10 | not started | | |
| 11 | not started | | |
| 12 | not started | | |
| 13 | not started | | |
| 14 | not started | | |

## What goes away (summary)

- **Tables:** 40 today → 27 after parts 01–06 → 26 after part 10.
  - Removed (16): `tenant_accounts`, `deployment_accounts`, `logins`, `passkeys`, `refresh_tokens`, `api_tokens`, `oauth_clients`, `oauth_requests`, `enrollment_tokens`, `enrollment_sessions`, `apple_enrollments`, `apple_scep_challenges`, `issued_certificates` (Android, never used), `service_outbox`, `tenant_sso_domains` and `tenant_domains` (becomes `tenants.domain`).
  - Added (3): `ephemeral_values`, `deployment_activations` and `tenant_grants`.
  - Part 10 merges `apple_devices` into `devices`.
- **API routes:** 64 today (61 in `crates/api`, plus 3 for Apple enrollment) → 48.
  - Removed (19): `/me`; promote; enrollment links; both `/.well-known` OAuth routes; `/oauth/authorize`, `/oauth/revoke` and `/oauth/register`; email and passkey sign-in (4); the old enroll session routes (2); the outbox, retry, Cloud checkout and portal routes (4); and `GET /tenants/:tenant/services`, which is folded into `GET /tenants/:tenant`.
  - Added (4): SAML SP metadata, the link callback, enrollment-token rotation and `GET /auth/enrollments/:token`.
  - Apple enrollment goes from 3 routes to 2.
  - The device protocol routes aren't counted. SCEP and the profile service move to per-tenant paths.
- **Env vars:**
  - Removed: `MATTRAX_ADMIN_TOKEN`, `MATTRAX_REGISTRATION`, `MATTRAX_SMTP_URL`, `MATTRAX_EMAIL_FROM`, `MATTRAX_OIDC_*`, `MATTRAX_SAML_*`, `MATTRAX_ALLOW_PRIVATE_CIMD`, and `AWS_REGION` for email.
  - Also removed: `MATTRAX_CLOUD_PLATFORM_KEY_ID`, which is derived from the key, and `MATTRAX_BUCKET_URL`. `mattrax serve` loses `--data-dir`, `--listen` and `<storage-url>`.
  - Added: `MATTRAX_SSO_*` and `MATTRAX_LOGIN_CLAIM`.
  - `MATTRAX_PUBLIC_URL` becomes required.
- **Code:**
  - Server: mail and SES, passkeys and WebAuthn, email codes, the in-memory rate limiter and `ExpiringMap`, client IP handling, DCR and CIMD, refresh tokens and the loopback flow, the outbox and pending-link polling, Cloud provisioning, usage reporting and `Runtime`, registration modes, `tenant_sso_domains` discovery, enrollment links, promote, link re-keying, Android certificates and Android enrollment PKCE.
  - Cloud Services: hand-written accounts, sessions, Checkout and webhook code.
  - State and errors (part 14): the Kotlin `EffectLedger`, `PersistedState`'s `Option` fields and `pending_enrollment`, the unused `CommandState`, the `mdm.rs:58-66` sync special case, string-matched Apple statuses, `Problem { code: String }`, raw client paths, and `crates/testkit/src/android.rs`.
- **Concepts:**
  - Service outbox, enrollment links and codes, and per-token scopes are removed.
  - Administrator and User are redefined by permissions.
  - New concepts: Role, Permission, Provider, Organisation and Mattrax account.

## Decisions made while merging (for review)

These came up while reconciling the earlier plans with the source and with review findings. They're made here so the plan is consistent. Change any of them in the part file that owns it.

1. **The CLI and web UI hold one session per server.** Signing in with a different identity replaces it (02).
2. **Each tenant enforces its own `max_session_age`** against `claims_checked_at`, so no tenant can extend another tenant's sessions. Sessions have no `expires_at` or `last_used_at` (02).
3. **Callbacks never approve anything.** Approving a CLI or Android request always takes an explicit POST from the browser that signed in, and no session exists until `/oauth/token` (02).
4. **Inline SAML identity covers every signing certificate,** and metadata must contain exactly one entity. Fetches driven by tenant configuration go through `SafeResolver` (02).
5. **Server sign-in always requests `offline_access`.** Providers can't set scopes or map claims (02).
6. **Access entries for `provider: server` must narrow.** Entries on token providers must pin `subject` (see 22). A tenant provider can't duplicate the server provider (03).
7. **The documented example CI role is `[deployments:write, secrets:read]`,** because `mttx deployment create` lists secrets. It isn't built in (03).
8. **Genesis grants the creator by `subject`,** and grants only the organisation's owners and admins, not every member (04, 06).
9. **Activation writes the deployment, the access index and the domain in one transaction** (04).
10. **No client IP handling and no `rate_limits` table.** No caller is left that needs them (01).
11. **The link flow keeps no state on the server** before the callback. Re-keying is removed: moving with the database keeps the key, and otherwise you revoke on the dashboard and link again (06, 07).
12. **Cloud tenants can't be unlinked** except by being purged after deletion. Deleting only soft-deletes, so a link survives until purge and restore brings it back (06, 07).
13. **The heartbeat always succeeds** and makes no Stripe call. Billable Cloud devices are metered hourly per organisation, with a flat price and the free allowance per tenant (07).
14. **Mattrax SSO's consent page never shows names claimed by links.** Self-hosted link origins are unverified (06, 07).
15. **A deleted tenant can be restored** by a caller with `tenants:write` under its last active configuration (04).
16. **Android enrollment is bound by the device key.** The code and PKCE are dropped, and token enrollment always needs an approval (05).
17. **Android `issued_certificates` is dropped,** because nothing writes it (05).
18. **SCEP and the Apple profile service use per-tenant paths,** because each tenant has its own CA (05).
19. **`max_devices` moves to `tenant.max_devices`** and applies to both platforms (05).
20. **AWS CI passes its token through `MTTX_OIDC_TOKEN`.** `mttx` doesn't bundle an AWS SDK (08).
21. **Revoking a link stops signing and billing, not access.** The organisation claim also counts revoked links, and only self-hosted links can be revoked from the dashboard (06, 07).
22. **Entries on token providers must pin `subject`.** `provider: server` entries must always narrow, with the organisation claim as the only claim allowed on Mattrax SSO. The rule is applied again at compile time, so a change of server provider can't widen access (03).
23. **Transient SAML NameIDs are refused,** and Entra's standard email attribute is read (02).
24. **Sign-in starts with a POST,** to stop login CSRF. The login claim applies only to sign-ins with no tenant. Sign-ins through a start URL are checked by that tenant (02).
25. **A refresh ends the session if the origin provider's identity changed** (02).
26. **Hosted is decided by origin, not by a URL parameter.** In `create`, genesis grants the organisation only when the approver is the creator. Whoever approves a leaked link URL pays for it and gains nothing (06, 07).
27. **Stripe sync in `setLinkStatus` is best-effort,** and the daily cron repairs it. Self-hosted link servers report their origin in the heartbeat, so a URL change follows through (06, 07).
28. **An OIDC refresh is claimed with an `ephemeral_values` marker.** Only a successful refresh moves `claims_checked_at` (02).
29. **Android approvals hold the full device key.** Completion is idempotent through the `(tenant_id, public key)` device row. Apple's user travels on the issued certificate row (05).
30. **A self-hosted link's reported origin is unverified.** It must pass `isServerOrigin` and can't be a platform origin. The heartbeat has no `deleted` flag: soft-deleted tenants keep counting until purge, and hosted device counts decay through the 30-day window (06, 07).
31. **Run-once work uses a non-releasing lease** (01).
32. **Server settings come only from environment variables.** There's no server config file, no `serve` setting arguments and no `MATTRAX_BUCKET_URL` alias. `dotenvy` still loads `.env` into the environment. Document-valued variables accept `@/path`. Debug builds keep zero-config defaults, including `MATTRAX_PUBLIC_URL`. Tenant `mattrax.yaml` never holds server settings (01).
33. **The heartbeat returns `billing_url`** for the hosted billing warning (06, 07).
34. **The approver types the code** shown by the terminal or Android device. This stops approving a link that arrived on its own. Against phishing, the page's plain wording, the request's age and an "only if you started this" warning are the defence (02, 05).
35. **Every request driven by a tenant provider,** including token, refresh and UserInfo, goes through `SafeResolver`, which also checks IP-literal hosts (02).
36. **No person/workload distinction.** A `Caller` and an `Actor` are just a provider identity, subject, verified email and claims. CI issuers are token providers in `tenant.providers` (OIDC without `client_id`, identity `oidc-token:{iss}#{aud}`, kept apart from sign-in keys), and every access entry uses `provider:`. Bearer tokens are accepted only from token providers. `tenant.sso` becomes `tenant.providers` (02, 03).
37. **Permissions are defined once, in `mttx-domain`.** `config-schema` validates roles and access against them (`unknown-role`, `unknown-permission`), so `mttx validate` catches mistakes offline. The API's markers are generated from the same enum (03).
38. **Every tenant keeps at least one server-provider administrator** (`server-admin-required`). Together with approver self-lockout, this is the lockout protection (03, 04).
39. **New tenants are always linked when Cloud Services is on.** `POST /tenants` has no `link` field. Unlinked tenants exist only with Cloud Services `off`, or after an unlink or revoke (04, 06).
40. **Sessions remember their entry tenant** (`server@<tenant_id>`), so silent re-sign-in after expiry goes back through the same start URL (02).
41. **Protocols come from crates:** `saml` (already used, hardened, fork upstreamed) for SAML, `openidconnect` 4.1 for OIDC sign-in, and `jsonwebtoken` for bearer tokens, all pure Rust. One per-issuer cache feeds both JWT paths, and token-endpoint auth follows discovery (02).
42. **The PKCE verifier is derived** from the state ID with the server secret, never carried in `state` (02).
43. **A token provider can't overlap a sign-in provider's `(issuer, audience)`,** including the server provider's. `Config::validate` takes the server provider kind (`Unknown` offline) (03).
44. **`mttx` talks only to the Mattrax server.** There's no mattrax.app credential in the CLI, Better Auth's schema isn't merged into the Services OpenAPI, and `services-sdk` covers only the signed tenant-link calls. GitHub Actions is detected automatically (06, 08).
45. **On Mattrax SSO servers only the requester can approve a link.** A second `complete` with the same key and a different draft fails. Billing uses two plugin plans on one metered price, so self-hosted Checkout shows the $10 (06, 07).
46. **Both web apps get a real shell.** `apps/mattrax/web` copies the old `apps/web` dashboard shell (sidebar, tenant switcher, user menu, breadcrumb, theme), with only tenant creation, switching, account settings and an overview per tenant (09). `apps/landing` services get the same shell with an organisation switcher and Servers, Members, Billing, Settings and Account pages on Better Auth's framework-free client wrapped for Solid 2 (12).
47. **The services UI has a small set of custom endpoints** (`me/organizations`, organisation links, link detail, revoke, and link-approval create and finish). Billable devices are computed live, not stored (07, 12).
48. **Tests encode properties, not just examples.** `tear-pbt` property tests sit beside the code. `crates/sim` is an in-process, seeded Mattrax world (replicas, CLI actors running the CLI machines, browsers, the real Android `Agent` machine, the Apple protocol client, IdPs, Cloud Services, an attacker) on one paused current-thread runtime with nothing off-thread, built on `machine::sim`. Properties are checked on the request path and against a snapshot after every step. Concurrent steps interleave at `.await` points in the order `tear`'s `StepScheduler` picks. Permanent regressions are labelled choice traces replayed by `cargo test`. `cargo-mutants` checks the suites catch changed logic. MySQL and the real Worker are covered by depot property tests, the Worker's own model test and the journeys, not by sim variants (13).
49. **Time, randomness, outbound HTTP, files and background work are injectable** (`Clock`, `Entropy`, `Egress`, `Files`, `run_once`, `ApiState::spawn`) in every crate the test world links, enforced with clippy `disallowed-methods`. The Worker does the same through Effect's `Clock`, `Random` and `HttpClient` (01, 07, 13).
50. **Clippy enforces the seams across the workspace.** Banned: wall-clock and `std::time::Instant`, `std::thread::sleep`, unseeded randomness, threads and extra runtimes, bare `tokio::spawn`, `reqwest::Client::new`, scattered `std::env::var`, blocking `std::fs`, std `HashMap`/`HashSet`/`RandomState` (as types), `Ulid::generate`, and OS-RNG key generation. Also denied: locks held across `.await` and dropped futures. Exceptions are `#[expect]`s with reasons, limited to the production seam implementations and crates outside the test world. `mttx-client` stops reading the environment (01).
51. **Flows are sans-IO state machines.** A flow with more than one stored state, or one that waits, is a pure `step(state, event, cx) -> Next` in our own small `crates/machine`, wrapped by `machine::run` into a `Transition` that the depot applies with compare-and-set on a row `version`. One transaction may apply several transitions. Aggregates and outside answers enter as events. Effects run after commit, and a leased `sweep::run_once` re-sends due Apple pushes using `last_woken_at`. Android re-delivers on its next connect or sync. Machines: Approval, Tenant, Device, DeviceAction, AppleCommand (linked to its `DeviceAction` and stepped in the same transaction), the Android `Agent`, and the CLI's `SignIn`, `Init`, `Link` and `Wait`. Deployments, sessions, links, Apple user channels and the CLI's single-shot commands stay plain (14).
52. **Typestate and proof values narrow what code can do.** Each state is its own type with transitions only where legal. `Authorized<P>`, `VerifiedToken`, `VerifiedAssertion`, `DeviceAuthenticated` and `System` are values only their checks build. They don't replace any part 13 property (14).
53. **Machines are tested at two levels.** Each machine's `Event` is `Arbitrary`, and a property test runs arbitrary event vectors through it under `cargo test`. The test world logs every applied transition and checks it against the machine's table. The Android DPM ledger is written before each change and reconciled at startup (13, 14).
54. **The simulator works at the effect boundary.** `machine::sim` (feature `sim` in `crates/machine`) treats client↔server traffic and post-commit effects as messages on a simulated network, and offers labelled choices before each step: deliver (with the fate of calls the handler awaits, and an optional crash after the k-th commit), drop, duplicate, delay, fire a timer, inject an action, restart, or `Heal`. Two drivers pick: the `tear` adapter for search and shrinking, and recorded traces (seed, labels, payloads, scheduler picks) for `cargo test`. `Heal` jumps timer to timer, including Cloud Services' daily cron, up to a 97-hour horizon covering every reviewed recovery constant, then liveness must hold (`no-convergence`) (13, 14).
55. **Typed errors and a typed client on the existing `ruse` endpoint constants.** Each endpoint's `Err` becomes its own problem+json enum tagged by `code` (with a shared `CommonError`), the proof sits in the middleware tuple, and `mttx-client` calls by constant instead of raw paths. Branches are sum types, and `Unrecognised` covers a newer server (14).
56. **Waiting CLI flows are machines whose events are typed responses.** `SignIn`, `Init` (embedding `SignIn`) and `Link` run on `mttx-client`. Other commands are plain typed calls. `mttx init` generates the tenant ID and writes `<config>.pending` before `POST /tenants`, which is idempotent on `(tenant_id, requester)` in both modes. On expiry it retries with the same ID, and only `--abandon` discards the file, so an interrupted or retried init can't orphan or duplicate a tenant. `mttx services link` treats an active link as success. Cloud Services' daily cron revokes self-hosted links that have never heartbeated within 72 hours of completion, so a crash after `complete` can't bill forever. Android completion looks up the device by `(tenant, key)` before the approval, so retries survive expiry (04, 07, 08, 14).
