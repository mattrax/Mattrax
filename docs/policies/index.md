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
  - path: policies/apple/wifi.apple.yaml
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/acme-root.pem
    kind: certificate
  - policies/windows/device-lock.windows.yaml
```

Each entry is either a path or an object with these fields:

| Field | What it does |
| --- | --- |
| `path` | The policy file, relative to the file that lists it. Required. |
| `kind` | The Apple policy type: `profile`, `yaml_profile`, `declaration` or `certificate`. Only needed when the file extension doesn't say. Not allowed on Android or Windows policies. |
| `conditions` | Which Apple devices the policy applies to. See [Conditions](#conditions). Not allowed on Windows policies yet. |
| `raw` | Configuration profiles (`.mobileconfig` and `.plist`) only. Send the profile exactly as written, without Mattrax signing it. See [Apple](../management/apple.md#signing). |
| `validate` | Set to `false` to skip Mattrax's checks and lints on the file. See [Skipping validation](#skipping-validation). |

## Policy types

The file extension decides what kind of policy a file is:

| File | Platform | Policy type |
| --- | --- | --- |
| `.yaml`, `.yml`, `.json` | Android | [Android policy](../management/android.md#policies) |
| `.apple.yaml`, `.apple.yml`, `.apple.json` | Apple | [YAML profile](../management/apple.md#apple-yaml-profiles) |
| `.mobileconfig`, `.plist` | Apple | [Configuration profile](../management/apple.md#configuration-profiles) |
| Any, with `kind: declaration` | Apple | [Declaration](../management/apple.md#declarations) |
| Any, with `kind: certificate` | Apple | [Certificate](../management/apple.md#certificates) |
| `.windows.yaml`, `.windows.yml`, `.windows.json` | Windows | [Windows policy](../management/windows.md#writing-policies) |

Because `.json` files are treated as Android policies, an Apple declaration written in JSON always needs `kind: declaration`. A `.apple.yaml` file is a YAML profile by default; `kind: yaml_profile` is the same thing, written out.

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

Windows policies don't support conditions yet.

Conditions only choose which settings a device gets. They're never used to decide what a device is allowed to access.

## Definitions

Definitions describe the settings a policy can use: each setting's name and type, the values it accepts, the OS versions it works on and where it applies. Mattrax uses them to [lint](#lints) your policies. A definition source is a versioned set of definitions, with a `definitions.yaml` manifest that gives its format version, name and version.

List the sources your configuration uses in `mattrax.yaml`. `mttx init` adds the default one, `mattrax/configurations`:

```yaml
# mattrax.yaml
definitions:
  - github: mattrax/configurations@1.0.0-beta.1
  - git: https://github.com/acme/mdm-definitions.git
    rev: v2.3.0
    path: definitions
  - path: definitions/local
```

Each entry is one of these:

| Entry | What it is |
| --- | --- |
| `github: owner/repo@MAJOR.MINOR.PATCH` | A GitHub release. Mattrax downloads the `definitions.json` asset of release `v<version>`. The version must be exact. |
| `git`, `rev`, and optional `path` | A git repository at an exact tag or commit (`rev`). The definitions are in `path`, or the repository root. Needs `git` on your computer. |
| `path` | A directory of definitions, relative to the file that lists it. Read from disk every time. |

Mattrax reads each source, bundles it into one file and uploads the bundles with every deployment. Each deployment keeps the bundles it was made with.

Releases and commits don't change, so Mattrax caches GitHub and git sources in `$XDG_CACHE_HOME/mattrax/definitions` when that's set. Otherwise the cache is `~/Library/Caches/Mattrax/definitions` on macOS, `%LOCALAPPDATA%\Mattrax\cache\definitions` on Windows, and `~/.cache/mattrax/definitions` elsewhere. Path sources are read every time. To check your configuration without going online, run `mttx validate --offline`. It uses only cached sources, and a source that isn't cached is an error. Run `mttx validate` once while online to fill the cache.

To move your GitHub sources to the newest release, run:

```bash
mttx definitions update
```

It rewrites each `github:` entry in `mattrax.yaml` to the newest release of the same major version, which is the format this version of `mttx` understands. If a newer major version exists, it tells you, and you need a newer `mttx` to use it. Entries in an extended file aren't rewritten; update that file yourself. Git sources aren't updated, so change their `rev` yourself.

If you write your own definitions, `mttx definitions validate <dir>` checks a directory, and `mttx definitions bundle <dir>` writes the bundle.

## Validation

Mattrax checks each policy in two ways. A policy can fail either check, and they're treated differently.

| | Validity | Lints |
| --- | --- | --- |
| What it means | The file is a well-formed policy: it parses and compiles. | The file is valid, but a definition says a setting is likely wrong or doesn't apply to the device. |
| Examples | Invalid YAML, a profile that isn't a property list, an unknown key in an Apple YAML profile. | A setting name that isn't in the definitions, a value out of range, a setting that needs a newer OS version. |
| Effect | Stops `mttx validate` and blocks the deployment. | Shown as a warning. Never blocks saving or deploying, but approving a deployment with lints needs `--force`. |

Validity is always checked. Lints need definitions: without any, lints are skipped, and `mttx policies validate` says so.

### Validity

What's checked depends on the type:

- **Android policies** are checked against Mattrax's list of supported settings. Unknown settings, wrong value types and out-of-range numbers are errors, and settings in different policies that can't be combined are reported as conflicts.
- **Apple configuration profiles** must be a valid property list, signed or unsigned, smaller than 1 MiB, and must not contain an MDM payload (`com.apple.mdm`).
- **Apple YAML profiles** must compile. Unknown fields, a missing `payloads` list or payload `type`, and values that can't be written to the profile are errors, and each one points at its line.
- **Apple declarations** need a `Type` and a `Payload`.
- **Apple certificates** must be a single certificate in PEM format.
- **Windows policies** must have the right top-level keys, a `settings` map, and values that fit their format. See [Windows](../management/windows.md#writing-policies).

### Lints

Lints compare each setting to its definition. Each lint has a code, such as `lint-unknown-key`, and points at the line it's about. Where Mattrax knows the fix, the lint says so, such as renaming `allowCamra` to `allowCamera`.

| Code | Reports |
| --- | --- |
| `lint-unknown-definition` | A payload type, declaration type or Windows setting path that isn't in the definitions. |
| `lint-unknown-key` | A setting that the definition for its payload or type doesn't have. |
| `lint-required` | A required setting that's missing. |
| `lint-type`, `lint-value`, `lint-range`, `lint-length`, `lint-pattern` | A value with the wrong type, not in the allowed list, out of range, too long or short, or not matching its pattern. |
| `lint-platform`, `lint-os-version` | A setting that isn't supported on the device's OS, or needs a newer OS version. |
| `lint-deprecated`, `lint-removed` | A setting that's deprecated or removed on the OS version it targets. |
| `lint-supervised`, `lint-enrollment`, `lint-scope`, `lint-edition` | A setting that only works on supervised devices, with a given enrollment, in a given scope or on a given Windows edition. |
| `lint-signature` | A profile whose signature is invalid or expired, or, with `raw: true`, doesn't chain to a trusted root. |

The OS, version, supervision, enrollment and edition lints check against the device the policy targets, from its `conditions` or the `--os`, `--os-version` flags of `mttx policies validate`. A lint isn't reported for a fact that the policy doesn't pin down.

### How lints show

`mttx validate` prints every lint as a warning, followed by a summary line such as `2 lints in 1 policy; approving a deployment with lints needs --force`. `mttx policies validate <file>` prints the same for one file.

`mttx deployment create` stores the lints with the deployment as warnings. `mttx deployment get <deployment>` shows them. Approving a deployment that has warnings needs `mttx deployment approve --force`, which tells Mattrax you've read them.

### Checking one file

To check a single file while you write it, run `mttx policies validate <file>`. Add `--kind` when the extension doesn't say what the file is: `profile`, `yaml_profile`, `declaration` or `certificate`. For Apple profiles, pass `--os` and `--os-version` to lint for a particular device, and `--raw` to check the signature the way `raw: true` would. The command also prints the profile's signature status, such as `signature: valid — signed by …`, `signature: untrusted` or `signature: unsigned`.

### Skipping validation

Some policies may be valid on a device even though Mattrax's checks reject them, such as a profile using a new payload. Setting `validate: false` on an Apple or Windows policy skips Mattrax's checks and lints on that file:

```yaml
policies:
  - path: policies/apple/beta-feature.mobileconfig
    validate: false
```

With `validate: false`:

- **Configuration profiles** are sent without the checks above, and without the signature lint. They aren't signed by your tenant's certificate authority either, so devices show them as unverified or refuse them.
- **YAML profiles** and **Windows policies** still have to compile, because Mattrax needs their output to deliver them. Only the lints are skipped.
- **Certificates** are sent without the PEM check.
- **Declarations** still need a `Type` and a `Payload`, and their lints are skipped.

`validate: false` has no effect on Android policies: they're always validated.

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

Lists are never merged across files, so only one file can define `policies`. The same goes for `definitions`.
