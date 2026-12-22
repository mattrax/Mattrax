---
title: "Getting started with Mattrax"
titleSuffix: "Mattrax Docs"
description: "Create a Mattrax tenant, make your first deployment, set up GitHub, manage secrets and administrators, and connect single sign-on."
---

# Guide

This guide takes you from nothing to a tenant you manage from a Git repository. It assumes you're comfortable with a terminal and Git. You don't need to know Rust or anything about how Mattrax is built.

## Install the CLI

`mttx` is the command-line tool for Mattrax. Download the archive for your computer from the [latest GitHub release](https://github.com/mattrax/Mattrax/releases/latest). Archives are named `mttx-<version>-<target>`:

| Computer | Target |
| --- | --- |
| Mac with Apple silicon | `aarch64-apple-darwin` |
| Intel Mac | `x86_64-apple-darwin` |
| Linux | `x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu` |
| Windows | `x86_64-pc-windows-msvc` |

Extract it, put `mttx` somewhere on your `PATH`, and check it works:

```bash
mttx --version
```

## Create a tenant

A tenant is your organisation in Mattrax. Create one from an empty directory that will become your configuration repository:

```bash
mkdir acme-mdm && cd acme-mdm
git init
mttx init
```

`mttx init` asks for a server URL:

- **Mattrax Cloud:** leave it empty. Your browser opens so you can sign in or create an account, then you name the tenant.
- **Self-hosted:** enter your server's URL, such as `https://mdm.example.com`. Creating a tenant on a self-hosted server needs the server's admin token. Set `MATTRAX_ADMIN_TOKEN` before running the command, or paste it when asked. You then give the owner's email and the tenant's name, and the CLI signs you in as the owner straight away.

It then writes two files:

- `mattrax.yaml`, the tenant's configuration. It already contains the tenant's ID and lists you as an administrator.
- `AGENTS.md`, instructions for coding agents that work in this repository. See [Working with agents](#working-with-agents).

On a self-hosted server, `mttx init` also offers to link the tenant to [Mattrax Services](./self-hosting.md#set-up-with-mattrax-services). You need Services, or your own Apple vendor certificate, to manage Apple devices. You can skip this now and run `mttx services link` later.

### Signing in later

The CLI remembers your sign-in. On another computer, or after it expires, run this from the repository:

```bash
mttx auth login
```

It uses the server in `mattrax.yaml` and opens your browser. On a machine without a browser, add `--device` to get a code to enter on another device. `mttx auth status` shows who you're signed in as and which tenants you can reach.

## Make your first deployment

Nothing reaches devices until a deployment is approved. Make the first one now so your tenant has an active configuration:

```bash
mttx validate
mttx deployment create -m "Initial deployment"
mttx deployment approve
```

- `mttx validate` checks every file and reports problems with the file and line.
- `mttx deployment create` uploads a snapshot and prints its version, such as `v1 (pending approval)`.
- `mttx deployment approve` shows the pending deployment, asks you to confirm and makes it active.

Commit the files and push the repository to your Git host.

## Configuration basics

### The main file

`mattrax.yaml` has three sections:

```yaml
tenant:
  id: tnt_...
  name: Acme Inc.
  domain: acme.example
  icon: !File assets/logo.png
  support:
    name: IT Help Desk
    email: it@acme.example

accounts:
  - name: Jane Admin
    email: jane@acme.example

policies:
  - policies/android-baseline.yaml
  - policies/apple/wifi.mobileconfig
```

| Key | What it is |
| --- | --- |
| `tenant.id` | Links the repository to your tenant. Written by `mttx init`; don't change it. |
| `tenant.server` | Your server's URL. Only present when self-hosting. |
| `tenant.name` | Your organisation's name, shown to users. |
| `tenant.domain` | Your email domain. Android uses it to find your server when someone enrolls with their work email. |
| `tenant.icon` | Your logo. |
| `tenant.support` | Who users should contact for help. |
| `tenant.apple`, `tenant.android` | Turn on enrollment for each platform. See [Apple](./management/apple.md) and [Android](./management/android.md). |
| `tenant.sso` | Identity providers for single sign-on. See [Single sign-on](#single-sign-on). |
| `tenant.ci` | Which CI pipelines may act for the tenant. See [Set up GitHub](#set-up-github). |
| `accounts` | The administrators. See [Manage administrators](#manage-administrators). |
| `policies` | The device settings to apply. See [Policies](./policies/index.md). |

Mattrax rejects keys it doesn't know, so a typo is caught by `mttx validate` instead of being silently ignored.

### Splitting configuration across files

As your configuration grows, move parts of it into other files and pull them in with `extends`:

```yaml
# mattrax.yaml
extends:
  - sso.yaml
  - apple.yaml

tenant:
  id: tnt_...
  name: Acme Inc.
```

```yaml
# apple.yaml
tenant:
  apple:
    enrollment:
      max_devices: 200
```

Files are merged section by section. Two rules keep the result easy to follow:

- A setting can only be defined in one file. If two files both set `tenant.name`, validation fails and shows both places.
- Lists are never combined. Keep each list, such as `policies` or `accounts`, in a single file.

Paths in a file are relative to that file, so an extended file in another directory can reference policies next to it.

### Including files

`!File` reads another file into a setting. Use it for long text, such as an identity provider's certificate, or for your logo:

```yaml
tenant:
  icon: !File assets/logo.png
  sso:
    providers:
      - id: entra
        protocol: saml
        saml:
          metadata: !File sso/entra-metadata.xml
```

For `tenant.icon`, the file is uploaded with the deployment. Anywhere else, the file must be text and its contents replace the tag.

### Secrets

Never commit passwords or keys to the repository. Store them as secrets instead:

```bash
mttx secret create apple-enrollment-code
```

The CLI asks for the value without echoing it, or reads it from standard input if you pipe it in. It prints the reference to use:

```text
Created secret apple-enrollment-code@1
Update your configuration to reference !Secret apple-enrollment-code@1
```

Then reference it:

```yaml
tenant:
  apple:
    enrollment:
      code: !Secret apple-enrollment-code@1
```

Things to know about secrets:

- **Versions never change.** Running `mttx secret create` again with the same name adds version 2. Update the reference and deploy to start using it.
- **New deployments must use the latest version.** Validation fails if a reference points at an older version, so a rotated password can't be rolled back by accident.
- **Deleting is safe for running deployments.** `mttx secret delete <name>` stops new deployments using the secret. A deployment that already uses it keeps working, and old versions are removed once nothing uses them.
- **Where secrets work.** Secrets can be used in text settings in your configuration files, such as `tenant.support.email`, `tenant.apple.enrollment.code` and SSO settings. They can't yet be used inside policy files, and account emails can't be secrets.

`mttx secret list` shows your secrets and their latest versions, never their values.

### Deployments

A deployment moves through a few states:

| State | Meaning |
| --- | --- |
| Pending | Created and waiting for approval. Devices don't see it. |
| Approved | Approved by an administrator. Approving a deployment also makes it active. |
| Active | The configuration devices are syncing to. Only one deployment is active at a time. An older approved deployment can be made active again. |

Useful commands:

| Command | Does |
| --- | --- |
| `mttx deployment list` | Lists deployments and shows which is active. |
| `mttx deployment get <version>` | Shows one deployment, including any warnings. |
| `mttx deployment approve [version]` | Approves a pending deployment and makes it active. With no version, it picks the newest pending one. |
| `mttx deployment promote <version>` | Makes an earlier approved deployment active again. This is how you roll back. |
| `mttx deployment export <version> <dir>` | Downloads exactly what a deployment contained. |

If someone else's deployment became active after yours was created, approval warns that yours is based on an older configuration. Check what changed, then approve with `--force` if it's still right, or create a new deployment from the latest files.

## Manage administrators

Administrators are listed under `accounts`:

```yaml
accounts:
  - name: Jane Admin
    email: jane@acme.example
  - email: sam@acme.example
```

To give someone access, add their email and deploy. Once the deployment is approved they can sign in with:

- a sign-in code sent to their email;
- a passkey, which they can add after signing in by email; or
- your identity provider, if you set up [single sign-on](#single-sign-on).

To remove someone, delete their entry and deploy. The deployment gets an `accounts-removed` warning, so approve it with `--force`. They lose access when that deployment becomes active. A configuration must list at least one account.

Every administrator can approve deployments, including ones that remove other administrators. You can't approve or promote a deployment that removes your own account, so you can't lock yourself out by mistake. To leave a tenant, ask another administrator to approve the deployment that removes you.

## Set up GitHub

Keep the repository on GitHub so changes go through pull requests. GitHub Actions can then check every pull request and create a deployment when a change is merged. An administrator still approves each deployment.

### Allow your repository

GitHub Actions signs in to Mattrax with a short-lived GitHub OIDC token, so you don't store any Mattrax credentials in GitHub. Tell Mattrax which repository to trust:

```yaml
tenant:
  ci:
    github:
      - repository: acme/acme-mdm
        ref: refs/heads/main      # optional: only this branch
        # environment: production # optional: only this GitHub environment
```

Mattrax reads this from the active deployment, so deploy and approve this change by hand before CI can use it.

By default a matching workflow can only create deployments: it gets the `deployments:write` and `secrets:read` scopes that `mttx deployment create` needs. An administrator then approves each deployment with their own account. To let a workflow do more, list the scopes it needs:

```yaml
tenant:
  ci:
    github:
      - repository: acme/acme-mdm
        ref: refs/heads/main
        scopes: [deployments:write, secrets:read, devices:read]
```

`scopes` replaces the defaults, so keep `deployments:write` and `secrets:read` if the workflow creates deployments. A workflow can be given `tenants:read`, `deployments:read`, `deployments:write`, `secrets:read`, `secrets:write`, `devices:read`, `devices:manage`, `enrollments:create`, `apns:read` and `apns:write`. `deployments:approve`, `deployments:promote` and `tenants:write` can never be given to a workflow.

A workflow can't create a deployment that would stop it from creating deployments, such as one that removes or narrows its own rule. A deployment that changes `tenant.ci` gets a `ci-changed` warning.

### Add a workflow

Save this as `.github/workflows/mattrax.yaml`:

```yaml
name: Mattrax

on:
  pull_request:
  push:
    branches: [main]

permissions:
  contents: read
  id-token: write

jobs:
  mattrax:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install mttx
        env:
          GH_TOKEN: ${{ github.token }}
        run: |
          gh release download --repo mattrax/Mattrax \
            --pattern 'mttx-*-x86_64-unknown-linux-gnu.tar.gz' --output mttx.tar.gz
          tar -xzf mttx.tar.gz
          sudo mv mttx /usr/local/bin/

      - name: Validate
        run: mttx validate

      - name: Create deployment
        if: github.event_name == 'push'
        run: mttx deployment create -m "${{ github.event.head_commit.message }}"
```

`id-token: write` lets the job request the OIDC token, and `mttx deployment create` finds it automatically. In CI, `mttx validate` checks your files but skips the server checks that secret references exist. `mttx deployment create` runs those checks before it uploads anything.

### Working with agents

`mttx init` writes an `AGENTS.md` file to your repository. Coding agents such as Claude Code, Codex and Cursor read it automatically. It explains how the configuration is laid out, which commands to use and the rules to follow:

- Run `mttx validate` after every change.
- Never put secret values in the repository.
- Create deployments, but never approve or promote them.
- Never run device actions, such as a wipe, unless asked.

Agents use the same `mttx` commands you do, so they can check their own work. Approval stays with you. Edit `AGENTS.md` to add your organisation's own conventions.

## Single sign-on

You can connect your identity provider, such as Microsoft Entra ID, Google Workspace or Okta, so people sign in with their work account. Mattrax supports SAML 2.0 and OpenID Connect (OIDC).

One provider serves both kinds of people:

- **Administrators.** If the email the provider returns is in `accounts`, the person signs in as an administrator.
- **Users.** Anyone else your provider signs in is treated as a user. Users can approve enrollment of their own devices but can't administer the tenant.

Use `allowed_domains` to limit which email domains a provider can sign in. When it's empty, the provider can sign in any email address.

The sign-in page offers a provider to anyone who enters an email address from one of its `allowed_domains`. A provider without `allowed_domains` isn't offered there; people start it from `<server>/auth/sso/<tenant>~<id>/start` instead.

### URLs for your identity provider

Each provider has its own URLs on your Mattrax server. `<server>` is your server's public URL, `<tenant>` is your tenant ID and `<id>` is the provider's `id` in configuration.

| Setting in your identity provider | Value |
| --- | --- |
| SAML entity ID (identifier) | `<server>/auth/sso/<tenant>~<id>` |
| SAML reply URL (ACS URL) | `<server>/auth/sso/<tenant>~<id>/acs` |
| OIDC redirect URI | `<server>/auth/sso/<tenant>~<id>/callback` |

### Microsoft Entra ID (SAML)

1. In the Entra admin center, go to **Enterprise applications**, choose **New application**, then **Create your own application**. Choose the option to integrate an application not in the gallery.
2. Under **Single sign-on**, choose **SAML**. Set **Identifier** and **Reply URL** from the table above.
3. Under **Attributes & Claims**, add a claim named `email` with the source attribute `user.mail`.
4. Copy the **App Federation Metadata Url**.
5. Assign the users and groups who should be able to sign in.

Then add the provider to configuration:

```yaml
tenant:
  sso:
    providers:
      - id: entra
        name: Microsoft
        protocol: saml
        allowed_domains: [acme.example]
        saml:
          metadata_url: https://login.microsoftonline.com/<directory-id>/federationmetadata/2007-06/federationmetadata.xml?appid=<app-id>
```

### Google Workspace (SAML)

1. In the Google Admin console, go to **Apps** > **Web and mobile apps** > **Add app** > **Add custom SAML app**.
2. Download the **IdP metadata** file and save it in your repository, for example `sso/google-metadata.xml`.
3. Set **ACS URL** and **Entity ID** from the table above. Leave **Name ID format** as `EMAIL`.
4. Under **Attribute mapping**, map **Primary email** to `email`.
5. Turn the app on for the organisational units that should use it.

```yaml
tenant:
  sso:
    providers:
      - id: google
        name: Google
        protocol: saml
        allowed_domains: [acme.example]
        saml:
          metadata: !File sso/google-metadata.xml
```

### Other SAML providers

If your provider doesn't publish metadata, give its details directly:

```yaml
saml:
  issuer: https://idp.example.com/entity
  sso_url: https://idp.example.com/sso
  certificate: !File sso/idp-signing.pem
  email_attribute: email   # default
  name_attribute: displayName
```

### OpenID Connect

Register Mattrax as a web application with your provider, using the OIDC redirect URI from the table above. Store the client secret as a secret:

```bash
mttx secret create okta-client-secret
```

```yaml
tenant:
  sso:
    providers:
      - id: okta
        name: Okta
        protocol: oidc
        allowed_domains: [acme.example]
        oidc:
          issuer: https://acme.okta.com
          client_id: 0oa1example
          client_secret: !Secret okta-client-secret@1
```

Mattrax requests the `openid`, `email` and `profile` scopes unless you set `scopes`, and reads the email from the `email` claim unless you set `email_claim`.

After you approve the deployment, the sign-in page offers the provider to anyone who enters an email address from an allowed domain.

:::info
A sign-in through your tenant's provider is only trusted for your tenant. To add a passkey, or to list, create or restore tenants, sign in with an email code or a passkey instead.
:::