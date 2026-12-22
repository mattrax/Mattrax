# Tenant Onboarding and Linking Flows

Status: for review
Date: 2026-12-22
Related: `OIDC_PLAN.md`, `SERVICES_BETTER_AUTH_PLAN.md`

This document is one view of how people create tenants, connect them to Mattrax Cloud Services, give their team access and pay, on self-hosted servers and on Mattrax Cloud. Both use the same flow. They differ only where Mattrax Cloud's trusted connection to Cloud Services lets a step be skipped.

## Principles

- **One flow, shown in a UI.** Any choice a person makes about Cloud Services (signing in, picking an organisation, approving, paying) happens on mattrax.app. The server's web UI and `mttx` start the flow and send the browser there. Nobody types codes.
- **Cloud Services is optional for self-hosted servers.** A server can turn it off. The same commands then take a path that never touches mattrax.app.
- **Linking isn't a separate step at creation.** If Cloud Services is on, a new tenant is created already linked to an organisation.
- **The server stays generic.** It knows OIDC, SAML, claim rules and signed calls to Cloud Services. It never knows what an organisation is.
- **Configuration is code.** The genesis configuration is the first active deployment, identical to the `mattrax.yaml` that `mttx init` writes.

## Server modes

`GET /api/system` reports the server's Cloud Services mode, so the web UI and `mttx` can choose the right path:

| Mode | Set by | Meaning |
|---|---|---|
| `off` | `MATTRAX_CLOUD_SERVICES=off` | No calls to mattrax.app. Tenants use their own IdP. There is no APNs vendor signing. |
| `self-hosted` | default (unset) | Tenants can be created linked to an organisation. A link needs the organisation's subscription. |
| `cloud` | `MATTRAX_CLOUD_PLATFORM_KEY` set (Mattrax Cloud only) | The same as `self-hosted`, plus the trusted platform key. Anyone signed in with a Mattrax account may create tenants, links are `hosted` (metered with a free tier), and no extra approval is needed. |

## The flow: connect to Cloud Services

There is one flow for creating a linked tenant and for linking an existing tenant:

```mermaid
sequenceDiagram
    actor A as Person
    participant C as mttx or server web UI
    participant S as Mattrax server
    participant M as mattrax.app (Cloud Services UI)
    A->>C: create tenant / connect
    C->>S: start (setup key on self-hosted, nothing extra on Cloud)
    S->>S: generate ML-DSA link key
    S->>M: POST /tenant-links (signed with link key, plus platform key on Cloud)
    M-->>S: link_id, approve_url
    S-->>C: approve_url
    C->>A: open approve_url in the browser
    A->>M: sign in (passkey or email code)
    A->>M: pick organisation (owner or admin), see tenant name and server origin
    opt self-hosted, organisation has no subscription
        A->>M: Stripe Checkout (30-day trial, once per organisation)
    end
    M-->>A: redirect to {server_origin}/services/link/callback?code=…
    A->>S: callback with approval code
    S->>M: POST /tenant-links/{id}/complete (signed, with code)
    M-->>S: active, organisation ID, approver
    S->>S: create tenant with genesis (Mattrax SSO + organisation rule), if creating
    S-->>A: continue to tenant sign-in through Mattrax SSO (consent once)
    C->>S: poll until done, then sign in normally
```

**Why it's secure:** completing needs *both* a signature from the pending link's key *and* the approval code, and mattrax.app only sends the code to the origin that the link request claims.

- **A fake link request can't be completed.** An attacker who creates a request claiming `mdm.acme.com` never receives the code, because it goes to the real server. The real server can't complete the attacker's request either, because it doesn't hold the attacker's key.
- **Internal servers work.** The administrator's browser carries the code, so the server doesn't need to be on the public internet. Today's typed user code is removed.

**What differs on Mattrax Cloud:**

- The link request is also signed with the platform key, so mattrax.app treats the Cloud server as trusted.
- The approval page only asks which organisation, with no Checkout. That is the "automatic" link: there is nothing extra to approve.
- Anyone with a Mattrax account can start creating a tenant. No setup key is needed, and per-account and per-organisation limits are enforced by Cloud Services.

## Journeys

### J1. Create a tenant on a self-hosted server

`mttx init --setup-key …` (or the server's `/setup` page, which asks for the setup key) checks the server's mode:

- **`off`:** it asks for the IdP (OIDC or SAML) and an access entry granting `administrator` (by group claim, email or everyone), then creates the tenant. mattrax.app is never involved.
- **`self-hosted`:** it asks whether to use Mattrax Cloud Services for this tenant. Cloud Services is paid, with a 30-day trial per organisation, and gives APNs vendor signing, Mattrax SSO with organisation-based access, and the dashboard.
  - **No:** the `off` path for this tenant.
  - **Yes:** it runs the flow above. The person ends up signed in to a tenant that is linked to their organisation, with genesis = Mattrax SSO plus an `administrator` access entry for the organisation. `mttx` writes the same configuration to `mattrax.yaml`.

### J2. Create a tenant on Mattrax Cloud

The Cloud server's `/setup` page, or `mttx init --server https://cloud.mattrax.app` (or whatever the Cloud origin is), runs the same flow in `cloud` mode. There's no setup key and no Checkout. The person signs in, picks an organisation and lands in their new tenant.

### J3. Connect an existing tenant

An administrator clicks **Connect to Mattrax Cloud Services** in the web UI, or runs `mttx services link`. This runs the same flow without creating a tenant. Afterwards the web UI shows the access entry snippet, or `mttx` writes it to `mattrax.yaml`. The tenant deploys it if it wants organisation-based roles. This applies to tenants created while the server was `off`, or that were unlinked.

### J4. Team access

1. An owner or admin invites someone by email on mattrax.app.
2. They accept, which needs a verified email matching the invitation.
3. They sign in to the tenant with Mattrax SSO. The organisation claim in their token matches the tenant's access entry, which grants their role (for example `administrator` or `helpdesk`).
4. Removing them on mattrax.app revokes their server session within 5 minutes, because the server rechecks claims with the IdP.

Tenants using their own IdP use group claims in the same way.

### J5. Billing

- One subscription per organisation.
- Self-hosted links are a quantity on one item. Cloud devices are a metered item with a free tier.
- One 30-day trial per organisation.
- **A link requires the subscription.** Every active self-hosted link counts toward the quantity. If billing lapses, the link's signed calls (APNs signing, heartbeat) are refused with the `Mattrax-Billing-Status` header, as today.
- Mattrax SSO itself stays free and doesn't need a link. An unlinked tenant can list it with `email` administrator rules. The organisation claim only appears for linked servers.

### J6. Server status in the dashboard

- Every linked server sends a signed heartbeat to Cloud Services on a schedule (hourly). It carries the server version, tenant warnings and the APNs certificate expiry date.
- The organisation's dashboard on mattrax.app shows each linked tenant and server: last active time, version, warnings and APNs expiry.
- Cloud Services emails the organisation's owners and admins 30 and 7 days before the APNs certificate expires.
- The same warnings appear in the server's web UI and in `mttx`.
- The heartbeat also carries the active device count. Cloud Services bills it for hosted (Cloud) links and ignores it for self-hosted ones. That replaces Cloud's separate usage reporting, so there's no Cloud-only code path.
- Cloud Services sends the Cloud device-limit email, based on heartbeat device counts.
- The heartbeat runs once across all server instances, through a depot lease.

### J7. Lifecycle

- **Unlink:** from the server (`mttx services unlink`) or from the organisation dashboard. The subscription quantity goes down by one.
- **Move to another organisation:** unlink, then connect again (J3).
- **Move to a new server (re-key):** the existing re-key flow, issued by an organisation owner or admin.
- **Deleting an organisation** is blocked while it has active links or a live subscription.

## Effects on the other plans

- `OIDC_PLAN.md` section 3: replace `MATTRAX_REGISTRATION_ISSUER` open registration with the `cloud` mode above. A Cloud tenant is created after an approval comes back from Cloud Services, which the platform key makes trusted.
- Cloud Services adds:
  - `POST /tenant-links/{id}/complete`, the approval redirect and the organisation picker;
  - organisation and per-account creation limits for Cloud;
  - the heartbeat endpoint, server status on the dashboard and APNs expiry emails.

  It removes the user-code approval.
- `cloud.rs` provisioning (`provision_tenant`, `cloud-pending:` rows, backoff), the usage reporter and the per-process `Runtime` state are removed. Cloud keeps only signing with the platform key.
- The server adds the `/services/link/callback` route, the `/setup` page, the `MATTRAX_CLOUD_SERVICES` mode, the mode in `GET /api/system` and the heartbeat job.
- `mttx init` checks the mode and opens the browser. `mttx services link` opens the browser. `--code` and `--no-open` are removed.