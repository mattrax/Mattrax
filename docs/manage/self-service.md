# Self Service

Self Service is an optional, tenant-scoped page where a signed-in member can
install software their administrator has approved and run the repair actions
published for their own device. It does not replace assignments: it is a second,
user-driven way to deliver a bounded subset of the catalogue.

## Enable it

1. Open **Settings → Self Service**.
2. Turn on **Enable Self Service** and save.
3. Publish an application or script from the same page.

Publishing needs an existing assignment. An item assigned to nobody is shown as
ineligible because no member's device could ever receive it. Publishing never
widens the assignment; it only reveals an already-assigned item to the member
who owns a device in scope.

## What a member sees

The portal lives at **Self Service** in the tenant dashboard (the same
`/t/<tenant>/self-service` route). A member sees:

- only devices linked to their directory identity (by the account's email);
- only published applications and scripts assigned to one of those devices;
- install state, per-item availability and the last script outcome;
- the introduction, support link and bookmarks configured for the tenant.

Members do not see installers, script bodies, other people's devices or any
unpublished catalogue row. Signed-out visitors cannot read the portal at all.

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

The acting account is the signed-in member, so the device timeline and tenant
audit log both show who requested the work.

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
- The portal uses the dashboard session. Tenant SSO and device-bound enrollment
  tokens are not additional sign-in paths yet.
