# Policies

A policy is a named container with a priority and one or more configurations. Assignments
decide which devices receive it; resolution decides which configuration wins when several
policies apply.

## Policy pages

A policy has four sibling views: **Overview**, **Design**, **Assignments** and
**Deployment**. All four show the same breadcrumb — **Tenant → Policies → policy name →
view** — and the tab strip links the views to each other. Assignments, Deployment and
Design also name the policy in their **Back to …** link. Deep links such as
`/t/:tenantId/policies/:policyId/assignments` open the same view directly and respect
the reader's permissions.

## Create a policy

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "name": "Baseline",
    "notes": "Company defaults",
    "priority": 100,
    "configurations": {
      "mttx.apple.device": { "camera": false }
    }
  }'
```

Patching a configuration with `null` deletes that kind. Every configuration is validated
before any write.

## Import a policy

**Policies → Create policy → Import it from a file** starts a new policy. When the
tenant has no policies yet, the empty policies list also offers **Import**.
**Import configurations** in the policy editor adds configurations to an existing policy.
Supported sources:

- a `.mobileconfig` profile, uploaded or pasted as text;
- a policy document exported from Mattrax, YAML or JSON;
- a bare policy object with a `name`, pasted as JSON.

### The document format

An import contains exactly one policy, in the same versioned document that
`mattrax policies export` writes:

```json
{
  "version": 1,
  "policies": [
    {
      "name": "Baseline",
      "notes": "Company defaults",
      "priority": 100,
      "enabled": true,
      "configurations": {
        "mttx.apple.device": { "camera": false }
      },
      "configurationScopes": {
        "mttx.apple.custom.wifi": "user"
      }
    }
  ]
}
```

`name` is required; `notes`, `priority` and `enabled` are optional. Each key in
`configurations` is a [configuration kind](#configuration-kinds) and its value is the same
payload the editor saves. `configurationScopes` is optional and an omitted kind is
device-scoped. A document with several policies is refused: export the one you need.

```bash
mattrax policies export --id "$POLICY_ID" --format json -o policy.json
```

The same import is available over the API: `POST /policies` accepts `configurations` and
`configurationScopes` alongside the metadata, and `PATCH /policies/:id` adds or replaces
them on an existing policy. A configuration rejected by validation aborts the whole
request.

### Preview and conflicts

The preview lists every imported kind as **Added**, **Replaced**, **Unchanged** or
**Skipped** before anything is saved. Importing into an existing policy:

- changes only configurations: its name, notes, priority, assignments and enabled state
  stay as they are;
- keeps a kind it already has unless you choose **Replace existing kinds**;
- keeps the stored delivery scope of an existing kind when the document does not name one;
- reports an identical configuration as unchanged, so re-importing is a no-op.

### Mobileconfig

A profile is stored as `mttx.apple.custom.imported` (or the next free `imported2`, …) with
its bytes base64-encoded. A signed profile keeps its signature and deploys byte-for-byte.
A top-level `PayloadScope` of `User` selects the Apple user channel; anything else is
device-scoped.

### Validation

Saving validates every imported configuration through the same rules as the editor:
unknown kinds, a malformed profile, an escrow certificate the tenant does not hold, a
policy variable that does not resolve, or an application that does not exist in the tenant
reject the request and nothing is written. The import requires `policies.write` and only
touches the current tenant.

## Configuration kinds

| Kind                            | Platform | Payload                                              |
| ------------------------------- | -------- | ---------------------------------------------------- |
| `mttx.apple.device`             | Apple    | Built-in settings; currently `{ "camera": boolean }` |
| `mttx.apple.custom.<id>`        | Apple    | Base64 `.mobileconfig`                               |
| `mttx.apple.certificate.<id>`   | Apple    | Trusted root PEM for DDM                             |
| `mttx.apple.pkcs.<id>`          | Apple    | PKCS certificate profile with sealed PKCS#12         |
| `mttx.apple.pfx.<id>`           | Apple    | Imported PFX identity (device or user channel)       |
| `mttx.apple.mail.<id>`          | Apple    | Mail account with optional S/MIME settings           |
| `mttx.apple.declaration.<id>`   | Apple    | Raw DDM declaration                                  |
| `mttx.apple.application.<id>`   | Apple    | App install: catalogue reference or inline app       |
| `mttx.apple.lockScreenMessage`  | Apple    | Lock screen default: message and include-asset-tag   |
| `mttx.appProtection`            | Apple/Android | App protection (MAM) settings for BYOD devices  |
| `mttx.windows.custom.<id>`      | Windows  | OMA-URI node or `{ nodes: [...] }`                   |
| `mttx.windows.certificate.<id>` | Windows  | Trusted root certificate                             |
| `mttx.windows.pkcs.<id>`        | Windows  | PKCS certificate profile with sealed PKCS#12         |
| `mttx.windows.pfx.<id>`         | Windows  | Imported PFX identity (device or user store)         |
| `mttx.android.policy.<id>`      | Android  | AMAPI policy fragment                                |
| `mttx.android.certificate.<id>` | Android  | Trusted root as an ONC user CA                       |

An Apple application configuration installs on every device in the policy's scope. It
references a catalogue row (`{ "applicationId": "…" }`) or carries its own manifest, store
id or uploaded `.pkg` metadata. See [Applications](/manage/applications#applications-in-a-policy),
[Apple DDM](/platforms/apple/ddm), [Windows policies](/platforms/windows/policies) and
[Android policies](/platforms/android/policies).

### Certificate profiles

Certificate profiles are scoped and delivered like every other configuration. A trusted
root is the prerequisite for any certificate a device should trust, including the SCEP
device identity Mattrax issues itself.

| Profile             | Apple                    | Windows                    | Android                    | Use it for                                            |
| ------------------- | ------------------------ | -------------------------- | -------------------------- | ----------------------------------------------------- |
| Trusted root        | `mttx.apple.certificate` | `mttx.windows.certificate` | `mttx.android.certificate` | Trust the enterprise CA before issuing anything       |
| PKCS certificate    | `mttx.apple.pkcs`        | `mttx.windows.pkcs`        | Not supported              | Wi-Fi/VPN/email identities issued by an enterprise CA |
| Imported PFX        | `mttx.apple.pfx`         | `mttx.windows.pfx`         | Not supported              | A shared or per-user PKCS#12, especially S/MIME       |
| S/MIME mail account | `mttx.apple.mail`        | Not supported              | Not supported              | Signing/encrypting mail with a PFX or PKCS identity   |

The certificate payload is:

```json
{
  "mttx.apple.pfx.smime": {
    "pfx": "<base64 PKCS#12; stripped before storage>",
    "password": "<PFX password; sealed before storage>",
    "certificatePem": "-----BEGIN CERTIFICATE-----…",
    "fileName": "person.pfx",
    "keyLocation": "tpm-preferred",
    "exportable": false
  }
}
```

Only `pfx`, `password`, `certificatePem` and `fileName` are supplied on the first save
(or when rotating). Mattrax parses the PFX, verifies its password and integrity, and
requires the supplied leaf certificate to match one in the file; a legacy RC2 PFX must be
re-exported with modern AES/PBES2. It seals the PFX and password with `AUTH_SECRET` and
stores the public leaf metadata (`subject`, `notAfter`,
`fingerprintSha256`, `materialSha256`) in the configuration. The API never returns the
sealed bytes, deployment snapshots keep only the metadata, and tenant exports exclude the
material; after a restore, upload the PKCS#12 again.

#### SCEP, PKCS and PFX

- **SCEP** is Mattrax's own device identity. It is issued at enrollment, renews in-protocol,
  and is what mTLS check-ins use. It is not a general-purpose enterprise certificate
  profile.
- **PKCS** describes a certificate an enterprise CA issued. It records the CA, template,
  subject format, key usage, validity and renewal threshold. Mattrax cannot call an
  enterprise CA or NDES, so the operator must issue the PKCS#12 with the existing
  certificate connector, then upload it here. Renewal is reported from `notAfter` and the
  threshold; it is not automatic.
- **Imported PFX** is the same delivery path without issuance metadata. Use it when the
  PKCS#12 already exists, including a shared S/MIME decryption identity.
- The same PKCS#12 is delivered to every device or user in scope. Mattrax cannot issue a
  unique certificate per device; a CA connector that does is external infrastructure.

Apple devices receive a DDM identity asset and `security.identity` declaration on
macOS 14/iOS 17+, or a `com.apple.security.pkcs12` profile on legacy delivery. Windows
receives the `ClientCertificateInstall/PFXCertInstall` CSP nodes. Android's Management API
has no client-certificate or PKCS API, so `mttx.android.pkcs` and `mttx.android.pfx` are
rejected with an explanation; only a trusted root is available there.

### S/MIME

`mttx.apple.mail.<id>` creates an Apple Mail account and can reference a PKCS or PFX kind
from the same policy:

```json
{
  "mttx.apple.mail.work": {
    "visibleName": "Work Mail",
    "emailAddress": "person@example.com",
    "incoming": {
      "serverType": "IMAP",
      "hostName": "imap.example.com",
      "authenticationMethod": "None"
    },
    "outgoing": { "hostName": "smtp.example.com", "authenticationMethod": "None" },
    "smime": {
      "signing": { "enabled": true, "certificateKind": "mttx.apple.pfx.smime" },
      "encryption": {
        "enabled": true,
        "encryptByDefault": true,
        "certificateKind": "mttx.apple.pfx.smime"
      }
    }
  }
}
```

On DDM the account is a `com.apple.configuration.account.mail` declaration whose S/MIME
settings point at the identity asset. On legacy delivery the mail payload and a
`com.apple.security.pkcs12` payload are installed in one profile; the profile command is
sealed at rest because it contains the private key and its password. S/MIME is only
emitted for iOS 17+ (Apple defines it there; macOS omits it), and macOS mail declarations
require the user channel while iPhone/iPadOS accept device scope.

Mail server passwords are not stored in policy JSON at all: they would be returned by the
policy API and copied into snapshots and exports. Use SSO/`None`, a custom
`.mobileconfig`, or an identity-based setup. Password-based authentication on DDM also
needs a credentials asset Mattrax does not create, so it is reported as unsupported.

The device page lists the certificate each policy material delivers with its expiry.
Apple also reports managed certificates from `security.certificate.list`, which the device
page shows as device evidence. Windows has no certificate inventory, so its entries are
labelled **Policy material** rather than installed evidence.

### Lock screen message default

`mttx.apple.lockScreenMessage` is a group-level default for the
[lock screen message](/manage/devices#lock-screen-message) shown on supervised iPhone and
iPad devices:

```json
{
  "mttx.apple.lockScreenMessage": {
    "message": "If found, return to the IT desk",
    "includeAssetTag": true
  }
}
```

Unlike the other Apple kinds it is not a declaration. Mattrax resolves the winning config
for each device on check-in and installs the `com.apple.shareddeviceconfiguration`
profile with `LockScreenFootnote` and, when `includeAssetTag` is on, the device's
asset tag as `AssetTagInformation`. Devices without an asset tag skip delivery and the
device page explains why. A per-device override on the device page wins over this
default; removing the default removes the profile when no override remains. Policy
delivery state only tracks declarative kinds, so follow the `InstallProfile` command
under the device's Command history.

### App protection (BYOD)

`mttx.appProtection` protects work data and its only supported settings are the
ones the platform's own management channel can enforce without an app SDK:

```json
{
  "mttx.appProtection": {
    "blockCopyPaste": true,
    "blockSaveAs": true,
    "requireWorkProfileLock": true,
    "encryptWorkData": true
  }
}
```

The policy is device-scoped. Mattrax projects it per platform:

| Setting                  | Apple User Enrollment                                              | Android work profile                                                   |
| ------------------------ | ------------------------------------------------------------------ | ---------------------------------------------------------------------- |
| `blockCopyPaste`         | `allowOpenFromManagedToUnmanaged`, `allowOpenFromUnmanagedToManaged` false, `requireManagedPasteboard` true | Already the work-profile default (`COPY_FROM_WORK_TO_PERSONAL_DISALLOWED`); Mattrax adds no switch |
| `blockSaveAs`            | `allowOpenFromManagedToUnmanaged` false                            | `crossProfilePolicies.crossProfileDataSharing` = `CROSS_PROFILE_DATA_SHARING_DISALLOWED` |
| `requireWorkProfileLock` | Not available; needs an app SDK                                     | A `passwordPolicies` entry with `SCOPE_PROFILE` and `REQUIRE_SEPARATE_WORK_LOCK`; a device-scoped passcode is left untouched |
| `encryptWorkData`        | Already provided; iOS encrypts managed app data under the user's passcode | `encryptionPolicy` = `ENABLED_WITH_PASSWORD`                   |

Apple's settings are delivered as a `com.apple.applicationaccess` profile (through the
DDM legacy declaration, or `InstallProfile` on a pre-DDM device) **only to iOS/iPadOS User
Enrollment devices**. macOS, watchOS, tvOS and visionOS have no enforceable app-protection
subset, so they report the policy as unsupported rather than installing an inert profile.
A policy whose settings only apply to Android is reported as skipped for Apple devices
rather than installing an empty profile.

App protection combines with the tenant's `mttx.android.policy.*` fragments using
**stricter-wins** semantics: a work-profile lock, encryption or cross-profile restriction
in another policy is never lowered. A missing field means "leave the platform default",
not "disable", and applying the app-protection policy before or after the device policy
produces the same result. A `SCOPE_DEVICE` passcode is never edited to carry the
profile-only `unifiedLockSettings`; the separate work lock is added as its own
profile-scoped `passwordPolicies` entry.

Windows app protection (MAM) needs Intune or a wrapped app. The Windows OMA-DM channel
cannot protect data inside an application, so this policy delivers nothing to Windows and
the dashboard says so. There is no per-app PIN, per-app encryption key or conditional
launch on iOS without an app SDK. Unknown keys are rejected when the policy is saved, so a
MAM-WE setting cannot be stored as if Mattrax enforced it.

Use [selective wipe](/manage/devices#selective-wipe-byod) to remove the work data when a
person leaves; it is the only destructive control offered on a BYOD device.

## The designer

The dashboard policy designer and the public `/designer` page read the same catalogue:

- Apple and Android from one file each.
- Windows split into a browse index, per-collection files and a search index.

Selections are stored as `mttx.apple.custom.designer` or
`mttx.apple.declaration.d<hash>`. The designer is optional; you can upload a profile or
write a declaration directly.

The designer and the policy creation form can start from a reviewed CIS benchmark. The
picker shows coverage and every control, and applies only the controls you select without
removing unrelated settings. See [CIS benchmark templates](/reference/cis-templates).

See [Policy catalogue](/reference/policy-catalogue) for file sizes and regeneration.

## Assign

### To a group

```bash
curl -X PATCH "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/groups/$GROUP_ID" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "membership": {
      "assign": { "policies": [{ "id": "policy_id", "mode": "include" }] },
      "unassign": { "policies": [] }
    }
  }'
```

### To a device

```bash
curl -X PATCH "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies/$POLICY_ID/assignments" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "assign": [{ "id": "device_id", "mode": "include" }],
    "unassign": []
  }'
```

## Precedence

Resolution is evaluated per policy:

1. Direct device **exclude** removes it entirely.
2. Direct device **include** beats group includes and excludes.
3. Group **exclude** vetoes group delivery. A direct include can still add it.
4. Highest `priority` wins. Ties: newest `updatedAt`, then ascending policy id.

Inspect the trace:

```bash
curl "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/$DEVICE_ID/effective-policy" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

## Sync

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies/sync" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "ids": ["policy_id"] }'
```

Apple devices receive an APNs wake-up. Windows waits for polling. Android pushes the
policy directly.

## Disable a policy

Disabling stops delivery without deleting the policy. Its configuration and assignments
stay in place, so you can enable it again later.

```bash
curl -X PATCH "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies/$POLICY_ID" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "enabled": false }'
```

A disabled policy contributes nothing to resolution: its settings are withdrawn from
scoped devices and it cannot override or exclude another policy. Apple devices and Android
are updated immediately; Windows converges on its next check-in, where settings that are
no longer desired are deleted. Deployment history records the state change, and rolling
back to an older deployment restores its enabled state.

## Deployment history

Every save creates a snapshot:

```bash
curl "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies/$POLICY_ID/deployments" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

Roll back:

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies/$POLICY_ID/deployments/$DEPLOYMENT_ID/rollback" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

## Preview a mobileconfig

Upload a profile and inspect the parsed payloads before creating a policy:

```bash
curl -X POST "$MATTRAX_URL/api/v1/policy/preview-mobileconfig" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "content": "<base64>" }'
```

## Duplicate and delete

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies/$POLICY_ID/duplicate" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"

curl -X DELETE "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/policies" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "ids": ["policy_id"] }'
```

## Editing safely

The policy metadata form, the configuration editor and the designer all guard unsaved
changes. Navigating away, closing the tab or leaving the editor asks **Discard** or
**Keep editing** instead of dropping the work silently. Password fields (for example a
Wi-Fi payload's password) have a reveal button so a long value can be checked before
saving.

## Policy variables

Configuration payloads can interpolate per-device values. The supported contexts are:

| Variable             | Value                                                       |
| -------------------- | ----------------------------------------------------------- |
| `${device.name}`     | The device's display name in this tenant.                   |
| `${device.serial}`   | The hardware serial reported at enrollment.                 |
| `${device.model}`    | The model name reported by the device.                      |
| `${tenant.name}`     | The tenant (organisation) name.                             |
| `${attribute.<key>}` | A device attribute registered in **Settings → Attributes**. |

Variables are resolved when a policy is compiled for delivery, per device, before the
platform compiler runs. Apple declarations, legacy `.mobileconfig` profiles, Windows
SyncML nodes and the effective-policy preview all see the resolved text.

- An unknown variable fails validation with the field path and the offending name, so a
  typo cannot ship as literal text.
- A registered attribute with no value on a particular device resolves to an empty
  string.
- `$${...}` is an escape and renders the literal text `${...}`; `$${device.name}` is sent
  unchanged (without the extra `$`).
- Secrets are never available. Only the contexts above resolve, so
  `${device.recoveryKey}` or `${secret.apiKey}` is rejected.
- Object keys are not interpolated; only string values.

The editor's **Policy variables** hint lists every built-in name plus the tenant's
registered attribute keys. `GET /api/v1/tenants/:tenantId/policy-variables` returns the
same list for tooling.

## Application payloads

Policies can store application files in R2:

```text
POST /api/v1/tenants/:tenantId/policies/:id/applications
GET  /api/v1/tenants/:tenantId/policies/:id/applications/:sha256
```

The download returns JSON with base64 `content`, not binary bytes. Reference the upload from
a `mttx.apple.application.<id>` configuration (with `sha256`, `fileName`, `bundleId` and
`version`) to serve it to Macs through a signed, expiring URL. See
[Applications](/manage/applications#applications-in-a-policy).

## Limitations

- The built-in Apple device configuration is limited to the camera restriction.
- `mttx.apple.application.<id>` installs a catalogue, manifest, store or uploaded app.
  A catalogue `.pkg` targets macOS and a catalogue `.ipa` targets iOS/iPadOS; a package
  uploaded against the policy itself is `.pkg`-only.
- Policy resolution is application-side; very large fleets may see slower syncs.
- Windows only supports OMA-URI `Replace`.
- Android merge rules concatenate arrays; plan fragments accordingly.

## Next

- [Groups](/manage/groups)
- [Applications](/manage/applications)
- [Apple DDM](/platforms/apple/ddm)
