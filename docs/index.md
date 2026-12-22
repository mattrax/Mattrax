---
# Search title; the page heading below is what readers see.
title: "Open-source MDM documentation"
titleSuffix: "Mattrax Docs"
description: "Documentation for Mattrax, the open-source MDM: managing Apple and Android devices, configuration as code in Git and self-hosting the server."
---

# Documentation

Mattrax is an open-source device management (MDM) system. It manages iPhone, iPad, Mac and Android devices using each platform's own management protocol, and Windows support is on the way.

Instead of clicking through a console, you describe how your devices should be set up in files kept in a Git repository. Changes are reviewed like code, deployed as a versioned snapshot and approved by a person before they reach any device. Rolling back means redeploying an earlier version.

## How it works

1. **Write configuration.** A `mattrax.yaml` file lists your organisation's settings, the administrators who can manage it and the policies to apply. Policies are separate files, such as an Apple `.mobileconfig` or an Android policy in YAML.
2. **Validate it.** `mttx validate` checks the files on your computer or in CI and points at the exact line of any mistake.
3. **Create a deployment.** `mttx deployment create` uploads an immutable snapshot of the configuration, waiting for approval.
4. **Approve it.** An administrator runs `mttx deployment approve`. The deployment becomes active and devices are told to check in.
5. **Devices sync.** Each device picks up the policies that apply to it and reports back what it applied.

You do all of this with the `mttx` command-line tool. Coding agents can use the same tool and files, so an agent can draft a change and check it, but only a person can approve it.

## Ways to run Mattrax

| | Mattrax Cloud | Self-hosted |
| --- | --- | --- |
| Who runs the server | We do | You do, from one Docker image |
| Apple push certificate signing and email | Included | Use [Mattrax Services](./self-hosting.md#set-up-with-mattrax-services) or bring your own |
| Cost | First 5 devices free | Free, plus optional Services |

Both run the same software with the same features. See [Pricing](./pricing.md) and [Self-hosting](./self-hosting.md).

## Platform support

| Platform | Status | Details |
| --- | --- | --- |
| iPhone, iPad and Mac | Supported | [Apple](./management/apple.md) |
| Android 11 and newer | Supported | [Android](./management/android.md) |
| Windows | Coming soon | [Windows](./management/windows.md) |

## Key terms

- **Tenant**: your organisation in Mattrax. One tenant has one configuration repository, its own devices and its own deployments.
- **Account**: an administrator who can manage the tenant. Accounts are listed in configuration by email.
- **User**: a person in your organisation whose devices are managed. Users can sign in to enroll a device but can't administer the tenant.
- **Policy**: a file of device settings, such as a passcode rule or a Wi-Fi network.
- **Deployment**: a versioned, unchangeable snapshot of your configuration. A deployment is created, approved and then rolled out.
- **Secret**: a sensitive value, such as a password, stored encrypted on the server and referenced from configuration by name and version.

## Where to start

- New to Mattrax? Follow the [Guide](./guide.md) to create a tenant and make your first deployment.
- Managing a fleet? Read the platform page for [Apple](./management/apple.md) or [Android](./management/android.md), then [Policies](./policies/index.md).
- Running your own server? Start with [Self-hosting](./self-hosting.md).

:::info
Mattrax has no web admin console yet. The web pages on the server handle signing in and approving device enrollment, and everything else is done with `mttx`.
:::