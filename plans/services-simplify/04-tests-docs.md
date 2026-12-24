# 04. Tests, docs and AGENTS.md

Depends on: 01, 02, 03.

## Properties

**Simulator (`crates/sim`)**

- **Delete** `properties/links.rs`, and the organisation, link, Checkout and attestation actions in `services.rs` and `actions.rs`.
- **Add actions:** sync, handoff create/approve/complete/expire, member removal, tenant delete and restore, subscription start and lapse, and enrollment.
- **Safety properties:**
  - Only the server key that created a handoff can complete it.
  - Every APNs signing has exactly one approving, verified account and an audit row.
  - A tenant's member set grows only through an approved handoff for that `(server, tenant)`.
  - The server never changes `tenant.access` or grants because of anything Cloud Services says.
  - Enrollment is refused exactly when an unpaid hosted tenant is at or above its limit.
  - A self-hosted server never sees a billing state or limit.
- **Liveness properties:**
  - After `sync`, Cloud Services' tenants for that server equal the server's non-purged tenants.
  - An approved handoff whose callback runs reaches `completed`, and the APNs request reaches `signed`.

Regression traces under `crates/sim/regressions/` that exercise links are deleted with the actions they replay.

**Cloud Services**

- **Delete** `links.test.ts`, `links.model.test.ts`, the organisation and link parts of `services.model.test.ts` and `services.properties.test.ts`, `attestation.test.ts` and the self-hosted cases in `billing.test.ts`.
- **Add a handoff model test** that checks the D1 implementation against the same `transitions!` table as the server.
- **Add a sync property:** applying any sequence of snapshots leaves exactly the last snapshot's tenants without `deleted_at`.

**Depot conformance** covers the new and changed methods on SQLite and MySQL.

## Docs (existing pages updated; no new pages)

- **`docs/self-hosting.md`:**
  - Cloud Services is free.
  - Linking is gone. APNs setup asks you to approve on mattrax.app.
  - Document `MATTRAX_LOGIN_CLAIM=*` and `MATTRAX_ANALYTICS`.
  - Remove `MATTRAX_CLOUD_PLATFORM_KEY`.
- **`docs/pricing.md`:**
  - Remove the "$10 per self-hosted tenant link" plan. Cloud Services for self-hosted servers is free.
  - Cloud pricing is unchanged, but billed per tenant rather than per organisation.
- **`docs/guide.md` and `docs/management/apple.md`:** the APNs flow with a handoff, and access by email domain instead of the organisation claim.
- **`apps/mattrax/cloud/README.md`:** replace the platform key with `MATTRAX_LOGIN_CLAIM=*` and `MATTRAX_ANALYTICS=on`. The Cloud server's key ID goes in Cloud Services' `HOSTED_SERVER_KEYS`.
- **`apps/landing/README.md`:** document `HOSTED_SERVER_KEYS` and drop `PLATFORM_KEYS`.

## AGENTS.md (needs approval; see README)

- Concepts: remove Organisation and Tenant link; add Server identity and Handoff.
- Parts: update the Mattrax Cloud Services bullets.
- Architecture rules: replace the platform key rule.