---
title: "Policies"
titleSuffix: "Mattrax Docs"
description: "Mattrax policies: files of device settings, listed in configuration, checked before deployment and applied to the devices they match."
---

# Policies

A policy is a file of device settings, such as a passcode rule, a Wi-Fi network or a restriction on the camera. You keep policies in your configuration repository and list them in `mattrax.yaml`. When a deployment is approved, every device picks up the policies that apply to it.

## Listing policies

```yaml
policies:
  - policies/android/baseline.yaml
  - policies/apple/restrictions.mobileconfig
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/acme-root.pem
    kind: certificate
```

Each entry is either a path or an object with these fields:

| Field | What it does |
| --- | --- |
| `path` | The policy file, relative to the file that lists it. Required. |
| `kind` | The type of Apple policy: `profile`, `declaration` or `certificate`. Only needed when the file extension doesn't say. |
| `conditions` | Which Apple devices the policy applies to. See [Conditions](#conditions). |
| `raw` | Apple profiles only. Send the profile exactly as written, without Mattrax signing it. See [Apple](../management/apple.md#signing). |
| `validate` | Apple policies only. Set to `false` to skip Mattrax's checks on the file. See [Skipping validation](#skipping-validation). |

## Policy types

The file extension decides what kind of policy a file is:

| File | Platform | Policy type |
| --- | --- | --- |
| `.yaml`, `.yml`, `.json` | Android | [Android policy](../management/android.md#policies) |
| `.mobileconfig`, `.plist` | Apple | [Configuration profile](../management/apple.md#configuration-profiles) |
| Any, with `kind: declaration` | Apple | [Declaration](../management/apple.md#declarations) |
| Any, with `kind: certificate` | Apple | [Certificate](../management/apple.md#certificates) |

Because `.json` files are treated as Android policies, an Apple declaration written in JSON always needs `kind: declaration`.

## Conditions

Conditions limit a policy to the devices it suits, for example a setting that only exists on newer OS versions. A device reports facts about itself, such as its OS and version, and a policy only applies when every condition matches.

Android and Apple write conditions in different places:

- **Apple** conditions go on the policy entry in `mattrax.yaml`, as in the example above. The server checks them against what the device reports.
- **Android** conditions go inside the policy file. The device checks them itself. See [Android conditions](../management/android.md#conditions).

Apple supports two conditions:

| Condition | Values |
| --- | --- |
| `os` | `ios`, `ipados`, `macos`, `tvos` or `visionos` |
| `os_version` | One or more comparisons separated by commas, such as `">= 17"` or `">= 14, < 18"`. Operators are `>=`, `<=`, `>`, `<`, `=`, `==` and `!=`. |

If a device hasn't reported its OS version yet, a policy with an `os_version` condition doesn't apply to it until it does.

Conditions only choose which settings a device gets. They're never used to decide what a device is allowed to access.

## Validation

`mttx validate` checks every policy before you deploy, and the server checks again when a deployment is created. To check a single file while you write it, run `mttx policies validate <file>`, adding `--kind` for Apple declarations and certificates. A policy that fails stops the deployment, so a broken file never reaches devices.

What's checked depends on the type:

- **Android policies** are checked against Mattrax's list of supported settings. Unknown settings, wrong value types and out-of-range numbers are errors, and settings in different policies that can't be combined are reported as conflicts.
- **Apple profiles** must be a valid property list, signed or unsigned, smaller than 1 MiB, and must not contain an MDM payload (`com.apple.mdm`). The keys inside each payload aren't checked yet, so test new profiles on a device before rolling them out widely.
- **Apple declarations** need a `Type` and a `Payload`.
- **Apple certificates** must be a single certificate in PEM format.

### Skipping validation

Some policies may be valid on a device even though Mattrax's checks reject them, such as a profile using a new payload. Setting `validate: false` on an Apple policy tells Mattrax to skip its checks on that file:

```yaml
policies:
  - path: policies/apple/beta-feature.mobileconfig
    validate: false
```

With `validate: false`:

- **Profiles** are sent exactly as written, without any of the checks above. Mattrax doesn't sign them either, so they behave like `raw: true`: devices show an unsigned profile as unverified, or refuse it, unless you sign it yourself.
- **Certificates** are sent without the PEM check.
- **Declarations** still need a `Type` and a `Payload`, because Mattrax needs them to deliver the declaration.

Skipping validation is only supported for Apple policies. Android policies are compiled from their settings, which needs the checks, so `validate: false` on an Android policy is an error in `mttx validate` and when a deployment is created.

## How policies are identified

A policy is identified by its path relative to `mattrax.yaml`. Renaming or moving a file makes it a new policy: devices remove the old one and apply the new one. Android policies can set an `id` in the file to keep the same identity when the file moves.

## Who gets a policy

Every device in the tenant gets every policy whose conditions it matches. Targeting policies at groups of devices or users isn't available yet.

## Sharing policies

`extends` lets one configuration pull in files from another directory, and policy paths resolve from the file that lists them. A shared baseline can live in its own directory, or a Git submodule, with its own `policies` list:

```yaml
# mattrax.yaml
extends:
  - baselines/cis/mattrax.yaml
```

Lists are never merged across files, so only one file can define `policies`.