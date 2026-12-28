# Mattrax configuration

This repository is the configuration for one Mattrax tenant. Mattrax is an open-source device management (MDM) system for Apple, Android and Windows devices. The files here describe the desired state of the tenant: its settings, who can administer it, how people and CI sign in, and the policies applied to devices.

Full documentation is at <https://mattrax.app/docs/>.

## How changes reach devices

1. Edit the files in this repository.
2. Run `mttx validate` and fix every error it reports.
3. Run `mttx deployment create -m "<what changed>"`. This starts a draft, uploads the files the server doesn't have yet, and commits an immutable snapshot as a pending deployment. A draft that isn't committed within 24 hours is discarded.
4. A person approves it with `mttx deployment approve <deployment>`. Approval makes the deployment active and devices start syncing to it.

Never approve a deployment yourself. Approval is the human review step. Stop after creating the deployment and tell the person which deployment ID to review.

To roll back, a person approves an earlier deployment with `mttx deployment approve <earlier-deployment>`.

## Files

`mattrax.yaml` is the root of the configuration. Its main keys:

```yaml
tenant:
  id: tnt_...            # Links this repository to the tenant. Do not change.
  server: https://...    # Self-hosted server URL. Absent for Mattrax Cloud.
  name: Acme Inc.
  domain: acme.example   # Used for Android work email enrollment.
  max_devices: 500       # Optional. Most devices across Apple and Android.
  support:
    name: IT Help Desk
    email: it@acme.example
  android:
    enrollment:
      mode: device_owner # or work_profile
  apple:
    enrollment: {}
  providers:             # How people and CI sign in. See "Access" below.
    - id: entra
      saml:
        metadata_url: https://login.microsoftonline.com/...
    - id: github
      oidc:
        issuer: https://token.actions.githubusercontent.com
  roles:                 # Your own named sets of permissions.
    helpdesk: [devices:read, devices:manage]
  access:                # Who gets which role. See "Access" below.
    - role: administrator
      provider: mattrax
      subject: ...
    - role: helpdesk
      provider: entra
      email: alice@acme.example

policies:                # Device settings, one file per policy.
  - policies/android-baseline.yaml
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
```

Unknown keys are errors.

- `extends: [other.yaml]` merges another file into this one. A key must not be defined in two files, and lists are never merged, so keep each list (such as `policies`) in one file.
- `!File path` inlines a text file. For `tenant.icon` it uploads the file as an asset instead.
- `!Secret name@version` references a secret stored on the server.

Paths are relative to the file that contains them.

## Access

Permissions decide what a person or CI run can do. They're set here, never on the server.

- **Permissions** include `deployments:read`, `deployments:write`, `deployments:approve`, `secrets:read`, `secrets:write`, `devices:read`, `devices:manage`, `devices:self-enroll`, `apns:read`, `apns:write`, `tenants:write` and `billing:manage`.
- **Roles** are named sets of permissions. `administrator` has all of them, and `self-enrollment` has `devices:self-enroll`. Define your own in `tenant.roles`.
- **Access entries** in `tenant.access` give a role to someone. `provider` is a provider's `id` in `tenant.providers`, or `mattrax` for Mattrax SSO when the server has Cloud Services on. An entry can narrow the match with `subject`, `claims`, `email` or `email_domain`.
- A person's permissions are the union of every entry that matches them.

Rules that `mttx validate` checks:

- Every tenant keeps at least one narrowed `administrator` entry on `mattrax` or on a sign-in provider (not a token provider), so someone can always sign in and administer it.
- Every `provider: mattrax` entry must narrow the match with exactly one of `subject`, `email` or `email_domain`. It may not use `claims`.
- Entries for a token provider (such as CI) must set `subject`, the exact subject of the token.
- Each role an entry grants must be built in or defined in `tenant.roles`, and each permission must exist.

Never widen access to make a deployment pass. Tell the person which entry blocks it.

## Policies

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

A deployment can only reference the latest version of each secret. Secrets work in text fields of `mattrax.yaml`, such as `tenant.support.email` or a provider's `client_secret`. `tenant.domain`, a provider's `issuer`, `client_id` and `audience` are plain text. Secrets can't be used inside policy files.

## Useful commands

| Command | Does |
| --- | --- |
| `mttx validate` | Resolve and check the configuration, including roles and access. `--offline` skips server checks. |
| `mttx policies validate <file>` | Check one policy file. Add `--kind declaration` or `--kind certificate` for Apple files whose extension doesn't say. |
| `mttx deployment create -m <message>` | Upload a pending deployment. |
| `mttx deployment list` / `get <deployment>` | Show deployments and their status. |
| `mttx deployment export <deployment> <dir>` | Download what a deployment contained. |
| `mttx deployment approve <deployment>` | Approve and activate a deployment. Person only. |
| `mttx secret list` | List secrets and their latest versions. |
| `mttx devices list` / `get <id>` | Show devices and what they report. |
| `mttx tenant show` | Show the tenant, its enrollment URL, Cloud Services state, active devices and warnings. |
| `mttx domains` | Show the DNS records the tenant's domain needs and whether they are in place. Exits non-zero when one is missing or different. |
| `mttx domains connect` | Set up the records through the DNS provider when it supports Domain Connect; otherwise lists them to add by hand. |
| `mttx services status` | Show the server's Cloud Services connection, server key ID, and the tenant's device allowance on Mattrax Cloud. |
| `mttx apple apns status` | Show the Apple push certificate and its expiry. |
| `mttx auth status` | Show your Mattrax account, your sessions on each server, and what you can do in this tenant. |

Device actions such as `mttx devices wipe` or `mttx devices unenroll` affect real devices. Only run them when the person has asked for that exact action on those exact devices.

## Checking your work

- Run `mttx validate` after every change. It reports the file and line of each problem.
- Removing an access entry removes that person's access when the deployment is approved. The server refuses a deployment that would stop its approver from approving it.
- Before creating a deployment, summarise what will change on devices and who it affects.