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

1. **Write configuration.** A `mattrax.yaml` file lists your organisation's settings, the roles and access that decide who can manage it and how people and CI sign in, and the policies to apply. Policies are separate files, such as an Apple `.mobileconfig` or an Android policy in YAML.
2. **Validate it.** `mttx validate` checks the files on your computer or in CI and points at the exact line of any mistake.
3. **Create a deployment.** `mttx deployment create` uploads an immutable snapshot of the configuration, sending only the files the server doesn't already have, and leaves it waiting for approval.
4. **Approve it.** An administrator runs `mttx deployment approve`. The deployment becomes active and devices are told to check in.
5. **Devices sync.** Each device picks up the policies that apply to it and reports back what it applied.

You do all of this with the `mttx` command-line tool. Coding agents can use the same tool and files, so an agent can draft a change and check it, but only a person can approve it.

## Ways to run Mattrax

| | Mattrax Cloud | Self-hosted |
| --- | --- | --- |
| Who runs the server | We do | You do, from one Docker image |
| Apple push certificate signing | Included | Use [Mattrax Cloud Services](./self-hosting.md#set-up-with-mattrax-cloud-services) or bring your own |
| Cost | First 5 devices per tenant free | Free, plus optional Mattrax Cloud Services |

Both run the same software with the same features. See [Pricing](./pricing.md) and [Self-hosting](./self-hosting.md).

## Platform support

| Platform | Status | Details |
| --- | --- | --- |
| iPhone, iPad and Mac | Supported | [Apple](./management/apple.md) |
| Android 11 and newer | Supported | [Android](./management/android.md) |
| Windows | Coming soon | [Windows](./management/windows.md) |

## Key terms

- **Tenant**: your organisation in Mattrax. One tenant has one configuration repository, its own devices and its own deployments.
- **Administrator**: a person whose permissions in the tenant include anything besides enrolling their own devices. Roles and access entries in configuration decide who is an administrator.
- **User**: a person whose only permission is enrolling their own devices. Users can enroll a device but can't administer the tenant.
- **Provider**: an identity provider, over SAML or OIDC, that people sign in through. Token providers let CI present its own tokens.
- **Role**: a named set of permissions. Mattrax has built-in `administrator` and `self-enrollment` roles, and you can define your own.
- **Policy**: a file of device settings, such as a passcode rule or a Wi-Fi network.
- **Deployment**: an unchangeable snapshot of your configuration, identified by an ID such as `dpl_01J…`. A deployment is created, approved and then rolled out.
- **Secret**: a sensitive value, such as a password, stored encrypted on the server and referenced from configuration by name and version.

## Where to start

- New to Mattrax? Follow the [Guide](./guide.md) to create a tenant and make your first deployment.
- Managing a fleet? Read the platform page for [Apple](./management/apple.md) or [Android](./management/android.md), then [Policies](./policies/index.md). To see who changed what, read the [Audit log](./management/audit-log.md).
- Running your own server? Start with [Self-hosting](./self-hosting.md).

:::info
The web UI covers sign-in, confirming device enrollment, creating and switching tenants, and each tenant's overview. Devices, deployments and policies are managed with `mttx`.
:::