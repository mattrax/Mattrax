# Android policies

Android policies are AMAPI policy fragments. Mattrax merges every effective
`mttx.android.policy*` configuration into one policy, then applies it to the enterprise and
each device.

## Configuration shape

```json
{
  "mttx.android.policy.passcode": {
    "passwordRequirements": {
      "passwordMinimumLength": 8,
      "passwordQuality": "NUMERIC_COMPLEX"
    }
  },
  "mttx.android.policy.apps": {
    "applications": [
      {
        "packageName": "com.example.app",
        "installType": "FORCE_INSTALLED"
      }
    ]
  }
}
```

The value is an AMAPI `Policy` fragment. Mattrax does not translate settings; use Google's
policy reference for field names and allowed values.

## Merge rules

- Objects are deep-merged.
- Later policies win for scalar values.
- Arrays are concatenated with duplicates removed, preserving first-seen order.
- `null` and `undefined` are skipped.
- `name` and `policyName` are rejected at the top level; Mattrax owns the policy name.

The merged document is canonicalised, hashed with SHA-256 and named
`mattrax-<first 24 lowercase alphanumeric characters>`.

`applications` is special-cased: AMAPI rejects a policy that lists a package twice, and
deep merging concatenates arrays, so entries are collapsed to one per `packageName` with
the later definition winning. This is what lets one fragment mark a package `BLOCKED`
while another force-installs it without producing an invalid policy.

## Delivery

On a policy, group or assignment change, Mattrax:

1. Resolves the effective policies for affected devices.
2. Merges and hashes the policy.
3. `PATCH /v1/enterprises/{enterprise}/policies/{policyId}?updateMask=*`.
4. `PATCH /v1/enterprises/{enterprise}/devices/{deviceId}?updateMask=policyName` per device.

Unchanged hashes are skipped. Fan-out is bounded to concurrency 4. A failure is recorded
per device and audited; it never fails the admin write.

Every distinct hash is a separate Google policy resource. A reconcile (the manual sync, or
any full sync) deletes `mattrax-*` policies that no device references and keeps
`mattrax-default`, each device's assigned policy and any policy a device still reports as
applied, so the enterprise does not accumulate one policy per edit.

You can force a push with:

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/android/sync" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

## Trusted root certificates

`mttx.android.certificate.<id>` adds a CA to the policy's Open Network Configuration:

```json
{
  "mttx.android.certificate.corp": {
    "pem": "-----BEGIN CERTIFICATE-----…"
  }
}
```

Mattrax compiles it into `openNetworkConfiguration.Certificates` with `Type: Authority`,
`TrustBits: ["Web"]` and the certificate DER. Existing ONC networks from other fragments
are merged alongside it.

This is a **user-installed CA**, not a system root: it applies device-wide on a fully
managed device (or inside the work profile on a company-owned device with a work profile),
and apps must opt into trusting user-installed CAs. Android's Management API has no
system-root API.

`mttx.android.pkcs.<id>` and `mttx.android.pfx.<id>` are rejected with an explanation.
The Android Management API has no client-certificate or PKCS/NDES API, so Mattrax cannot
deliver a Wi-Fi/VPN client identity or S/MIME certificate there. Use Apple or Windows for
those profiles; Android Wi-Fi trust can use the ONC CA above.

## App protection (BYOD)

`mttx.appProtection` is the dedicated work-profile protection policy. It combines with
the tenant's `mttx.android.policy.*` fragments using **stricter-wins** semantics: it can
raise a work-profile lock, encryption or cross-profile restriction, but it never lowers a
stricter requirement from another policy. A missing field leaves the platform default
alone, and applying the policies in either order produces the same result:

| Setting                  | AMAPI field                                                             |
| ------------------------ | ----------------------------------------------------------------------- |
| `blockCopyPaste`         | Already the work-profile default (`COPY_FROM_WORK_TO_PERSONAL_DISALLOWED`); Mattrax adds no switch |
| `blockSaveAs`            | `crossProfilePolicies.crossProfileDataSharing` = `CROSS_PROFILE_DATA_SHARING_DISALLOWED` |
| `requireWorkProfileLock` | A `passwordPolicies` entry with `passwordScope` = `SCOPE_PROFILE`, `unifiedLockSettings` = `REQUIRE_SEPARATE_WORK_LOCK`, `passwordQuality` = `SOMETHING` |
| `encryptWorkData`        | `encryptionPolicy` = `ENABLED_WITH_PASSWORD`                           |

The work profile is the data boundary: these protections apply to every managed app in
the profile, not to one package. There is no per-app PIN or per-app encryption key in the
Android Management API. A device whose policy is only work-profile scoped keeps its
personal apps, photos and lock screen; [selective wipe](/manage/devices#selective-wipe-byod)
deletes the work profile without erasing the phone.

## Targeting

Android policies use the same group and direct-device assignment model as Apple and
Windows. The policy kind is `mttx.android.policy.<id>`; the id is up to 20 alphanumeric
characters.

## Authoring tips

- Keep one fragment per concern (`passcode`, `wifi`, `applications`) so merge conflicts are
  obvious.
- Remember arrays concatenate. Two policies that both define `applications` produce one
  entry per package (the later policy wins for that package); every other array is a
  combined list, not a replacement.
- Do not set `name` or `policyName`.
- Test with a lab enterprise first. Policy errors are returned by AMAPI and recorded on the
  device's `lastError`.

## Limitations

- There is no managed Google Play approval flow: packages must be approved for the
  enterprise in the Play console before Google will install them. The application
  catalogue's Android entries are merged into `applications`, including their managed
  configuration.
- There is no per-device app install command; AMAPI delivers apps through the policy.
- No compliance state ingestion; device health is derived from inventory.
- Fragments are not validated against Google's schema before they are sent. A field name or
  enum AMAPI rejects is surfaced as the sync's `lastError` on the enterprise and the device,
  and audited as `android.policy_sync_failed`.
- Policy delivery has not been validated against a real enterprise and device.

## Next

- [Android setup and enrollment](/platforms/android/)
- [Policies](/manage/policies)
- [CIS benchmark templates](/reference/cis-templates)
