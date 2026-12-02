# Apple School Manager (ASM)

Apple School Manager is the school counterpart of Apple Business Manager. Mattrax connects
two independent Apple grants for a school tenant:

1. an **ASM API account** for devices, MDM server assignment and Automated Device
   Enrollment (ADE); and
2. a **Roster API OAuth grant** for users, classes and rosters.

They are separate because Apple separates them. An ASM API account cannot list people or
classes, and the Roster API cannot assign devices. The dashboard shows each half's status
independently instead of pretending one credential covers both.

## What Apple exposes

| Capability | Apple interface | Mattrax support |
| --- | --- | --- |
| Devices and MDM assignment | School API (`school.api` scope) | Yes, same path as ABM |
| ADE profile and assignment | School API + ADE endpoint | Yes, shared with ABM |
| Users and classes | Roster API (`rosterapi/v1`) | Yes, imported into the directory |
| Rosters / class membership | Roster API class student/instructor ids | Yes, as directory groups |
| Create or edit Managed Apple Accounts | None | No — Apple has no API for this |
| Grades, SIS records | None | No |
| Apple Classroom live lessons | Classroom app / teacher device | No |

The Roster API is a full listing, not a delta. Apple syncs ASM from the school's SIS about
once a day, so Mattrax treats every run as authoritative for ASM-owned state: people Apple
no longer returns are disabled when nothing else owns them, and a class Apple no longer
returns loses only its ASM-owned memberships. Class group rows, non-ASM members, device
links and audit history are retained.

## Connect the ASM API account

1. In Apple School Manager, open **Settings → API keys** and create a key with device and
   MDM server access.
2. Download the private key once (unencrypted PKCS#8 EC P-256).
3. Record the **Client ID**, **Key ID** and **Team ID**.
4. In Mattrax, open **Settings → Management → Apple School Manager** and save the key with
   its ids, or call:

```bash
curl -X PUT "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/asm/api-credential" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "clientId": "SCHOOLAPI....",
    "keyId": "....",
    "teamId": "....",
    "privateKey": "-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----"
  }'
```

Mattrax always records the `school.api` scope, exchanges an ES256 client assertion for a
bearer token immediately and stores the credential sealed with `AUTH_SECRET`. A rejected
key is reported as `status: error`; it is never silently retried.

## Sync devices and assign them

`POST /api/v1/tenants/:tenantId/asm/sync-devices` pages `orgDevices`, upserts by
`(organization, serial)`, links an already-enrolled Mattrax device by serial and marks
devices missing from Apple as `REMOVED`. ASM inventory is stored separately from ABM, so
connecting both Apple organizations never makes one sync remove the other's rows.

`POST /api/v1/tenants/:tenantId/asm/devices/:serial/assign` reuses the ABM assignment
routine: ensure an MDM server (reusing one with the same name, otherwise creating one with
the tenant APNs certificate), then call `orgDeviceActivities` with `ASSIGN_DEVICES`.

ASM devices enroll through the same ADE endpoint as ABM, so the same ADE profile URL,
Setup Assistant flow, supervised enrollment and Activation Lock bypass commands apply:

```
POST https://<your-mattrax-origin>/api/v1/abm/ade/enroll
```

The endpoint checks the ABM inventory first and the ASM inventory second by serial, then
serves the tenant's signed enrollment profile.

:::note 5,000 device cap
Like ABM, a single ASM sync fails if Apple returns more than 5,000 devices. Split the ASM
organization or narrow the sync before retrying.
:::

## Connect the Roster API

Roster access is authorized per app by an ASM administrator or site manager. In the Apple
Developer portal, configure the app for **Account & Organizational Data Sharing**, select
the Roster API user and class scopes, and register the Mattrax return URL. Complete the
OAuth consent flow and upload the resulting bundle:

```json
{
  "clientId": "com.example.mattrax",
  "clientSecret": "...",
  "refreshToken": "...",
  "orgId": "8e257987-f221-4171-887d-efead972993b",
  "orgName": "Acme School"
}
```

```bash
curl -X PUT "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/asm/roster-credential" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"content": "<the JSON bundle above>"}'
```

The refresh token and client secret are sealed; only the organization name and sync counts
are stored in the clear. Mattrax mints a fresh one-hour access token for each run rather
than persisting one.

## What roster sync does

`POST /api/v1/tenants/$TENANT_ID/asm/sync-roster` reads `/rosterapi/v1/organization`,
`/users` and `/classes` (paging with `pageToken`, bounded to 500 pages / 50,000 items):

- Each ASM user becomes a directory person with `source = 'asm'`, Apple's user id as
  `external_id`, the user's name and address. Grade and role metadata are parsed for the
  mapping but are not persisted on the directory person.
- Each class becomes a directory group with `source = 'asm'`; instructors and students
  become group members.
- Precedence is `Entra > SCIM > Google > manual > ASM`. When two sources describe the same
  address, the higher source owns the row: its name, address and provider id win. ASM never
  takes over an Entra, SCIM, Google or manual person; it only adds class membership to that
  person (matched by address). Running the roster before or after Entra therefore converges
  on the same row. Two ASM ids with the same address keep the first and report the
  duplicate.
- Classes sync membership additively. A class group keeps its row and every member owned by
  another provider. ASM adds the members a class lists and removes only ASM-owned
  memberships: when a student leaves a class that still exists, or when Apple stops listing
  the class, that ASM membership goes without deleting the group or its non-ASM members.
- An ASM person that disappears from the roster is disabled only when ASM still owns the row
  and nothing else depends on them. A device link, BYOD link, direct policy assignment or
  VPP assignment keeps the person enabled so existing targeting is not silently lost.
- After applying the roster, Shared iPad user channels whose Managed Apple Account matches
  an ASM user are linked for display and audit. This binding is **unverified** on purpose:
  a device-signed Shared iPad login proves the device, not the person, so user-scoped policy
  still requires a certificate or an operator-verified binding. Promote it manually in the
  device's user list once the person is confirmed.

Disconnecting the Roster credential retires ASM-owned state through the same rules: ASM
people without another owner or device/policy link are disabled, ASM class memberships are
removed, and class group rows plus non-ASM members remain. Device links and audit history
are never touched. Removing the last ASM credential keeps the tenant row with education
disabled, so the next check-in removes the guest restriction instead of stranding it.

## Education settings

`PATCH /api/v1/tenants/:tenantId/asm/education` stores the per-tenant education flag and
Shared iPad values:

- maximum resident users;
- temporary sessions only;
- temporary session timeout (30 seconds to 36 hours);
- guest sessions.

The values are validated before storage and delivered on the device's next MDM check-in:
temporary sessions only rejects `guestSessionAllowed: false`. Resident-user capacity is
stored but omitted from the Settings command while temporary-only is active, so turning
the mode off restores the tenant's value. The older `allowIcloud` field is retained for API
compatibility but is deprecated and not delivered: Apple has no honest Shared iPad iCloud
switch.

- `maximumUsers` → Apple's `SharedDeviceConfiguration` `ResidentUsers`;
- `temporarySessionOnly` → `TemporarySessionOnly`;
- `temporarySessionTimeoutSeconds` → `TemporarySessionTimeout`.

Apple does not expose these as a configuration-profile payload. The supported interface is
the MDM `Settings` command with `Item = SharedDeviceConfiguration` (Apple's
`mdm/commands/settings.yaml`). A cleared `TemporarySessionTimeout` is sent as Apple's
documented `0` reset value. `ResidentUsers` has no documented reset, so clearing
`maximumUsers` omits the key: the iPad keeps its previous value until a real integer is
saved. `ResidentUsers` is also omitted while temporary-only is active. Null is never sent;
the plist value model has no null and would drop the entire Settings array.

Turning guest sessions off adds Apple's `allowSharedDeviceTemporarySession` restriction
(Apple marks it `sharedipad: required`) as a per-device
`com.apple.applicationaccess` profile through the normal `InstallProfile` pipeline. It
is not installed when guest sessions are allowed. The profile applies to every iPad in a
device (ADE) enrollment for the tenant — not only devices currently in Shared iPad mode,
which Apple does not report. A User Enrollment is BYOD and never supervised, so it receives
nothing.

Changes are diffed against the device's command history; object key order is canonicalised,
so a MySQL JSON round-trip does not re-queue work. An unchanged setting sends nothing, a
changed value is queued once, and a new enrollment receives the current values on its first
check-in. A failed, expired, cancelled or superseded Settings command is retried only after
the retry window; a succeeded command is not repeated. Disabling education queues removal
of the guest restriction and sends no new values, but it does **not** revert
`TemporarySessionOnly` or `ResidentUsers` already applied to an iPad. There is no live-ASM
validation of this path: see the verification note below.

## API summary

| Method | Path | Permission |
| --- | --- | --- |
| GET | `/v1/tenants/:tenantId/asm` | `management.read` |
| PUT/DELETE | `/v1/tenants/:tenantId/asm/api-credential` | `management.write` |
| PUT/DELETE | `/v1/tenants/:tenantId/asm/roster-credential` | `management.write` |
| POST | `/v1/tenants/:tenantId/asm/sync-devices` | `management.write` |
| POST | `/v1/tenants/:tenantId/asm/sync-roster` | `identity.write` |
| GET | `/v1/tenants/:tenantId/asm/devices` | `management.read` |
| GET | `/v1/tenants/:tenantId/asm/devices/:serial` | `management.read` |
| POST | `/v1/tenants/:tenantId/asm/devices/:serial/assign` | `management.write` |
| GET | `/v1/tenants/:tenantId/asm/devices/:serial/profile-url` | `management.read` |
| PATCH | `/v1/tenants/:tenantId/asm/education` | `management.write` |

Every credential change, device sync/assignment/profile link, roster sync and education
change writes a tenant audit entry (`asm.*`). Secrets never appear in audit metadata.

## Verification status

The credential, device and roster paths are implemented behind the existing injectable
Apple client and covered by hermetic tests (pagination, duplicate identifiers, removal,
credential expiry, permissions, audit and failure handling). They have **not** been run
against a live ASM tenant. The Roster API's real consent flow and Apple's grade/role fields
should be validated in a school sandbox before relying on the importer. Roster and Shared
Device response shapes are fixture-tested, not validated against a live ASM tenant.

Shared iPad delivery is fixture-tested for the settings command keys, iPad/supervision
scope, re-delivery and removal. Apple Classroom live lessons, Managed Apple Account creation
and SIS/gradebook data remain out of scope.
