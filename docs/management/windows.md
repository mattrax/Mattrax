---
title: "Manage Windows devices"
titleSuffix: "Mattrax Docs"
description: "Windows device management in Mattrax is coming soon, using the built-in Windows management protocol with no extra agent. Write and validate Windows policies today."
---

# Windows

:::warning Coming soon
Mattrax can't manage Windows devices yet. Mattrax can't enroll Windows devices or deliver policies to them. We're building support for Windows using its built-in management protocol, so devices won't need an extra agent to enroll.
:::

You can already write Windows policies. Mattrax validates and lints them, and stores them with each deployment, so they're ready when delivery arrives.

## Writing policies

A Windows policy is a YAML file whose name ends in `.windows.yaml`. List it in `mattrax.yaml` like any other [policy](../policies/index.md):

```yaml
# mattrax.yaml
policies:
  - policies/windows/device-lock.windows.yaml
```

```yaml
# policies/windows/device-lock.windows.yaml
scope: device
settings:
  Policy/Config/DeviceLock/MinDevicePasswordLength: 8
  Policy/Config/Camera/AllowCamera: 0
```

| Field | What it does |
| --- | --- |
| `scope` | `device` (the default) or `user`. Decides whether the settings apply to the device or to each user on it. |
| `settings` | Required. A map of settings, keyed by their path in the [configuration service provider (CSP)](https://learn.microsoft.com/windows/client-management/mdm/configuration-service-provider-reference) reference. |
| `declared` | Optional. Sends the settings as a declared configuration instead of individual commands. See [Declared configuration](#declared-configuration). |

### Setting paths

Each key in `settings` is a CSP path, without the `./Device/Vendor/MSFT` or `./User/Vendor/MSFT` part. Mattrax adds that for you based on `scope`. A setting named `Policy/Config/DeviceLock/MinDevicePasswordLength` with `scope: device` is written to `./Device/Vendor/MSFT/Policy/Config/DeviceLock/MinDevicePasswordLength`. With `scope: user`, the same path is written under `./User/Vendor/MSFT/`.

Mattrax takes the name and type of each setting from the [definitions](../policies/index.md#definitions) your configuration lists. A setting that the definitions don't know is a `lint-unknown-definition` lint, with the closest known path as the suggested rename.

### Values

Mattrax works out each value's format from its YAML type unless the definitions give the setting one:

| YAML | Format |
| --- | --- |
| `true` or `false` | Boolean |
| A whole number, such as `8` | Integer |
| A decimal, such as `1.5` | Float |
| Text, such as `"Acme"` | String |
| Text tagged `!b64`, such as `!b64 aGVsbG8=` | Base64 binary |
| Text tagged `!xml` | XML |

A string can also hold a number or boolean when the definitions say the setting takes one, such as `"8"` for an integer setting. Lists and objects aren't values: write them as `!xml` text. A null value is an error.

### Declared configuration

Some settings are sent as a declared configuration, which Windows applies from a single document. Add `declared` with the scenario name to send every setting in the policy that way:

```yaml
declared:
  scenario: MSFTVPN
settings:
  Policy/Config/DeviceLock/MinDevicePasswordLength: 8
```

A policy with `declared` has no individual commands; its settings go into the declared document, grouped by CSP.

### What Mattrax checks

`mttx validate` checks every Windows policy, and `mttx policies validate <file>` checks one file. A policy is invalid when:

- it has a top-level key other than `scope`, `settings` or `declared`;
- it has no `settings`, or `scope` isn't `device` or `user`;
- a value doesn't fit its format, or is a list or object;
- `declared` doesn't have a `scenario`.

Settings are then linted against the definitions, as described in [Lints](../policies/index.md#lints). Windows policies can't use `kind`, `raw` or `conditions` yet.

Set `validate: false` on the entry to skip the lints for that file. See [Skipping validation](../policies/index.md#skipping-validation).

To get your existing Windows policies into this format, export them from your current MDM and give a coding agent the same kind of instructions as in [Migrating Android policies](./android.md#migrating-from-another-mdm). Review the result before you deploy.

## Get notified

To follow progress or tell us what you need, watch the [GitHub repository](https://github.com/mattrax/Mattrax) or email [hello@mattrax.app](mailto:hello@mattrax.app).

In the meantime, you can manage [Apple](./apple.md) and [Android](./android.md) devices.
