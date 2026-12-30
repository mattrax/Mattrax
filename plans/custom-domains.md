# Customer domains and hosts

Status: draft, decided with Oscar on 2026-12-30. Two open issues: sign-in on customer hosts (parked for the IdP planning work) and whether an outage of Cloud Services should block approvals that change hosts.

## Problem

A company enrolling devices into Mattrax sees Mattrax hostnames everywhere: `manage.mattrax.app/enroll/tnt_01J…` for the enroll page, `{tenant}.manage.mattrax.app` in every Apple device's MDM `ServerURL`. Less technical people don't trust an unfamiliar domain, and Windows self-service enrollment only works if `enterpriseenrollment.<email domain>` answers discovery on a publicly trusted certificate.

Some of this already exists (`tenant.domain`, `tenant.management_host`, `/.well-known/mattrax-tls`), but it has gaps:

- **One domain per tenant.** Companies often have several email domains (`acme.com`, `acme.co.uk`), and Windows discovery needs one `enterpriseenrollment.` host for each.
- **Any unknown host serves everything.** `HostKind::Other` gets the admin UI and the whole API (`crates/server/api-backend/src/net/hosts.rs`, `allows_path`). A stray CNAME or a mistyped `Host` header puts the admin UI on that name.
- **Nobody issues certificates on Mattrax Cloud.** `apps/mattrax/cloud/README.md` describes CloudFront SaaS Manager steps to run by hand per customer. They were never run.
- **The device host can't change safely.** Changing `management_host` strands Apple devices, and approval only warns.
- **Android discovery needs its own CNAME** (`androidenrollment.<domain>`), so a domain needs three records.

Keeping device traffic on the customer's domain matters: Apple doesn't let a device change its `ServerURL`, so a customer whose devices talk to `manage.acme.com` can later move to a self-hosted Mattrax, or to another MDM, without re-enrolling every device. That's why this plan keeps customer hosts for device traffic instead of removing them.

## Decisions

1. **A tenant declares several domains, plus at most one primary host.** Hosts are tenant-level, not per domain. A domain proves ownership and gives Windows and Android discovery. A host serves the enroll page and device management.
2. **Each device records the host it enrolled through**: the tenant's primary host at that moment, or the default host when there's none. The device keeps using it. Setting a new primary only moves new enrollments.
3. **A host stays declared while any device uses it.** The database enforces this. Deployments that would remove such a host are rejected at creation and again at approval, with no `force` override.
4. **Strict host routing.** Each kind of host serves a fixed, minimal set of routes. Unknown hosts get `421`. Every host except the public one is `noindex`.
5. **Android discovers through the `_mattrax` TXT record first**, then through `https://enterpriseenrollment.<domain>/.well-known/mattrax-android-enrollment`. `androidenrollment.<domain>` goes away.
6. **On Mattrax Cloud, Cloud Services manages CloudFront.** Hosted servers send each tenant's host set to Cloud Services, which creates and updates one CloudFront SaaS Manager distribution tenant per Mattrax tenant.
7. **Self-hosters terminate TLS in their own proxy.** The Caddy on-demand `ask` endpoint becomes opt-in (`MATTRAX_TLS_ASK=on`) and answers only trusted proxies. `mttx domains` lists the exact hostnames for static certificates (nginx, Traefik).
8. **The enroll page offers every tenant sign-in provider through which someone can actually enroll.** That's providers with an access entry granting a role that includes `devices:self-enroll`. There's no per-domain provider list.

## Configuration

`tenant.domain` and `tenant.management_host` are removed.

```yaml
tenant:
  domains:
    - acme.com
    - acme.co.uk
  host: manage.acme.com          # optional; where new devices enroll and the enroll page lives
  retired_hosts:                 # still served for devices that enrolled through them
    - mdm.acme.com
```

With no `host`, new devices use the tenant's default host: `MATTRAX_MANAGEMENT_URL` filled in with the tenant (`{tenant}.manage.mattrax.app` on Mattrax Cloud), or `MATTRAX_PUBLIC_URL` when that's unset. We recommend `manage.<domain>` in docs, `mttx init` and the web UI.

Validation (pure, in `crates/configuration/config-schema`):

- Domains are normalised hostnames, unique, and not themselves an `enterpriseenrollment.` name.
- `host` and every `retired_hosts` entry are plain text (no secret references) and a proper subdomain of a listed domain. A host can't be the apex, because the apex can't hold a CNAME, and can't be an `enterpriseenrollment.` name, which keeps discovery hosts discovery-only.
- `host` isn't in `retired_hosts`, and there are no duplicates.
- A lint (non-blocking) when `domains` or `host` is set but no sign-in provider grants `devices:self-enroll`, because the enroll page would have no buttons.

## DNS records

For each domain:

| Record | Type | Value | Purpose | Required |
| --- | --- | --- | --- | --- |
| `_mattrax.<domain>` | TXT | `mattrax-tenant=<tenant ID>; server=<MATTRAX_PUBLIC_URL>` | Ownership, and Android discovery | Yes, unless the domain is in `MATTRAX_TRUSTED_DOMAINS`. Recommended there too for Android. |
| `enterpriseenrollment.<domain>` | CNAME | `MATTRAX_DOMAIN_TARGET` | Windows discovery, Android fallback | For Windows auto-discovery |

For each host: `<host>` CNAME `MATTRAX_DOMAIN_TARGET`.

The TXT value is parsed exactly: `;`-separated `key=value` pairs, where `mattrax-tenant` must equal the tenant ID and `server` is an HTTPS origin. This replaces today's `contains(tenant_id)` check in `verification_matches`. Domain Connect's `tenant` template changes to this TXT plus the `enterpriseenrollment` CNAME, and the `management-host` template is renamed `host`. Both need a PR to `Domain-Connect/Templates`.

## Depot

Replace `tenants.domain` and `tenants.management_host` (follow the depot's migration convention for MySQL and SQLite):

- `tenant_domains(domain PRIMARY KEY, tenant_id, verified_at)`. A domain belongs to at most one tenant, deleted or not, until the tenant is purged.
- `tenant_hosts(host PRIMARY KEY, tenant_id, domain REFERENCES tenant_domains ON DELETE RESTRICT, primary BOOL)`. At most one primary per tenant (a pure rule in the activation plan, plus a unique partial index where the dialect allows).
- `devices.host NULL REFERENCES tenant_hosts(host) ON DELETE RESTRICT`. `NULL` means the tenant's default host.

The foreign keys make "no device loses its host" a database guarantee. An enrollment that commits after an approval removed its host fails, and so does an approval that would remove a host a device enrolled through in the meantime. There's no window between the check and the write.

Activation writes domain and host changes in its transaction, with one audit event per domain or host added, retired or removed.

Claiming a domain another tenant holds fails approval with "acme.com belongs to another tenant on this server". There are no transfers: the other tenant removes it, or the operator deletes that tenant and it's purged. Transfers can come later if real cases need them.

## Deployments

The pure core (`deploy` planning, beside today's `management_host` warning, which this replaces) takes the new config, the active config, and a count of devices per host. It returns:

- the domains that need a TXT check (new, untrusted)
- the hosts to add, make primary, retire or remove
- errors for any removed host still used by devices, for example "mdm.acme.com is used by 12 devices; keep it in retired_hosts, or unenroll or delete those devices first"

The shell runs the check at deployment creation, so the error shows up at `mttx deploy`, and again inside the approval transaction. Deleting a device record frees its host, so lost devices that never check in don't block cleanup forever.

## Host routing

`Hosts::classify` becomes a lookup over settings and the depot. Its result decides which routes a request may reach:

| Host kind | Example | Serves |
| --- | --- | --- |
| Public | `manage.mattrax.app` | Everything, as today |
| Tenant host (default, primary or retired) | `{tenant}.manage.mattrax.app`, `manage.acme.com` | Device routes (`/mdm/`, `/EnrollmentServer/`, the device `/.well-known/` routes), the enroll page and the API it calls, `/robots.txt`, health |
| Discovery host | `enterpriseenrollment.acme.com` | `/EnrollmentServer/Discovery.svc`, `/.well-known/mattrax-android-enrollment`, `/robots.txt`, health |
| Unknown | anything else, including IP addresses | `421 Misdirected Request`, except health |

Rules:

- A host belonging to a deleted tenant is unknown.
- A device request on a tenant host must be for that host's tenant, or the server answers `421`. A host never reaches another tenant's devices.
- On a retired or default (non-primary) host, `/` redirects to the primary host's enroll page. Device routes keep working.
- Every response on a non-public host carries `X-Robots-Tag: noindex, nofollow, noarchive`. `/robots.txt` there is `User-agent: *` / `Disallow: /`. The public host's `/enroll/` pages also get `noindex`.
- Health stays reachable on any host, so load balancers can check by IP.

This is a breaking change for self-hosters who reach Mattrax through a hostname other than `MATTRAX_PUBLIC_URL`'s.

## Device URLs

`management_url(&tenant)` goes away. Callers instead use:

- `Hosts::enrollment_origin(tenant, primary_host)`: the origin a new enrollment records and hands the device (Apple `ServerURL`, Windows discovery's enrollment and policy URLs, Android's server).
- `Hosts::device_origin(tenant, device.host)`: the origin for an enrolled device.

Windows discovery on `enterpriseenrollment.<d>` finds the tenant by `d` and returns URLs on the enrollment origin. On a tenant host, the host decides the tenant. On the public host, the email domain decides it, as today.

## Android discovery

`crates/protocols/android-dm-engine` (`engine.rs` around the `androidenrollment` lookup):

1. Query TXT `_mattrax.<domain>`. If a record parses, call `<server>/.well-known/mattrax-android-enrollment?domain=<domain>`.
2. Otherwise call `https://enterpriseenrollment.<domain>/.well-known/mattrax-android-enrollment?domain=<domain>`.
3. Otherwise fail with an error that names both.

The server answers only for a domain one of its live tenants has verified (or trusts). So a TXT record pointing at a server doesn't enroll anyone into a tenant that hasn't claimed the domain. The app's `NetworkAdapter.dnsLookup` gains TXT parsing next to its CNAME parsing. A self-hoster who doesn't need Windows discovery can enroll Android by work email with no certificate for any customer name.

## Enroll page providers

A pure function in `config-schema`: `enrollment_providers(config, services_on) -> Vec<ProviderKey>`. It returns the sign-in providers (SAML, or OIDC with `client_id`, plus `mattrax` when Cloud Services is on) for which some `tenant.access` entry with that provider grants a role whose permissions include `devices:self-enroll`. `administrator` counts, since it holds every permission. Email, claim and subject narrowing don't change the answer: we can't know in advance who will sign in, only whether anyone through that provider could. The enroll page shows these as buttons, and shows "This organisation hasn't set up enrollment" when the list is empty. Property: a provider is listed if and only if some identity signing in through it could be granted `devices:self-enroll` by `tenant.access`.

## TLS on Mattrax Cloud

Cloud Services already calls AWS through the Worker's federated credential binding (SES, KMS), so CloudFront joins those calls.

Infrastructure (once, documented in `apps/mattrax/cloud/README.md`, which replaces the never-run "Custom tenant hostnames" steps):

- A CloudFront SaaS Manager multi-tenant distribution on the same VPC origin, with `Host` in the cache key and forwarded to the origin, and a connection group whose routing endpoint `domains.manage.mattrax.app` CNAMEs to. `MATTRAX_DOMAIN_TARGET=domains.manage.mattrax.app`.
- The Worker's IAM role, in `apps/landing/infra/template.yaml`, gets `cloudfront:CreateDistributionTenant`, `UpdateDistributionTenant`, `GetDistributionTenant*` and `DeleteDistributionTenant` on that distribution only. Check whether the distribution and the KMS key live in the same AWS account.

Protocol (`crates/server/services-sdk/src/messages.rs`):

- `ServerRequest::Hosts { tenant_id, domains: [{ domain, hosts: [String] }] }` carries the tenant's full desired set: `enterpriseenrollment.<d>` for each domain, plus the primary and retired hosts under it. Cloud Services replies with each host's certificate state (`pending`, `issued`, `failed` with detail).
- The request is idempotent. Cloud Services makes the tenant's single distribution tenant (named deterministically from server key and tenant ID, and tagged with both, so AWS is the only record) match the set, then reports.
- Before adding any host, Cloud Services checks that `_mattrax.<domain>` names the tenant. A compromised or buggy server can't get certificates for domains its tenant hasn't proved.
- Only servers in `HOSTED_SERVER_KEYS` may send it. Self-hosted servers connected to Cloud Services never do.

When it's sent:

- **At approval, when the host set changes**, synchronously. If Cloud Services fails, approval fails with the usual "Mattrax Cloud Services is having an issue, try again", and nothing is activated. A deployment that doesn't change hosts never calls Cloud Services. This is an open issue; see [Approval when Cloud Services is down](#approval-when-cloud-services-is-down).
- **On `GET` domains for a hosted server**, to read certificate state. Because the request is idempotent, this also retries issuance once DNS is in place, with no queued retries.
- **On `Purged`**, which already exists: Cloud Services deletes the distribution tenant.

To verify before building: CloudFront's behaviour when a managed certificate is requested before the customer's CNAME resolves (does it stay pending and retry, or fail?), and the limit on domains per distribution tenant.

## TLS for self-hosters

- `MATTRAX_TLS_ASK`, `off` by default. When `on`, `/.well-known/mattrax-tls` answers on any host, but only to peers in `MATTRAX_TRUSTED_PROXIES`. Everyone else gets `404`, as if it didn't exist. It answers `200` for the public host, default tenant hosts of live tenants, declared hosts and `enterpriseenrollment.<d>` for verified domains of live tenants.
- `mttx domains` prints every hostname the tenant needs on a certificate. `docs/self-hosting.md` keeps the Caddy on-demand example (adding the setting and the loopback trusted proxy), and documents nginx and Traefik as "list these names".
- Mattrax still never terminates TLS or holds TLS keys.

## API, CLI and web UI

- `GET /api/v1/tenants/{tenant}/domains` returns every declared domain with its records and their DNS state, and every host with its role (primary or retired), device count, and certificate state (hosted servers only; otherwise `managed by your proxy`).
- `GET …/domains/{domain}/status` replaces `?management_host=` with `?host=` for checking records before you deploy.
- `mttx domains`, `mttx domains connect` and the web Domains card follow. `mttx init` suggests `manage.<domain>`.

## Testing

- `tear-pbt` properties beside the code: config validation (hosts under a domain, never the apex or `enterpriseenrollment.`), TXT format and parse round-trip, `allows_path` per host kind (no non-public host ever reaches `/api/` admin routes or the admin UI), `enrollment_providers`, and the deployment host plan (it never drops a host with devices).
- Simulator (`crates/testing/sim`) safety properties:
  - every enrolled device's host is served for its tenant
  - a domain or host belongs to at most one tenant
  - a host is served only if its domain was verified or trusted when activated
  - a device request on a host never reaches another tenant
- Depot conformance tests for the foreign keys on MySQL and SQLite.
- Integration tests in `crates/server/api-backend/tests/tenants/{domains,windows_discovery}.rs` updated. Android engine tests for TXT first, fallback second, and the error when both fail.

## Order of work

1. Config, depot, activation, device host recording and removal safety. This is the breaking change: `tenant.domain` and `tenant.management_host` go.
2. Strict host routing, `noindex`, and the opt-in `ask` endpoint.
3. Enroll page provider filtering.
4. Android TXT discovery, dropping `androidenrollment`, and the Domain Connect templates.
5. Cloud Services and CloudFront: protocol, Worker, IAM, cloud README.
6. API, `mttx`, web Domains card, and updates to existing docs (`docs/self-hosting.md`, `docs/guide.md`).
7. The enroll page on tenant hosts. Blocked on the sign-in open issue below. Until then, `/` on a tenant host redirects to `<public URL>/enroll/<tenant>`.

## Open issues

### Sign-in on customer hosts

Parked for the IdP planning work. Today, SSO callbacks go to `MATTRAX_PUBLIC_URL/auth/sso/callback` (`identity/sso.rs`, `sso_url`), and the session cookie is host-only on the public host. So the enroll page on `manage.acme.com` can't sign anyone in. Options to weigh:

- **Callback on the public URL, then a handoff back.** The IdP keeps one redirect URI, and Mattrax SSO works unchanged. After the callback, a one-time code stored in the depot is redeemed on the customer host. That sets a host-only cookie, which could be limited to `devices:self-enroll`. The user briefly passes through the Mattrax URL.
- **A callback on every host.** The browser never leaves the customer's domain, but customers register a redirect URI per host in their IdP, and Mattrax SSO needs a per-host redirect allow-list.

Whichever is chosen, a session made on a tenant host should be usable only for enrollment on that host. That keeps a customer host from becoming a way into the admin API.

### Approval when Cloud Services is down

Current plan: if a deployment changes hosts and the `Hosts` call to Cloud Services fails, approval fails and nothing is activated. Deployments that don't change hosts never call Cloud Services, so an outage never blocks them.

Why: `AGENTS.md` says Cloud Services calls are synchronous, failures go straight back to the user, and there are no queued retries. Retrying later on a stateless server would need a depot outbox, a worker under a depot lease, and a way to show a stuck sync. If approval went ahead anyway, the server and CloudFront would drift apart:

- **Added host:** the server routes it, but CloudFront has no certificate. Windows discovery and the enroll page fail with TLS errors after an approval that looked successful.
- **Removed host or domain:** the server stops serving it at once (`421`), so devices are safe. But CloudFront keeps the name on our distribution tenant and keeps renewing its certificate. CloudFront allows a domain on only one distribution across all AWS accounts, so the domain's next owner (Acme on their own CloudFront, or another vendor that uses CloudFront) can't add it until we detach it. We'd also hold a certificate for a domain the tenant no longer claims.

Alternative: the `Hosts` request is idempotent and carries the full desired set, so any later call repairs drift. Approval could try the sync, activate anyway on failure, and record a warning ("certificates not updated, retry from Domains"). The domains page and `mttx domains` would re-send it, and so would every later approval. That's still not a queued retry, because the user triggers it. The cost is that drift lasts until something re-sends, and for removals nothing prompts anyone to.

Recommendation: keep failing the approval. Host changes are rare and deliberate, so the admin is paying attention when one fails. Stale CloudFront entries hurt a third party, the domain's next owner, and nobody notices them. If never blocking deploys matters more, switch to the alternative, and re-send the full set on every approval and every domains read so drift clears at the next chance.
## Simplicity and security audit

Cut, to keep it small:

- No per-domain hosts or provider lists. One primary host per tenant, and providers come from `tenant.access`.
- No domain transfers between tenants.
- No background re-verification job. TXT is checked at approval, and Cloud Services checks it again before issuing certificates.
- No TLS in Mattrax, and no certificate storage.
- `androidenrollment` and a separate Android record are gone. The TXT record does both jobs.
- Discovery rows aren't stored. `enterpriseenrollment.<d>` is derived from `tenant_domains`.

Security properties this plan relies on:

- Ownership is proved by DNS before any host is served or any certificate is requested, and Cloud Services checks it independently.
- Hosts are an allow-list. Unknown hosts get `421`, and non-public hosts can't reach the admin UI or API.
- A host serves only its own tenant's devices.
- The database guarantees that no enrolled device loses its host.
- Cookies stay host-only (no `Domain=` attribute), so a session on the public host is never sent to a customer host.
- The `ask` endpoint is off by default, and when on it's visible only to trusted proxies.
- Customer hosts aren't indexed.

Known risk: changing `MATTRAX_MANAGEMENT_URL` still moves every device on a default host, which strands Apple devices. That's outside this plan's scope. The setting's docs already warn about it.

## Changes to AGENTS.md

Approved by Oscar on 2026-12-30, to take effect when this plan is approved. Make them in the same change as step 1 of the order of work.

- Concepts: replace the `tenant.domain` wording in **Enrollment** with **Domain** (a domain a tenant has proved it owns by DNS; gives Windows and Android discovery) and **Host** (a customer hostname under a domain that serves enrollment and device management; each device keeps the host it enrolled through).
- Architecture rules: "Cloud Services issues TLS certificates for hosted servers' tenant hosts."