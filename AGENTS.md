# Mattrax

Open-source device management for Windows, Apple and Android, using each platform's native management protocol.

## Goals

- **Easy to self-host.** Few dependencies, cheap, simple upgrades.
- **Configuration as code.** Fleet desired state in a Git repo; changes reviewed like code.
- **Agent-first.** Agents change, verify and debug with the same tools as humans.
- **Humans stay in control.** Every change tracked, reviewed before reaching devices, easy to roll back. Show impact, flag likely mistakes.
- **Clear device state.** Easy to see what a device should have, has, and why they differ.
- **Validate before deploying.** Catch invalid or risky config early.
- **Proactive.** Administrators define automations that find and fix problems.
- **Composable.** Policies, software and baselines shared and imported, not rewritten.

## Parts

- **Mattrax Server** (`apps/mattrax`, Rust, open source): MDM server. API, sign-in, device protocols, serves web UI. Same binary self-hosted and in Mattrax Cloud.
- **Web UI** (`apps/mattrax/web`, SolidJS): server's admin and enrollment UI.
- **mttx** (`apps/mttx`): CLI for people, agents and CI. Init, validate, deploy, sign in.
- **Device agents**: Android app (`apps/android`, Kotlin shell over `crates/protocols/android-dm-engine`); `apps/mattraxd` daemon (early).
- **Mattrax Cloud** (`apps/mattrax/cloud`, `https://manage.mattrax.app`): Mattrax Server we host, many tenants.
- **Mattrax Cloud Services** (`apps/landing` under `/services`, `https://mattrax.app`, Cloudflare Worker + D1, not open source, only run by us): optional for self-hosted, required by Mattrax Cloud.
  - Mattrax accounts (Better Auth). Mattrax SSO: OIDC provider for any server.
  - Dashboard: each server key is a Mattrax SSO client (client ID and ID token audience are the key ID); Cloud Services issues every Mattrax SSO ID token, so it records the server key each was issued for, and mattrax.app asks that key, live over its connection, which tenants the account has access to. Servers are identified by key, never by origin; the announced origin is only a label and the redirect target.
  - Billing: Stripe is the only record. Each hosted (Mattrax Cloud) tenant is a Stripe customer found by server key and tenant ID. Hosted servers report each tenant's usage; Cloud Services answers its device allowance (`FREE_DEVICES` for an hour without a subscription, unlimited until the period ends with one), which the server stores and enforces, asking again when it expires or would refuse a device, and falling back to the free devices when Cloud Services can't answer after expiry.
  - APNs: holds Apple MDM vendor certificate; signs connected servers' APNs CSRs.

## Working in the repo

- **Layout:** server and API handlers in `crates/server/api-backend`; SQL depot and migrations in `crates/server/depot`; SQL dialects in `crates/ports/sql`; domain types, grants and authz in `crates/core/{domain,grant,authz,machine}`; configuration, policy and definitions in `crates/configuration/*`; device protocols in `crates/protocols/*`; simulator, properties and choice traces in `crates/testing/sim`; fixtures in `crates/testing/testkit`; server and CLI in `apps/{mattrax,mttx}`; web UI in `apps/mattrax/web`; landing and Cloud Services in `apps/landing`; the policy editor is its own Cargo workspace in `apps/editor`. See `docs/developer/index.md` for the full map.
- **Rust tests:** target first: `cargo nextest run -p <crate> -E 'test(<name>)'`. Before pushing: `pnpm rust:test` and `pnpm rust:doc`. `cargo nextest` is much faster than `cargo test` for the workspace and does not run doctests.
- **Rust checks:** `pnpm rust:fmt`; `pnpm rust:clippy`. For editor changes: `cd apps/editor && cargo clippy --locked -- -D warnings`; run `python3 -I .github/scripts/editor-patches.py` if its Cargo patches changed.
- **JS checks:** `pnpm test` runs the landing, web UI and lint-rule suites; `pnpm typecheck` and `pnpm lint` match CI; `pnpm check` runs all three. Don't run `pnpm install` unless dependencies changed.
- **Environment:** set `MATTRAX_SKIP_WEB_BUILD=1` on Rust test/check commands unless testing the web UI build, because debug builds of `mattrax` otherwise run `pnpm build`. MySQL depot and SQL conformance tests run only when `MATTRAX_TEST_MYSQL_URL` is set (for example `mysql://root:root@127.0.0.1:3306/mattrax_test`); SQLite runs without it. Simulator tests read `MTTX_SIM_SEEDS`, `MTTX_SIM_CHOICE_SEEDS`, `MTTX_SIM_TEAR_RUNS` and `MTTX_SIM_HOST`; see `docs/developer/testing.md`.
- **Tests and features:** Rust unit and property tests sit beside their code, integration tests under `crates/*/tests`, simulator tests and regressions in `crates/testing/sim`, journeys in `tests/journeys`, and TypeScript tests as `*.test.ts` beside their source. Search with `rg --files` or `git ls-files`, not `find .`, which walks ignored build and cache directories.
- **CI:** local checks are the fast feedback loop. While CI runs, keep working; when you need the result, use `gh pr checks <pr> --watch --fail-fast` rather than sleep-polling loops.

## Architecture rules

- **Server is stateless.** Many replicas behind a load balancer (MySQL + S3). Durable state only in the depot and file storage. Anything that must hold across requests, restarts or replicas (challenges, replay markers, pending handoffs, run-once cursors) goes in the depot. Run-once periodic work runs under a depot lease. Memory only for self-rebuilding caches.
- **Server is provider-agnostic.** Knows SAML, OIDC, access rules and its Cloud Services connection. No code specific to Entra, Google, GitHub, AWS or any IdP; those live in configuration and `mttx`. The one built-in provider is Mattrax SSO (`mattrax`), a tenant provider every tenant may use when Cloud Services is on.
- **Server stores no credentials and sends no email.**
- **Mattrax Cloud is just a server.** Same binary and code paths. Cloud sets `MATTRAX_TENANT_CREATORS=services`, and its server key is listed in Cloud Services' `HOSTED_SERVER_KEYS`, which makes its tenants hosted. Don't add Cloud-specific behaviour without explicit approval; prefer a generic mechanism.
- **Server settings are environment variables only** (`.env` is loaded in development). No server config file and no setting arguments. Tenant configuration is YAML in the tenant's repository and never holds server settings.
- **Cloud Services is optional.** Everything works with `MATTRAX_SERVICES=off` except what Cloud Services provides. Calls are synchronous; failures go straight back to the user ("Mattrax Cloud Services is having an issue, try again"); no queued retries.
- **Cloud Services never evaluates or caches `tenant.access`; it asks the server live over the server's connection.** Nothing Cloud Services sends changes access on a server.

## Concepts

- **Tenant**: one organisation's managed environment: configuration, devices, deployments. One repo per tenant (`tenant.id`, `tenant.server` in `mattrax.yaml`). Created with a setup secret or a creation grant; its genesis configuration (first active deployment) grants the first administrator.
- **Creation grant**: short-lived ES256 JWT, signed by Cloud Services on behalf of a Mattrax account, that authorises creating one tenant on one server; the server accepts it when `MATTRAX_TENANT_CREATORS` allows the account (`services`, `mattrax:…`). An operator creates tenants with a setup secret instead (`mttx setup-secret`): `MATTRAX_TENANT_CREATORS` lists its SHA-256 as `secret:<hex>`, and the server compares in constant time.
- **Configuration**: files in the tenant repo; desired state: settings, providers, roles and access, policies, software, groups.
- **Provider**: SAML or OIDC identity provider. Mattrax SSO (`mattrax`) is built in when Cloud Services is on and signs in at `/login` without a tenant. Tenant providers (`tenant.providers`): sign-in providers (SAML, or OIDC with `client_id`) at `/login/:tenant`, and token providers (OIDC without `client_id`) whose bearer tokens CI presents (GitHub Actions, AWS, any issuer). Identified by natural identity (OIDC issuer + audience; SAML metadata URL or entity ID + certificate); a session through one works in every tenant that declares the same identity. Every caller is just an identity from a provider; there's no person/workload distinction.
- **Session**: one sign-in on a server through one provider. Not tied to a tenant; each tenant's access rules decide permissions on every request. OIDC sessions rechecked with the IdP every 5 min and last as long as the IdP grant; SAML sessions last `max_session_age`, enforced by each tenant for its own provider. Browser: cookie. CLI: DPoP-bound token from the device flow. With a Mattrax account, `mttx` presents a short-lived Mattrax SSO ID token from Cloud Services instead, bound to its DPoP key by `cnf.jkt`, with no session stored. Server stores no IdP passwords and only hashes of session secrets.
- **Handoff**: a terminal running `mttx` or an Android device hands its sign-in off to the person's browser, which signs in and confirms it with the code the device shows. It expires after 10–15 minutes, and a wrong code cancels it.
- **Permission**: one capability (`deployments:approve`, `devices:manage`, `devices:self-enroll`, `billing:manage`, `audit:read`…). Granted only by roles.
- **Grant**: proof that a principal (an identity, a device or a system task) holds a requirement (a capability such as `secrets:read`, or a combination of them) within a scope: a live tenant, a deleted tenant, the server, or one resource (`On<T>`). `Grant<R, S, P>` in `crates/core/authz`, built on the generic `crates/core/grant`. Only `Authority` mints one, and only the server holds an authority. Depot methods take the grant they need, so the tenant and the audit actor come from the grant, never from loose arguments.
- **Role**: named set of permissions. Built in: `administrator` (all), `self-enrollment` (`devices:self-enroll`). Custom roles in `tenant.roles`. `tenant.access` grants roles by `provider`, narrowed by subject, claims, email or email domain, the same for `mattrax` as for any provider. Permissions are the union of matching entries. Every tenant keeps at least one `administrator` entry on a sign-in provider.
- **Administrator**: person whose permissions include anything besides `devices:self-enroll`.
- **User**: person whose only permission is `devices:self-enroll`; enrolls their own devices.
- **Device**: managed endpoint. Records its user, or none for shared devices.
- **Device action**: server-initiated operation on one device (sync, restart, lock, wipe, unenroll). Queued → delivered → acknowledged → completed/failed; cancellable until the device acknowledges it; undelivered or unanswered commands are resent.
- **Enrollment**: gives a device an identity and management channel. A person signs in and needs `devices:self-enroll`. Entry points: the tenant's enrollment URL (`/enroll/<tenant id>`; public, since enrolling needs sign-in) or Android work-email discovery (`tenant.domain`).
- **Group**: set of devices or users; decides which policies and software apply.
- **Condition**: rule on a policy entry, checked against device-reported facts (OS, version). Chooses what applies; never used for authorisation.
- **Policy**: named set of device settings.
- **Definition**: data describing something configurable (Apple payload or declaration, Windows CSP, Android setting or app configuration, Mattrax configuration): its settings, their types and constraints, docs, and where each applies (OS and version, supervised, enrollment, Windows edition, Android mode, device or user scope). Operating system and third-party app definitions are the same format.
- **Definition source**: versioned set of definitions with a `definitions.yaml` manifest (format major, name, semver version), as a directory or a processed JSON bundle. `mattrax/configurations` publishes the default one.
- **Lint**: a definition-based check on a policy that points at the problem and suggests a fix. Separate from validity (the file is in the correct format and compiles): lints never block saving or deploying, but approving a deployment with lints needs `force`.
- **Software**: application to install.
- **Secret**: sensitive value referenced as `!Secret name@version`; never in the repo; stored encrypted. Versions immutable; new deployments may only use the latest. Delete is soft; referenced versions kept until unused.
- **Audit event**: one record of something that happened in a tenant: who acted (an identity, a device or a system task), from where, what they did and how it ended. Written in the same transaction as the change it records, so an action fails if its event can't be written. Queryable with the audit filter syntax, and kept for `tenant.audit.retention`.
- **Deployment**: immutable snapshot of configuration, files and secrets, identified by a `dpl_` ID. Created like a multipart upload: starting one validates and stores its configuration as a draft and returns the files to upload; finishing it commits the deployment once every file is stored. Drafts are never returned by the API and are deleted, with the files only they uploaded, if not finished within 24 hours. Files (installers, icons, certificates) are stored once per tenant by content hash and shared between deployments. A committed deployment is approved, which activates it. Risky changes record warnings; approval needs `force` to acknowledge. Rollback = approve an earlier deployment. Every activation is logged.
- **Mattrax account**: a person's identity on mattrax.app (passkey or email code). Signs in to servers through Mattrax SSO; `mttx` keeps one account sign-in for every server.
- **Server key**: a server's ML-DSA-65 key, stored in the depot, which identifies it to Cloud Services. On Cloud Services a tenant is identified by server key and tenant ID.

Only add concepts here after approval.

## Style

Code is a functional core inside an imperative shell. The functional core — pure functions, types and sans-IO machines — owns the rules: decisions, validation, derivation, formatting, state transitions and effect plans. It takes explicit inputs (values, `Cx` with time and entropy, grants) and does no I/O, storage, network, wall-clock, randomness or global-state mutation. The imperative shell is a thin adapter: it loads or parses inputs, calls the core, performs the I/O, persistence, network calls, printing or UI updates the core decided on, and maps errors and results to its interface. The shell holds no domain rules and does not branch to re-derive them. If a shell function contains a policy, decision or calculation, move it into the pure core beside its types and leave the shell to apply the result. Flows with more than one stored state or that wait are sans-IO machines (`crates/core/machine`), not decisions spread through the shell.

No useless tests (testing external libraries, tautologies).

Testing: prefer properties over examples. A rule that holds for every input is a `tear-pbt` property beside the code. A rule about the system after any sequence of actions is a property in `crates/testing/sim` (`docs/developer/testing.md`). Flows with more than one stored state, or that wait, are sans-IO machines (`crates/core/machine`): a pure `step`, a reviewed `transitions!` table, state written only through `apply(Transition<M>)`, and thin shells that make no decisions. A check that establishes a fact returns a grant (`Grant<R, S, P>` from `crates/core/authz`, on the generic `crates/core/grant`), and code relying on it takes the grant. Routes name requirements (`InTenant<R>`), handlers receive `Grant<R>`, and depot methods take the grant they need. Every `Implies` impl must be sound, and each is listed in the implication table in `crates/core/authz/src/implications.rs`. Only `Authority` mints grants: the `MattraxAuthority` brand's field is crate-private, so only `mttx-authz` can build a minter. Tests mint grants through the `testing` feature of `mttx-authz`, which the release server must not enable. Grants narrow bugs; they don't replace property tests. A cross-component invariant the types can't express is a safety or liveness property in `crates/testing/sim`. Every bug fix adds its choice trace (`crates/testing/sim/regressions/`) or a regression test. Time, randomness, outbound HTTP and background work go through the injected `Clock`, `Entropy`, `Egress` and `spawn` capabilities, never directly. Code below the HTTP layer takes only the capabilities it uses, not `ApiState`.

## Structure

`deslop-please` runs in CI and must report nothing. There is no allow file. Fix each finding from first principles, never by moving code just to satisfy the rule or by wrapping fields in getters and setters.

- **module-cycle, tangle**: decide which layer each module belongs in. Dependencies point down; a module never imports from a layer above it.
- **field-leak, shallow-module**: find out why each field or function exists and what its callers need, then give them a narrow interface. A record with no invariant is plain data with public fields; a type with an invariant keeps every field private behind operations that keep it. Fix a type's leaks together, not one at a time.
- **wide-directory, long-file**: group by layer or area, so the directory tree shows the structure.
- **time-in-test**: wait for the event the test is waiting for, or pass the clock in and let the test set it.

## Rules

Don't edit `README.md` or add new content to `docs/*` without explicit approval. Update existing docs when behaviour changes.

Every state change records its audit event in the same transaction; reads of sensitive material record one before responding.

No comments in code. No workarounds; fix issues where found.
