# Entra ID

Entra ID appears in three places in Mattrax:

1. **Dashboard SSO** — sign in to Mattrax with an Entra account.
2. **Windows federated enrollment** — Windows can use Entra instead of on-premises WSTEP
   authentication.
3. **Autopilot and directory sync** — Graph provides Autopilot devices/profiles, users,
   groups and verified domains.

Each one uses the same app registration but different permissions.

## App registration

Create a Microsoft Entra app registration:

1. **Authentication → Add a platform → Web**.
2. Redirect URI: `<ORIGIN>/api/v1/sso/azure/callback`.
3. Create a client secret.
4. Copy the **Application (client) ID**, **Directory (tenant) ID** and secret.

Set these on the API Worker:

```bash
cf workers secrets update AZURE_CLIENT_ID --worker mattrax-api --type secret_text --text '...'
cf workers secrets update AZURE_CLIENT_SECRET --worker mattrax-api --type secret_text --text '...'
```

### Graph permissions

Grant application permissions and admin consent for the features you use:

| Permission                                    | Used for                                                     |
| --------------------------------------------- | ------------------------------------------------------------ |
| `Directory.Read.All`                          | Users, groups, verified domains and service-principal lookup |
| `Group.Read.All`                              | Group assignment and directory sync                          |
| `DeviceManagementServiceConfig.ReadWrite.All` | Autopilot profiles and imports                               |
| `DeviceManagementManagedDevices.Read.All`     | Autopilot device sync                                        |
| `DelegatedPermissionGrant.ReadWrite.All`      | Revoking admin consent when a tenant unlinks                 |
| `DeviceLocalCredential.Read.All`              | Reading Windows LAPS local administrator passwords           |
| `BitlockerKey.Read.All`                       | Listing and revealing BitLocker recovery keys                |

`DeviceLocalCredential.Read.All` is only needed when Windows LAPS passwords are backed up
to Microsoft Entra ID and an operator reveals one. `BitlockerKey.Read.All` is needed for
the BitLocker key list and reveal; the list is metadata-only, while a reveal fetches the key
with `$select=key` and is audited by Entra. Both are application permissions with admin
consent. A missing permission surfaces as `ConsentRequired` with the Graph error. An app that does
not use directory sync can grant `Application.Read.All` instead of `Directory.Read.All`;
either one is enough for the service-principal lookup used by consent revocation.

## Dashboard SSO

1. Open **Settings → Identity → Single sign-on**.
2. Enter the Entra tenant id.
3. Enable SSO.
4. Optionally enable **Create accounts on first sign-in**.
5. Optionally require MFA for owners and admins.

Administrators sign in from the login page with their work email or the SSO button.
Mattrax validates the OIDC flow and maps the Entra object id to a local account. Accounts
without a local invitation are created only when auto-provisioning is on. Directory sync is
separate and only maintains tenant users for device policy.

Verified domains are shown under **Settings → Identity → Domains**. They come from Graph
and determine which email domains route to the tenant's SSO.

### Require MFA

`requireMfa` blocks owners and admins without an authenticator app or passkey from the
tenant's APIs with a 403. Accounts keep read access. The account page prompts the user to
enroll a factor.

## Directory sync

Mattrax can sync users, groups and domains from Entra on a schedule.

1. Configure the Graph app.
2. Open **Settings → Identity → Directory sync**.
3. Choose **Off**, **Hourly**, **Daily** or **Weekly**.
4. Run a sync now to seed the cursors.

Sync uses Graph delta queries, a tenant-scoped lock with a 15-minute stale takeover, and
per-page transactions. A failure records `lastError`, sets `status: error` and leaves the
previous cursor usable. The hourly cron sweeps due tenants; the daily maintenance job runs
it too, so a single-cron deployment still syncs.

Endpoints:

```text
GET/PATCH /api/v1/tenants/:tenantId/identity/directory
POST      /api/v1/tenants/:tenantId/identity/directory/sync
GET       /api/v1/tenants/:tenantId/identity/domains
POST      /api/v1/tenants/:tenantId/identity/domains/refresh
```

### SCIM instead of Graph

If you do not want Graph directory sync, use SCIM 2.0:

- Create a SCIM token under **Settings → Identity → SCIM tokens**.
- Configure your IdP with the base URL and token.
- Users and groups are provisioned over `/scim/v2/:tenantId/Users` and `/Groups`.

See [Identity and access](/admin/identity) for the full SCIM surface.

## Device compliance reporting

Mattrax can publish each managed device's compliance state to Entra ID so
Conditional Access can require a compliant device.

1. Connect Entra SSO for the tenant (Settings → Identity).
2. Grant the Graph permissions below.
3. Open **Settings → Identity → Entra compliance**.
4. Choose the platforms, the health levels that count as compliant and the
   schedule.
5. Order the compliance rules, set each rule's grace and threshold, then preview
   **What would be sent** before enabling reporting.
6. Tick the **Approved Windows MDM app confirmed** checkbox only after Microsoft
   has approved the tenant's Azure app for Windows compliance writes.

The state is derived from the same evidence as the device page: enrollment
status, derived health reasons and the ordered rule list. The default rules are
`managed` and `osMinimum`; `includeOsPolicy` stays in step with the
`osMinimum` rule so an older client cannot enable one without the other.
Unknown evidence is reported as `unknown` unless the tenant chooses to treat
it as non-compliant. Only a state change is pushed; a reason-only change stays
in the audit trail.

### Ordered rules

Rules run in the order the tenant saved them, and every enabled rule emits one
ordered reason. Supported rules:

| Rule               | Threshold / target                    | Platform                                       |
| ------------------ | ------------------------------------- | ---------------------------------------------- |
| `managed`          | —                                     | All. Apple User Enrollment (BYOD) and an ADE device still in Setup Assistant fail. |
| `encryption`       | —                                     | macOS (FileVault), Windows (BitLocker), Android evidence. iOS/iPadOS are not-applicable. |
| `passcode`         | —                                     | iOS, iPadOS, Android. macOS and Windows are not-applicable. |
| `firewall`         | —                                     | macOS and Windows.                             |
| `jailbreak`        | —                                     | iOS and iPadOS.                                |
| `root`             | —                                     | Android.                                       |
| `staleCheckIn`     | Days since check-in                   | All.                                           |
| `diskSpace`        | Free GB minimum                       | All.                                           |
| `requiredApp`      | Bundle or package id                  | All. Unknown while the app inventory has never reported. |
| `requiredProfile`  | Configuration kind                    | All, from the device's effective policy scope.  |
| `osMinimum`        | Tenant per-platform OS policy         | All.                                           |

Firewall and compromised-device evidence comes from tenant script attributes
(`firewall`, `jailbroken`, `rooted`). A rule that does not apply to the
platform reports `not-applicable`, never compliant. A rule's `graceMinutes`
delays only that rule's downgrade and is tracked in its own journal clock; zero
inherits the tenant grace period.

`reportWindowsGraph` alone is not enough to write to Entra. Graph writes also
require `windowsGraphAcknowledged`, because Microsoft only accepts
`isCompliant`/`isManaged` writes from Intune or an approved MDM app. Until
it is acknowledged the Windows Graph channel is skipped and the transition can
still be exported through a webhook. Turning the acknowledgment on backfills
the current state to Graph even when a webhook already reported it, because the
two channels keep separate delivery state.

A device that becomes `unknown` or `not-applicable` after a successful Graph
report clears the stale Entra value (`isCompliant: false`) instead of leaving a
compliant device object behind. A first-time unknown/not-applicable result does
not create a blocking report.

Reason-only changes do not push, but they do write a distinct
`entra.compliance_reasons_changed` audit entry so a rule edit is traceable.
The settings status shows a bounded sample of the fleet and reports
`truncated`; `preview` accepts `deviceId`, `limit` and `offset` so a
single-device view never evaluates the rest of the tenant.

### Delivery paths

| Platform           | Mechanism                                                  | Status                                                                                                                         |
| ------------------ | ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| Windows            | Graph `PATCH /devices/{id}` with `isCompliant`/`isManaged` | Implemented. Requires an Entra-joined device and Microsoft approval for Mattrax as an MDM app for Windows.                     |
| macOS, iOS, iPadOS | Microsoft Partner Compliance Management API                | Requires partner onboarding. Until then the transition is exported to webhooks for an operator bridge, not Conditional Access. |
| Android            | Microsoft Partner Compliance Management API                | Same partner onboarding limitation.                                                                                            |

Windows matching uses the `AADDeviceID` the device reports, which is the Entra
device object's `deviceId`. Apple and Android MDM payloads do not carry the
Entra object id, so the export includes the hardware serial and lets the
partner/bridge resolve it.

### Extra Graph permission

| Permission             | Used for                                                       |
| ---------------------- | -------------------------------------------------------------- |
| `Device.ReadWrite.All` | Reading the Entra device and setting `isCompliant`/`isManaged` |

This is an application permission with admin consent. A missing permission
surfaces as `ConsentRequired`; a device with no matching Entra object is
recorded as a retryable failure rather than reported as compliant.

Entra's `complianceExpirationDateTime` is read-only, so Mattrax cannot set a
freshness deadline on the device object. The last reported state therefore
persists until Intune or the tenant's compliance-partner policy expires it.
A stale or disabled tenant is visible in the compliance audit trail and the
settings status, not by an Entra-side expiry that Mattrax controls.

### Endpoints

```text
GET   /api/v1/tenants/:tenantId/identity/compliance
PATCH /api/v1/tenants/:tenantId/identity/compliance
GET   /api/v1/tenants/:tenantId/identity/compliance/preview?deviceId=&limit=&offset=
POST  /api/v1/tenants/:tenantId/identity/compliance/sync
```

Reads need `identity.read`; configuration and manual sync need
`identity.write`, and sync also requires step-up (`sso-policy`). The global
auth policy treats an account API token or MCP OAuth token as its own proof of
possession, so those callers do not need a browser step-up grant; a session
caller without a recent grant receives `StepUpRequired`. The hourly cron evaluates due tenants. A failed delivery
backs off exponentially from 30 seconds to one hour, and retries on the next
run without treating the device as already reported.

## Windows federated enrollment

By default Windows uses `OnPremise` authentication and WSTEP certificates. Federated mode
lets Windows authenticate with an Entra token.

Requirements:

- The tenant has an Entra tenant id in its SSO configuration.
- `WINDOWS_FEDERATED_AUDIENCE` is set (defaults to `AZURE_CLIENT_ID`).
- The Windows client offers `Federated` in its discovery auth policies.

When enabled, the tenant token becomes `mttxw2` and the policy/enroll requests must carry
an Entra JWT. Mattrax validates:

- Signature against the tenant JWKS
  (`https://login.microsoftonline.com/<tid>/discovery/v2.0/keys`, cached one hour)
- Issuer `https://login.microsoftonline.com/<tid>/v2.0`
- `tid`, audience, `exp` and `nbf`

A wrong tenant, issuer, audience or signature fails closed as `UnknownDevice`.

:::warning Preview
The federated handshake is fixture-tested but has not been validated against real Entra
and Windows hardware. Test in a lab tenant before a production rollout.
:::

## Autopilot join types

Autopilot profiles pass a join type to Graph:

| Join type                    | Notes                                  |
| ---------------------------- | -------------------------------------- |
| `azureADJoin`                | Standard Entra join                    |
| `azureADJoinUsingDeviceAuth` | Device-auth join                       |
| `hybridAzureADJoin`          | Only with `userDriven` deployment mode |

Mattrax does not perform the Entra join itself; Windows and Autopilot do. Mattrax creates
the deployment profile and assigns it to an Entra group.

## Limitations

- Dashboard SSO is Entra OIDC only. SAML is not implemented.
- There is no IdP group-to-role mapping; SCIM/Graph groups are for visibility and device
  targeting, not for tenant roles.
- Conditional Access itself is configured in Entra, not modelled here. Windows compliance
  reporting needs Microsoft MDM-app approval; Apple and Android need Partner Compliance
  Management onboarding. Device registration management is not modelled.
- Federated WSTEP and Autopilot OOBE need real-hardware validation.
- Directory sync is application-side; large tenants may take multiple pages and runs.

## Next

- [Autopilot](/platforms/windows/autopilot)
- [Identity and access](/admin/identity)
