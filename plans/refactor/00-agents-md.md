# 00. AGENTS.md

Depends on: none. Land this first, because agents use `AGENTS.md` to understand the target design.

`AGENTS.md` describes the design agents build toward. It is written in terse fragments to save tokens. These concepts are approved by approving this plan: **Provider**, **Role**, **Permission**, **Mattrax account** (renamed from Services account) and **Organisation**. **Service outbox** is removed. In Rules, "Do edit `README.md`" was a typo for "Don't".

## Target `AGENTS.md`

```markdown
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
- **Device agents**: Android app (`apps/android`, Kotlin shell over `crates/android-dm-engine`); `apps/mattraxd` daemon (early).
- **Mattrax Cloud** (`apps/mattrax/cloud`, `https://manage.mattrax.app`): Mattrax Server we host, many tenants.
- **Mattrax Cloud Services** (`apps/landing` under `/services`, `https://mattrax.app`, Cloudflare Worker + D1, not open source, only run by us): optional for self-hosted, required by Mattrax Cloud.
  - Mattrax accounts and organisations (Better Auth). Mattrax SSO: OIDC provider for any server.
  - Billing: one Stripe subscription per organisation covering its tenant links.
  - APNs: holds Apple MDM vendor certificate; signs tenants' APNs CSRs.
  - Dashboard: linked tenants' status from heartbeats; emails organisation owners and admins.

## Architecture rules

- **Server is stateless.** Many replicas behind a load balancer (MySQL + S3). Durable state only in the depot and file storage. Anything that must hold across requests, restarts or replicas (challenges, replay markers, pending approvals, run-once cursors) goes in the depot. Run-once periodic work runs under a depot lease. Memory only for self-rebuilding caches.
- **Server is provider-agnostic.** Knows SAML, OIDC, access rules and signed Cloud Services calls. No code specific to Entra, Google, GitHub, AWS or any IdP; those live in configuration and `mttx`. The one built-in provider is Mattrax SSO, the server sign-in default when Cloud Services is on.
- **Server stores no credentials and sends no email.**
- **Mattrax Cloud is just a server.** Same binary and code paths. The platform key (`MATTRAX_CLOUD_PLATFORM_KEY`) turns on Cloud defaults: Mattrax SSO for server sign-in with no login restriction, and linked tenant creation trusted by Cloud Services. Don't add Cloud-specific behaviour without explicit approval; prefer a generic mechanism.
- **Server settings are environment variables only** (`.env` is loaded in development). No server config file and no setting arguments. Tenant configuration is YAML in the tenant's repository and never holds server settings.
- **Cloud Services is optional.** Everything works with `MATTRAX_SERVICES_URL=off` except what Cloud Services provides. Calls are synchronous; failures go straight back to the user ("Mattrax Cloud Services is having an issue, try again"); no queued retries.

## Concepts

- **Tenant**: one organisation's managed environment: configuration, devices, deployments. One repo per tenant (`tenant.id`, `tenant.server` in `mattrax.yaml`). Created by a person signed in at the server level; genesis configuration (first active deployment) grants them `administrator` by subject (linked: also the organisation's owners and admins).
- **Configuration**: files in the tenant repo; desired state: settings, providers, roles and access, policies, software, groups.
- **Provider**: SAML or OIDC identity provider. Server provider (env; Mattrax SSO by default) at `/login`, for everyone the server trusts, including tenant creators. Tenant providers (`tenant.providers`): sign-in providers (SAML, or OIDC with `client_id`) at `/login/:tenant`, and token providers (OIDC without `client_id`) whose bearer tokens CI presents (GitHub Actions, AWS, any issuer). Identified by natural identity (OIDC issuer + audience; SAML metadata URL or entity ID + certificate); a session through one works in every tenant that declares the same identity. Every caller is just an identity from a provider; there's no person/workload distinction.
- **Session**: one sign-in on a server through one provider. Not tied to a tenant; each tenant's access rules decide permissions on every request. OIDC sessions rechecked with the IdP every 5 min and last as long as the IdP grant; SAML sessions last `max_session_age`, enforced by each tenant for its own provider. Browser: cookie. CLI: DPoP-bound token from the device flow. Server stores no IdP passwords and only hashes of session secrets.
- **Permission**: one capability (`deployments:approve`, `devices:manage`, `devices:self-enroll`…). Granted only by roles.
- **Role**: named set of permissions. Built in: `administrator` (all), `self-enrollment` (`devices:self-enroll`). Custom roles in `tenant.roles`. `tenant.access` grants roles by `provider`, narrowed by subject, claims, email or email domain; permissions are the union of matching entries. Every tenant keeps at least one `administrator` entry on the server provider.
- **Administrator**: person whose permissions include anything besides `devices:self-enroll`.
- **User**: person whose only permission is `devices:self-enroll`; enrolls their own devices.
- **Device**: managed endpoint. Records its user, or none for shared devices.
- **Device action**: server-initiated operation on one device (sync, restart, lock, wipe, unenroll). Queued → delivered → acknowledged → completed/failed; cancellable before delivery.
- **Enrollment**: gives a device an identity and management channel. A person signs in and needs `devices:self-enroll`. Entry points: the tenant's enrollment URL (random, rotatable token) or Android work-email discovery (`tenant.domain`).
- **Group**: set of devices or users; decides which policies and software apply.
- **Condition**: rule on a policy entry, checked against device-reported facts (OS, version). Chooses what applies; never used for authorisation.
- **Policy**: named set of device settings.
- **Software**: application to install.
- **File**: binary asset referenced by configuration (installer, icon, certificate); stored by content hash.
- **Secret**: sensitive value referenced as `!Secret name@version`; never in the repo; stored encrypted. Versions immutable; new deployments may only use the latest. Delete is soft; referenced versions kept until unused.
- **Deployment**: immutable snapshot of configuration, files and secrets. Created, then approved, which activates it. Risky changes record warnings; approval needs `force` to acknowledge. Rollback = approve an earlier deployment. Every activation is logged.
- **Mattrax account**: a person's identity on mattrax.app (passkey or email code). Signs in to servers through Mattrax SSO.
- **Organisation**: group of Mattrax accounts (owner, admin, member) on mattrax.app. Stripe customer; owns tenant links. Members get tenant roles via an access entry on the `https://mattrax.app/orgs` claim (`<org>/<role>`).
- **Tenant link**: connects a tenant to an organisation. ID `tl_...`; server calls signed with the link's ML-DSA-65 key, held only by the server. Self-hosted links need the organisation's subscription; Mattrax Cloud links are metered and can't be unlinked.

Only add concepts here after approval.

## Style

No useless tests (testing external libraries, tautologies).

Testing: prefer properties over examples. A rule that holds for every input is a `tear-pbt` property beside the code. A rule about the system after any sequence of actions is a property in `crates/sim` (`docs/developer/testing.md`). Flows with more than one stored state, or that wait, are sans-IO machines (`crates/machine`): a pure `step`, a reviewed `transitions!` table, state written only through `apply(Transition<M>)`, and thin shells that make no decisions. A check that establishes a fact returns a proof value (`Authorized<P>`, `VerifiedToken`, `DeviceAuthenticated`, `System`), and code relying on it takes the proof. Proofs narrow bugs; they don't replace property tests. A cross-component invariant the types can't express is a safety or liveness property in `crates/sim`. Every bug fix adds its choice trace (`crates/sim/regressions/`) or a regression test. Time, randomness, outbound HTTP and background work go through `ApiState` (`Clock`, `Entropy`, `Egress`, `spawn`), never directly.

## Rules

Don't edit `README.md` or add new content to `docs/*` without explicit approval. Update existing docs when behaviour changes.

No comments in code. No workarounds; fix issues where found.
```

## Also update

- `apps/mttx/templates/AGENTS.md`, the file `mttx init` writes into tenant repos. Remove `accounts:`, `deployment promote` and `mttx enrollment show`. Describe `tenant.access`, `tenant.roles`, `tenant.providers` and rollback by approve. Land it with part 08b.