# Mattrax configuration

This repository is the configuration for one Mattrax tenant. Mattrax is an open-source device management (MDM) system for Apple, Android and Windows devices. The files here describe the desired state of the tenant: its settings, the administrators who can manage it and the policies applied to devices.

Full documentation is at <https://mattrax.app/docs/>.

## How changes reach devices

1. Edit the files in this repository.
2. Run `mttx validate` and fix every error it reports.
3. Run `mttx deployment create -m "<what changed>"`. This uploads an immutable snapshot of the configuration as a pending deployment.
4. A person approves it with `mttx deployment approve`. Approval makes the deployment active and devices start syncing to it.

Never approve or promote a deployment yourself. Approval is the human review step. Stop after creating the deployment and tell the person which version to review.

To roll back, a person promotes an earlier approved deployment with `mttx deployment promote <version>`.

## Files

`mattrax.yaml` is the root of the configuration. It has three top-level keys:

```yaml
tenant:
  id: tnt_...            # Links this repository to the tenant. Do not change.
  server: https://...    # Self-hosted server URL. Absent for Mattrax Cloud.
  name: Acme Inc.
  domain: acme.example   # Used for Android email enrollment discovery.
  support:
    name: IT Help Desk
    email: it@acme.example
  android:
    enrollment:
      mode: device_owner # or work_profile
  apple:
    enrollment:
      code: !Secret apple-enrollment-code@1

accounts:                # People who can administer the tenant.
  - name: Jane Admin
    email: jane@acme.example

policies:                # Device settings, one file per policy.
  - policies/android-baseline.yaml
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
```

Unknown keys are errors.

- `extends: [other.yaml]` merges another file into this one. The same key must not be defined in two files, and lists are never merged, so keep each list (such as `policies`) in one file.
- `!File path` inlines a text file. For `tenant.icon` it uploads the file as an asset instead.
- `!Secret name@version` references a secret stored on the server.

Paths are relative to the file that contains them.

### Policies

The file extension decides the policy type:

| File | Type |
| --- | --- |
| `.yaml`, `.yml`, `.json` | Android policy |
| `.mobileconfig`, `.plist` | Apple configuration profile |
| any, with `kind: declaration` | Apple declaration (JSON or YAML with `Type` and `Payload`) |
| any, with `kind: certificate` | Apple certificate (one PEM certificate) |

An Android policy file looks like this:

```yaml
type: android
conditions:
  os_version: ">= 13"
payload:
  cameraDisabled: true
  passwords:
    minimumLength: 8
```

When two Android policies set the same setting, Mattrax merges them using the most restrictive value. Values that can't be merged, such as two allowlists with nothing in common, make the deployment fail. Apple profiles must not contain a `com.apple.mdm` payload.

## Secrets

Never write passwords, keys or other sensitive values into this repository.

1. Ask the person to run `mttx secret create <name>`, or pipe the value in with `printf '%s' "$VALUE" | mttx secret create <name>`.
2. Reference the printed version in configuration, for example `!Secret wifi-password@2`.

A deployment can only reference the latest version of each secret. Secrets work in text fields of `mattrax.yaml`, such as `tenant.support.email`, `tenant.apple.enrollment.code` or SSO settings. They can't be used inside policy files.

## Useful commands

| Command | Does |
| --- | --- |
| `mttx validate` | Resolve and check the configuration. `--offline` skips server checks. |
| `mttx policies validate <file>` | Check one policy file. Add `--kind declaration` or `--kind certificate` for Apple files whose extension doesn't say. |
| `mttx deployment create -m <message>` | Upload a pending deployment. |
| `mttx deployment list` / `get <version>` | Show deployments and their status. |
| `mttx deployment export <version> <dir>` | Download what a deployment contained. |
| `mttx secret list` | List secrets and their latest versions. |
| `mttx devices list` / `get <id>` | Show devices and what they report. |
| `mttx enrollment show` | Show enrollment status and required DNS records. |
| `mttx apple apns status` | Show the Apple push certificate and its expiry. |
| `mttx auth status` | Show who is signed in. |

Device actions such as `mttx devices wipe` or `mttx devices unenroll` affect real devices. Only run them when the person has asked for that exact action on those exact devices.

## Checking your work

- Run `mttx validate` after every change. It reports the file and line of each problem.
- Removing an email from `accounts` removes that person's access when the deployment is approved. The server refuses to let someone approve a deployment that removes their own account.
- Before creating a deployment, summarise what will change on devices and who it affects.