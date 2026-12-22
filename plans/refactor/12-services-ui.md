# 12. Services UI (`apps/landing`)

Depends on: 07, steps 1–4 (Better Auth, organisations, billing). The link page also needs 07 step 6. Runs in parallel with every server part.

Today the services pages are separate cards with no navigation (`src/components/services.tsx`): `login`, `account` (a list of linked tenants), `account/tenants/:id`, `authorize/:id` and `vendor`. They become one signed-in app with an organisation switcher, plus the sign-in and approval pages.

## Shell

`ServicesShell` (`src/components/services.tsx:46-76`) becomes the app shell for every signed-in page. Its markup follows the Mattrax dashboard shell (part 09), so both apps look the same:

- **Left sidebar:**
  - the **organisation switcher** at the top;
  - the nav: **Servers**, **Members**, **Billing** and **Settings** for the active organisation;
  - **Account** at the bottom.
- **Header:** breadcrumb (`organisation / page`), plus a user menu (Account, Docs, Sign out).
- **Mobile:** the sidebar becomes a `Sheet`.
- **Components:** all from `@mattrax/ui` (DropdownMenu, Avatar, Sheet, Button, Badge, PageHeader, EmptyState, LoadingState).

**Organisation switcher.** A `DropdownMenu` of the user's organisations from `GET me/organizations` (part 07), showing name, role and initials.

- Choosing one calls `organization.setActive`, which stores it as the Better Auth session's `activeOrganizationId`, and navigates to `/services/o/:org`.
- It ends with **Create organisation** (`organization.create`, name only).
- Every user has a personal organisation (part 07), so there is always one to choose.

**Data.** Pages use Better Auth's framework-free client (`createAuthClient` from `better-auth/client`) with the `organization`, `passkey`, `emailOTP` and `stripe` client plugins. `better-auth/solid` only supports Solid 1, and the repo is on Solid 2 (`pnpm-workspace.yaml:34`). A small `src/services/auth.ts` wraps the session and calls in Solid 2 signals and async primitives, like `lib/api.ts` in part 09. Pages also use plus `servicesFetch` (`src/services/client.ts`) for the custom Services endpoints listed in part 07. Every route checks the session and sends signed-out visitors to `/services/login?next=`.

## Routes

| Route | Page |
|---|---|
| `/services/login` | Email, then the code (`emailOTP`), with passkey autofill. Kept from `login.tsx`, rewired to Better Auth. |
| `/services` | Redirects to the active organisation, otherwise the personal one. |
| `/services/o/:org` | **Servers:** the organisation's tenant links. Each row shows the tenant name, server origin (labelled "reported by the server" for self-hosted links), hosted or self-hosted, link status, last heartbeat, version, active devices, APNs expiry and warnings. |
| `/services/o/:org/servers/:link` | **Server settings** for one link: the details above, the link ID and approver, billing for this link (the $10 item for self-hosted, metered devices for hosted). **Open** goes to `{origin}/t/{tenant_id}`, built only from a validated origin. **Revoke** (owners and admins, self-hosted only) has a confirm dialog explaining that signing and billing stop and access granted through the organisation claim doesn't. Replaces `account/tenants/:id` (`tenant.tsx`). |
| `/services/o/:org/members` | Members with their roles. Owners and admins can invite by email, change roles, remove members and cancel pending invitations (`organization.inviteMember`, `updateMemberRole`, `removeMember`, `listInvitations`, `cancelInvitation`). Because the organisation claim carries roles, the page notes that role changes reach every linked server within 5 minutes. |
| `/services/o/:org/billing` | Subscription status, trial end, the self-hosted link count, and billable devices from `GET orgs/:org/links`. **Add billing** (Checkout on the `services` plan) when there's no subscription. **Manage billing** opens the plugin's billing portal. |
| `/services/o/:org/settings` | Name (`organization.update`). **Leave organisation**. **Delete organisation**, owners only, disabled with an explanation while it has active links or a live subscription (part 07). |
| `/services/account` | **Profile:** name and email. **Passkeys:** list, add and remove (`passkey.*`). **Sessions:** list with device and last seen, revoke one, or sign out everywhere (`listSessions`, `revokeSession`, `revokeOtherSessions`). **Theme**, using the same switcher as the dashboard. Account deletion isn't offered (part 07): to leave, transfer organisation ownership. |
| `/services/invitations/:id` | Accept or decline an invitation, after sign-in with the invited, verified email. |
| `/services/link` | The link approval (part 07): origin, tenant name and requester (labelled as claims made by the server), the organisation picker (limited to owner or admin from `GET me/organizations`, and checked again by `POST link-approvals`), the price line for self-hosted, then Checkout if needed. Replaces `authorize/:id` (`authorize.tsx`). |
| `/services/vendor` | Kept as it is. |

Mattrax SSO's consent page (part 07) uses the same `AuthShell` card as sign-in.

## Removed

- `routes/services/account.tsx`, `tenant.tsx` and `authorize.tsx`, with their typed-code, grants (APNs/email/billing) and billing-resubscribe UI;
- the `account/tenants/:id` and `authorize/:id` routes in `src/App.tsx:16-35`, and their entries in `services/paths.ts`;
- `CommandBlock`'s `mttx services link --code` empty state, replaced by "Link a tenant from your Mattrax server" with a docs link.

## Tests

- Playwright or component tests for the organisation switcher (switching changes `activeOrganizationId` and the Servers list), member invite and accept, revoke allowed only on self-hosted links, and delete organisation disabled while links exist.
- `openapi.test.ts` stays limited to the custom Services API.