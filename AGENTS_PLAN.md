# AGENTS.md Overhaul Plan

Status: for review
Date: 2026-12-22
Related: `OIDC_PLAN.md`, `SERVICES_BETTER_AUTH_PLAN.md`, `TENANT_FLOWS.md`, `CLI_AUTH_DPOP_PLAN.md`

## Step 1: rewrite `AGENTS.md` to the target design

`AGENTS.md` describes the design agents should build toward, so it's updated first and the other plans are carried out to match it. It is written in terse fragments to save tokens.

**What changes and why:**

- **Parts** is rewritten. It finishes the Cloud Services TODO (auth, billing, APNs), adds the CLI, web UI and device agents, and separates Mattrax Cloud from Mattrax Cloud Services.
- **New "Architecture rules"** section:
  - the server is stateless;
  - the server is provider-agnostic;
  - Mattrax Cloud is just a server, with no Cloud-specific behaviour without explicit approval;
  - Cloud Services is optional, and its errors go straight back to the user;
  - the server sends no email.
- **Concepts:**
  - **Account** becomes **Administrator**, and **User** is redefined. Both are decided by permissions from RBAC (`tenant.roles`, `tenant.access`).
  - **Services account** becomes **Mattrax account**.
  - **Organisation**, **Role** and **Permission** are added _(new concepts, approved by accepting this plan)_.
  - **Enrollment** drops links and codes.
  - **API token** gains OIDC workload tokens.
  - **Tenant**, **Configuration** and **Tenant link** are reworded.
  - **Service outbox** is dropped (see step 2).
  - The rest are tightened.
- **Rules:** fix "Do edit `README.md`…", which reads as the opposite of what's meant (see the open question).

### Draft

\`\`\`markdown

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

- **Mattrax Server** (`apps/mattrax`, Rust, open source): MDM server. API, OAuth, device protocols, serves web UI. Same binary self-hosted and in Mattrax Cloud.
- **Web UI** (`apps/mattrax/web`, SolidJS): server's admin UI.
- **mttx** (`apps/mttx`): CLI for people, agents and CI. Init, validate, deploy, sign in.
- **Device agents**: Android app (`apps/android`, Kotlin shell over `crates/android-dm-engine`); `apps/mattraxd` daemon (early).
- **Mattrax Cloud** (`apps/mattrax/cloud`): Mattrax Servers we host for people who don't self-host.
- **Mattrax Cloud Services** (`apps/landing` under `/services`, Cloudflare Worker + D1, not open source, only run by us): optional for self-hosted, required by Mattrax Cloud.
  - Auth: Mattrax accounts, organisations, invitations (Better Auth). Mattrax SSO, an OIDC provider any tenant can list.
  - Billing: one Stripe subscription per organisation covering its tenant links.
  - APNs: holds Apple MDM vendor certificate; signs tenants' APNs CSRs.
  - Dashboard: linked servers' status from heartbeats; emails organisation owners and admins on expiry.

## Architecture rules

- **Server is stateless.** Runs as many replicas behind a load balancer (MySQL + S3). Durable state only in the depot and file storage. Anything that must hold across requests, restarts or replicas (rate limits, challenges, replay markers, "already sent" flags, scheduler cursors) goes in the depot. Run-once periodic work runs under a depot lease. Memory only for self-rebuilding caches where replicas may disagree. Client IP from the socket, or only from `MATTRAX_CLIENT_IP_HEADER`.
- **Server is provider-agnostic.** Knows OIDC, SAML, claim rules and signed Cloud Services calls. No code specific to GitHub, Google, mattrax.app or any IdP; those live in tenant config and `mttx`.
- **Mattrax Cloud is just a server.** Same binary, config and code paths. Only difference: the platform key (`MATTRAX_CLOUD_PLATFORM_KEY`) makes its link requests trusted by Cloud Services (tenant creation without setup key, hosted links, no Checkout). Don't add Cloud-specific behaviour without explicit user approval; prefer a generic mechanism.
- **Cloud Services is optional.** Everything works with `MATTRAX_CLOUD_SERVICES=off` except what Cloud Services provides. Cloud Services failures go straight back to the user ("Mattrax Cloud Services is having an issue, try again"); no queued retries.

## Concepts

- **Tenant**: one organisation's managed environment: configuration, devices, deployments. One repo per tenant (`tenant.id`, `tenant.server` in `mattrax.yaml`). Created with a genesis configuration (first active deployment) by `mttx init` or the setup page: setup key or admin token when self-hosted; Cloud Services approval on Mattrax Cloud.
- **Configuration**: files in the tenant repo; desired state: settings, identity providers, roles and access, policies, software, groups.
- **Permission**: one fine-grained capability (`deployments:approve`, `devices:manage`, `devices:self-enroll`…). Granted only by roles; no per-token scopes.
- **Role**: named set of permissions. Built in: `administrator` (all), `self-enrollment` (`devices:self-enroll`). Custom roles in `tenant.roles`. `tenant.access` grants roles to people (by `provider` + optional claims/email/email domain) and workloads (by OIDC `issuer` + required claims); permissions are the union of matching entries.
- **Administrator**: person whose roles grant any permission besides `devices:self-enroll`; signs in to web UI and CLI limited to those permissions. Session = one sign-in through one IdP on a server; works in every tenant that configures that IdP lives as long as the IdP grant; claims rechecked with the IdP every 5 min. Server stores no credentials.
- **User**: person whose only permission is `devices:self-enroll`; can enroll their own devices, nothing else. No permissions → no sign-in or enrollment.
- **Device**: managed endpoint.
- **Device action**: server-initiated operation on one device (sync, restart, lock, wipe, unenroll). Queued → delivered → acknowledged → completed/failed; cancellable before delivery.
- **Enrollment**: gives a device an identity and management channel. Self-service: the person signs in through a tenant IdP and needs `devices:self-enroll`; the device records them as its user. No enrollment links or codes.
- **Group**: set of devices or users; decides which policies and software apply.
- **Condition**: rule on a policy entry, checked against device-reported facts (OS, version). Chooses what applies; never used for authorisation.
- **Policy**: named set of device settings.
- **Software**: application to install.
- **File**: binary asset referenced by configuration (installer, icon, certificate); stored by content hash.
- **Secret**: sensitive value referenced as `!Secret name@version`; never in the repo; stored encrypted. Versions immutable; new deployments may only use the latest. Delete is soft; referenced versions kept until unused.
- **Deployment**: immutable snapshot of configuration, files and secrets. Planned → approved, which rolls it out. Risky changes record warnings; approval needs `force` to acknowledge. Rollback = approve an earlier deployment.
- **API token**: the CLI's credential from the server's OAuth device flow; DPoP-bound; is its session (web UI uses a cookie session). No third-party clients. Only hashes stored; no long-lived personal tokens. Workloads (CI) instead present an OIDC token matching a `tenant.access` issuer entry and get that entry's roles (examples grant only `deployments:write`).
- **Mattrax account**: a person's identity on Cloud Services (passkey or email code). Signs in to any server whose tenant lists Mattrax SSO.
- **Organisation**: group of Mattrax accounts (owner, admin, member). Stripe customer; owns tenant links. Members get tenant roles via a `tenant.access` entry on the `https://mattrax.app/orgs` claim.
- **Tenant link**: connects a tenant to an organisation. ID `tl_...`; server calls signed with the link's ML-DSA-65 key, held only by the server. Needs the organisation's subscription; Mattrax Cloud links are hosted and metered.

Only add concepts here after approval.

## Style

No useless tests (testing external libraries, tautologies).

## Rules

Don't edit `README.md` or add new content to `docs/*` without explicit approval. Update existing docs when behaviour changes.

No comments in code. No workarounds; fix issues where found.
\`\`\`

## Step 2: changes the other plans need (now added to them)

These make the code match the rules above. They are added to the existing plans so the work happens before or alongside the matching `AGENTS.md` change.

1. **Remove the service outbox** (`OIDC_PLAN.md`).
   - Its only remaining job after email is removed is APNs CSR signing (`apple_admin.rs:112`, `services.rs`). That becomes a synchronous signed call while the administrator waits. On failure the user sees "Mattrax Cloud Services is having an issue, try again". A lapsed subscription gets its own message.
   - Removes the `service_outbox` table, `ServiceOutboxKind`, the outbox worker, payload encryption, the `expired` APNs request state set by outbox expiry, and `mttx services retry`.
2. **Make the server stateless.** Now `OIDC_PLAN.md` section 2c, which absorbs the former `STATELESS_SERVER_PLAN.md`: the client IP fix, the depot rate limiter for the callers that remain, `ephemeral_values` for SAML replay markers, leases for the heartbeat and claim refresh, and the multi-replica docs. Its Cloud `Runtime` columns are dropped because item 3 deletes that code.
3. **Remove most Cloud-specific code** (`TENANT_FLOWS.md`, `SERVICES_BETTER_AUTH_PLAN.md`):
   - Hosted-link provisioning (`cloud.rs` `provision_tenant`, pending `cloud-pending:` rows, backoff) is replaced by the connect flow in `cloud` mode.
   - Usage metering moves into the heartbeat that every linked server sends, as the active device count. Cloud Services decides whether to bill it (hosted, metered) or ignore it (self-hosted).
   - The device-limit email moves to Cloud Services.
   - `cloud.rs` keeps only signing with the platform key. The per-process `Runtime` state is removed.

## Open questions

None. Rules: "Do edit" is confirmed as a typo for "Don't".
