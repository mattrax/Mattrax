# 09. Web UI (`apps/mattrax/web`)

Depends on: 02 (sign-in and session routes) and 04 (tenant routes). The enrollment and link pages also need 05 and 06.

Today the SPA has only sign-in screens (`app.tsx:20-30`): `/`, `/login`, `/login/code`, `/passkey`, `/consent`, `/device`, `/enroll/:session` and `/error`. After this refactor it is a small dashboard: sign-in, tenant creation, tenant switching, account settings, and one overview page per tenant. Nothing else is added inside a tenant yet. Devices, deployments and the rest come later, once the design settles.

## The dashboard shell, copied from the old `apps/web`

The dashboard deleted in 5c5a40ba (read it at `5c5a40ba^:apps/web`) had the shell we want. Every `@mattrax/ui` component it used still exists (`packages/ui/src/index.ts`). Only its data layer is gone.

**Copied nearly as is:**

- the layout of `components/app-shell.tsx`:
  - the collapsible left `<aside>` (`SidebarPanel`, `:970`), which becomes a `Sheet` on mobile;
  - the `h-12` header (`:1812-1878`) with the menu button, sidebar toggle, `ShellBreadcrumb` (`:1143-1175`) and `IndeterminateBar`;
  - `TenantSwitcher` (`:180-333`);
  - `UserMenu` (`:426-530`);
- `components/theme-switcher.tsx` and `lib/theme.ts`;
- `components/ui/{breadcrumb,confirm-dialog,copy-value}.tsx`;
- the layout primitives from `components/mdm/common.tsx`: `Page`, `Panel`, `Field`, `ErrorText` and `EmptyState`;
- the form markup of `routes/(dashboard)/tenants/new.tsx`.

**Dropped from the copy:**

- nav pinning and drag-reordering;
- every nav item except **Overview**;
- search, the command palette and `@kobalte/core`;
- skew protection, realtime, `StepUpDialog`;
- tenant slugs (`lib/tenant-slug.ts`): routes use the tenant ID;
- `@yielded/auth`, `@mattrax/enterprise-domain`, `effect` and TanStack Query. Data comes from a small `lib/api.ts` over `fetch` and Solid's async primitives. `cn` comes from `@mattrax/ui`.

**Shell behaviour:**

- **Tenant switcher:** lists the tenants from `GET /tenants` where the caller has a permission other than `devices:self-enroll` (the ones `TenantAdmin` lets them open), with their name and the caller's permissions. Self-enroll-only tenants aren't dashboard tenants. Choosing one remembers it (localStorage `mattrax:last-tenant`, as before) and navigates to `/t/:tenant`. It ends with **Create tenant** when `can_create_tenants`.
- **User menu:** the identity from `GET /auth/session` (name or email, provider name), then **Account**, **Docs** and **Sign out**.
- **Breadcrumb:** `tenant / page`.
- **Mattrax Cloud Services** sits in the user menu: a link to `https://mattrax.app/services` when Cloud Services is on.

## Routes

| Route | Page |
|---|---|
| `/` | Signed in: goes to the last tenant, else the first switcher tenant (self-enroll-only ones excluded), else `/new` when `can_create_tenants`, else an empty state ("You don't have access to any tenants yet"). Signed out: `/login`. |
| `/login` | Server sign-in: one button for the server provider. If the login claim refuses someone, it explains that they should use their organisation's start URL. |
| `/login/:tenant` | Tenant start URL: the tenant's sign-in options (`GET /auth/providers?tenant=`). |
| `/new` | Create a tenant: a name. The page generates the `tenant_id` (a ULID) when the form opens, so a resubmit is idempotent, and handles `Created`, `AwaitingApproval` and `409 tenant-id-taken` (part 04). When Cloud Services is on, creating goes through the link approval on mattrax.app and comes back to `/new?tenant=<id>`. It then shows the genesis `mattrax.yaml` to copy or download, and the `mttx` next steps. |
| `/t/:tenant` | **Overview**, the only tenant page. It shows the name and ID, your identity and permissions, link status and billing (with `billing_url`), and warnings. With `tenants:write`, a **Link to Cloud Services** button when there's no active link (never on Cloud). With `devices:manage`, the enrollment URL and a rotate button. Without access: `403 no-access` renders "You don't have access to this tenant". |
| `/account` | **Account settings.** Your identity: provider name, email, subject, and when the session last checked its claims. The tenants you can access and your permissions in each. Theme. Default tenant. **Sign out**. When `server_provider` is `mattrax-sso` and `via_server`, a link to manage the Mattrax account on mattrax.app. There are no passkeys, API tokens or session lists, because the server stores no credentials (part 02). |
| `/approvals/:id` | Shows what is being approved: "This signs a terminal in to `<server>` as you", or "Enroll a device (<model>, <os>)". Then sign in. Then type the code the terminal or device shows, and **Approve** (`POST`). On Android, people with `devices:manage` choose "My device" or "Shared device" and confirm shared explicitly. |
| `/enroll/:token` | Enrollment, through `GET /auth/enrollments/:token`. The platform choice comes first, with no sign-in. For Apple, sign in, choose "My device" or "Shared device" (with `devices:manage`), then download the profile. For Android, a QR code and an app link; sign-in happens in the Android approval. |
| `/error` | Kept. |

Sign-in, approval, enrollment and error pages keep the centred card (`components/app-shell.tsx` today, renamed `auth-card.tsx`). Every other page uses the dashboard shell.

## Behaviour

- **Session cookie.** One `__Host-mattrax_session` per server. API calls send it automatically. Mutating requests are same-origin, which satisfies the `Origin` check. The `csrf_token` and `x-csrf-token` header in `lib/auth.ts:61-104` go.
- **Expired session.** On `401 session-expired`, the app submits a form `POST /auth/sso/start {provider, tenant, return_to: <current path>}`. While the IdP session is alive this is silent, so SAML expiry goes unnoticed.
- **Signing in through another identity** replaces the cookie. The tenant list then reflects the new identity.
- **Signing out** calls `DELETE /auth/session`.

## Removed

- **Routes:**
  - `routes/login-code.tsx`, `routes/passkey.tsx`, `routes/consent.tsx` and `routes/device.tsx`;
  - `routes/enroll.tsx`, which becomes `/approvals/:id`.
- **Components and libraries:** `components/consent-card.tsx`, `components/email-code-field.tsx` and `lib/webauthn.ts`.
- **Rewritten:**
  - `routes/login.tsx`, which drops email-first discovery, the passkey import and `/auth/email/start`;
  - `lib/auth.ts`, which drops `Account = {email}` and the CSRF token.
- **Analytics redaction** (`lib/analytics.ts:114`): redact `/enroll/:token` and `/approvals/:id` instead of `/enroll/:session`.

## Tests

Component or Playwright tests against the testkit server in listening mode (part 01):

- `/` routing with zero, one and several tenants;
- the switcher remembering the last tenant;
- creating a tenant with Cloud Services off;
- `/account` showing the identity and per-tenant permissions;
- the overview hiding the link and enrollment controls without the permissions.