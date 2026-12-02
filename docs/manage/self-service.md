# Self Service

Self Service is an optional, tenant-scoped page where a signed-in person can
install software their administrator has approved and run the repair actions
published for their own device. It does not replace assignments: it is a second,
user-driven way to deliver a bounded subset of the catalogue.

The end-user portal is its own route, `/self-service/<tenant-slug>`. It is
authenticated by the ordinary account session (a passkey or the tenant's Entra
single sign-on) but does **not** require tenant membership: a directory person
who has never been invited to the dashboard can still use it. The dashboard's
`/t/<tenant>/self-service` page remains the member preview, and the settings
page remains the administrator configuration surface; both stay behind tenant
membership and their permissions.

## Enable it

1. Open **Settings → Self Service**.
2. Turn on **Enable Self Service** and save.
3. Publish an application or script from the same page.

Publishing needs an existing assignment. An item assigned to nobody is shown as
ineligible because no member's device could ever receive it. Publishing never
widens the assignment; it only reveals an already-assigned item to the member
who owns a device in scope.

## How a person is identified

Mattrax links devices to directory people, not accounts. The end-user portal
resolves the signed-in account to exactly one directory person in the tenant:

1. **Entra SSO first.** When the account signed in through the tenant's Entra
   identity provider, the stored `sso_identity` object id is matched against
   the directory person's external id. This is deterministic and takes
   precedence over any email match.
2. **Mattrax-verified email second.** With no SSO link, the account is matched
   by email only when `account.email_verified_by = 'mattrax'`. That stamp is
   written by passkey registration when the registration grant proves the
   address, and by Mattrax's own verify-email / email-change flows. SSO
   auto-provisioning writes `idp` instead, and invitation or legacy rows stay
   null. An IdP-asserted address is never proof of ownership, and accounts
   without the `mattrax` stamp remain fail-closed until they reverify.
3. **Source precedence.** If several directory rows match, Entra wins over
   SCIM, then Google, then a manually created row.
4. **Fail closed.** If the strongest match identifies two different people, or
   the person is disabled or removed, the portal shows the "ask your
   administrator" state and no devices. Mattrax never guesses and never returns
   another person's devices.

Every query and action is scoped to the tenant resolved from the URL slug. An
account that is not a directory person in that tenant sees the same tidy
"not available to you" state as a disabled person, so the page cannot be used
to probe a directory.

## What a person sees

At `/self-service/<tenant-slug>` a directory person sees:

- only devices linked to their directory identity;
- only published applications and scripts assigned to one of those devices;
- install state, per-item availability and the last script outcome;
- the introduction, support link and bookmarks configured for the tenant.

They do not see installers, script bodies, other people's devices or any
unpublished catalogue row. Signed-out visitors are asked to sign in and
returned to the same portal. When the tenant switch is off, everyone sees the
"not enabled" state instead of an error.

## Actions and permissions

| Permission           | What it allows                                                                                                     |
| -------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `self_service.read`  | Open the portal and see published items for the caller's devices. Included in the built-in member role.            |
| `self_service.use`   | Install an approved app or run an approved script on a linked device. Included in member, administrator and owner. |
| `self_service.write` | Enable the portal and publish items. Administrators and owners only.                                               |

The member role remains read-only for tenant administration; self-service
actions are the single deliberate exception, and they are limited to an item
that is already published and assigned to the caller's own device.

## Audit and delivery

Self-service installs reuse the ordinary catalogue install queue, and
self-service scripts reuse the ordinary script queue. The usual deadlines,
de-duplication, reconciliation and device-timeline entries still apply. In
addition, every action writes an audit entry:

- `self_service.application_installed`
- `self_service.script_run`
- `self_service.application_published` / `self_service.script_published`
- `self_service.settings_updated`

The acting account is the signed-in person and the audit metadata also carries
the resolved directory person and source, so the device timeline and tenant
audit log both show who requested the work. Script runs write the standard
`script.run_requested` event, so existing tenant filters see them.

## Approvals, step-up and access changes

Self-service script runs use the same `script.run` approval policy as the
Scripts page: when the tenant requires approval, the portal creates a normal
pending request instead of running the script. The portal shows the request id,
polls its status (only the requester can read it), and retries the action once
an administrator approves it. After a page reload the retry closure is gone, so
run the action again: the approved request is reused. The member portal is
deliberately **approval-gated but not step-up-gated** because directory people
usually have no step-up factor; administrators publishing a script or enabling
the portal take the usual `script-change` / `self-service-change` step-ups.

The entry route does not require the `self_service.use` permission: the
directory person is the authorisation, and the item's publication, assignment
and their own device bound the action. Removing an SSO link does **not** revoke
portal access while the directory person still exists and the account can be
matched by a Mattrax-verified email; remove or disable the directory person to
revoke access.

## End-user descriptions

The application editor has a **Self Service description** field, separate from
the administrator **Notes**. Only the description is shown in the portal;
notes, installers, script bodies and raw storefront failure text never cross
that boundary. An unavailable app shows a safe "ask your administrator"
message rather than the vendor's internal reason.

## Platform support

- **Apple** — approved apps and scripts work on supervised Macs, iPhones and
  iPads. Apple User Enrollment (BYOD) cannot install managed apps.
- **Windows** — apps need an MSI package delivered over OMA-DM; Store-only
  entries are unavailable. Scripts run through the Windows agent.
- **Android** — apps install through the managed Google Play policy. Android has
  no arbitrary-script command, so script actions are not offered.

The portal states the limitation on the item instead of offering an action that
cannot run.

## Current limits

- Applications are installed to one linked device at a time; there is no
  request-and-approval queue for an unassigned app.
- Bookmarks are links; they are not mobile configuration profiles.
- The portal uses the ordinary account session. Device-bound enrollment tokens
  are not an additional sign-in path: the person signs in first, then follows
  their tenant's Self Service URL.
- The dashboard preview still requires tenant membership; linking an account to
  a directory person is driven by Entra SSO or a verified email, not by an
  administrator UI.
