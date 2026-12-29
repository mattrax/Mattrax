---
title: "Getting started with Mattrax"
titleSuffix: "Mattrax Docs"
description: "Create a Mattrax tenant, make your first deployment, manage roles and access, set up CI with GitHub Actions and AWS, manage secrets, and connect single sign-on."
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

`mttx init` uses Mattrax Cloud unless you pass a server:

```bash
mttx init --server https://mdm.example.com
```

It then does the following:

1. Chooses how to create the tenant. With a setup secret (`--secret` or `MATTRAX_SETUP_SECRET`), it presents the secret. Otherwise it asks Mattrax Cloud Services for a creation grant, signing you in to your Mattrax account. On a server that only accepts its setup secret, it asks for the secret.
2. Asks for the tenant's name. With a setup secret, it also asks for the tenant's sign-in provider and first administrator.
3. Creates the tenant, then signs you in to it. Through Cloud Services, your Mattrax account becomes its first administrator.

On a self-hosted server only the creators in the server's `MATTRAX_TENANT_CREATORS` can create tenants: whoever holds its setup secret, any Mattrax account when it lists `services`, or the Mattrax accounts it names (`mattrax:email=…`, `mattrax:email_domain=…`, `mattrax:subject=…`). If the server refuses your Mattrax account, ask its operator to add `mattrax:email=<your email>` to `MATTRAX_TENANT_CREATORS`. Mattrax Cloud lets any Mattrax account create tenants. See [Creating tenants](./self-hosting.md#creating-tenants).

`mttx init` writes two files:

- `mattrax.yaml`, the tenant's configuration. It contains the tenant's ID, an `administrator` entry for you (your Mattrax account, or with a setup secret, the provider and email you gave), and the `definitions` source that describes the settings your policies can use. See [Definitions](./policies/index.md#definitions).
- `AGENTS.md`, instructions for coding agents that work in this repository. See [Working with agents](#working-with-agents).

If the server has [Mattrax Cloud Services](./self-hosting.md#set-up-with-mattrax-cloud-services) on, there's nothing else to set up: the tenant appears under your Mattrax account on mattrax.app, and Cloud Services can sign its Apple push certificate.

### Signing in later

The CLI keeps your Mattrax account and your sign-ins to each server. On another computer, or after signing out, sign in to your Mattrax account:

```bash
mttx auth login
```

It opens your browser and shows a code to confirm the sign-in. On a machine without a browser, it prints the URL to open elsewhere. Your Mattrax account then works for every tenant that lets Mattrax accounts in, on any server, without signing in again.

If your tenant signs in through its own identity provider, sign in to it instead:

```bash
mttx auth login --server https://mdm.example.com --tenant tnt_...
```

That sign-in works for every tenant on the server that uses the same provider, and it doesn't replace your sign-ins through other providers. `mttx auth status` shows your account, each server's sign-ins and, inside a repository, which permissions you have in the tenant. `mttx auth logout` signs out of your Mattrax account, and `mttx auth logout --server <url>` out of a server.
## Make your first deployment

Nothing reaches devices until a deployment is approved. Make the first one now so your tenant has an active configuration:

```bash
mttx validate
mttx deployment create -m "Initial deployment"
mttx deployment approve
```

- `mttx validate` checks every file and reports problems with the file and line. It also checks your roles and access rules against the permissions Mattrax knows about. Problems that would break a deployment are errors; suggestions about policy settings are warnings. See [Validity and lints](./policies/index.md#validation).
- `mttx deployment create` starts a draft, uploads only the files the server doesn't already have, then commits it as a pending deployment and prints its ID, such as `dpl_01J…`. A draft that isn't committed within 24 hours is discarded, so run the command again.
- `mttx deployment approve` shows the pending deployment, asks you to confirm and activates it. If the deployment has warnings, such as lints on a policy, approval needs `--force`.

Commit the files and push the repository to your Git host.

## Configuration basics

### The main file

`mattrax.yaml` has these sections:

```yaml
tenant:
  id: tnt_...
  name: Acme Inc.
  domain: acme.example
  max_devices: 500
  icon: !File assets/logo.png
  support:
    name: IT Help Desk
    email: it@acme.example
  providers:
    - id: entra
      saml:
        metadata_url: https://login.microsoftonline.com/<directory-id>/federationmetadata/2007-06/federationmetadata.xml?appid=<app-id>
  roles:
    helpdesk: [devices:read, devices:manage]
  access:
    - role: administrator
      provider: entra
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
| `tenant.domain` | Your email domain. Android uses it to find your server when someone enrolls with their work email. See [Android](./management/android.md#enroll-with-a-work-email). |
| `tenant.management_host` | A hostname that devices use to reach your server, such as `enterpriseenrollment.acme.example`. Must be `tenant.domain` or a subdomain of it. Leave unset to use the tenant's default management URL. See [Domains and TLS](./self-hosting.md#domains-and-tls). |
| `tenant.max_devices` | The most devices the tenant can enroll, across Apple and Android. |
| `tenant.icon` | Logo shown on the sign-in and enrollment pages: PNG, JPEG, GIF or WebP. |
| `tenant.support` | Who users should contact for help, shown on the sign-in and enrollment pages. `name` must not be empty and `email` must be an email address, unless it is a secret. |
| `tenant.apple`, `tenant.android` | Turn on enrollment for each platform. See [Apple](./management/apple.md) and [Android](./management/android.md). |
| `tenant.providers` | The identity providers people sign in through, and the token providers CI presents tokens from. See [Single sign-on](#single-sign-on) and [Continuous integration](#continuous-integration). |
| `tenant.roles` | Your own named sets of permissions. See [Roles and access](#roles-and-access). |
| `tenant.access` | Who gets which roles. See [Roles and access](#roles-and-access). |
| `policies` | The device settings to apply. See [Policies](./policies/index.md). |
| `definitions` | The sources that describe the settings policies can use, which Mattrax uses to lint them. See [Definitions](./policies/index.md#definitions). |

Mattrax rejects keys it doesn't know, so a typo is caught by `mttx validate` instead of being silently ignored.

### Domains

`tenant.domain` proves that you own a domain, with a DNS record at `_mattrax.<domain>`. It also tells Windows and Android where to find your server. `tenant.management_host` gives devices a hostname of their own. Set it to `enterpriseenrollment.<domain>` unless you have a reason not to. Changing it later is risky, because Apple devices keep the URL they enrolled with. `mttx validate` lists the DNS records to create, and `mttx domains` shows whether they're in place. See [Domains and TLS](./self-hosting.md#domains-and-tls) for the records and the proxy setup.

### Splitting configuration across files

As your configuration grows, move parts of it into other files and pull them in with `extends`:

```yaml
# mattrax.yaml
extends:
  - base.yaml

tenant:
  id: tnt_...
  name: Acme Inc.
  max_devices: 200
```

```yaml
# base.yaml
policies:
  - policies/android-baseline.yaml
```

Files are merged section by section. Two rules keep the result easy to follow:

- A key can be defined in only one file. If two files both set `tenant.name`, validation fails and shows both places. Keep everything under `tenant:` in the file that holds your tenant's identity.
- Paths in a file are relative to that file, so an extended file in another directory can reference policies next to it.

To manage a second environment, such as staging, run `mttx init --config staging.yaml`. It writes only the tenant block. Add `extends: base.yaml` yourself, and point the tenant at the same server.

### Including files

`!File` reads another file into a setting. Use it for long text, such as an identity provider's metadata, or for your logo:

```yaml
tenant:
  icon: !File assets/logo.png
  providers:
    - id: google
      saml:
        metadata: !File sso/google-metadata.xml
```

For `tenant.icon`, the file is uploaded with the deployment. Anywhere else, the file must be text and its contents replace the tag.

### Secrets

Never commit passwords or keys to the repository. Store them as secrets instead:

```bash
mttx secret create okta-client-secret
```

The CLI asks for the value without echoing it, or reads it from standard input if you pipe it in. It prints the reference to use:

```text
Created secret okta-client-secret@1
Update your configuration to reference !Secret okta-client-secret@1
```

Then reference it:

```yaml
tenant:
  providers:
    - id: okta
      oidc:
        issuer: https://acme.okta.com
        client_id: 0oa1example
        client_secret: !Secret okta-client-secret@1
```

Things to know about secrets:

- **Versions never change.** Running `mttx secret create` again with the same name adds version 2. Update the reference and deploy to start using it.
- **New deployments must use the latest version.** Validation fails if a reference points at an older version, so a rotated password can't be rolled back by accident.
- **Deleting is safe for running deployments.** `mttx secret delete <name>` stops new deployments using the secret. A deployment that already uses it keeps working, and its values are erased once nothing uses them.
- **Where secrets work.** Secrets can be used in text settings in your configuration files, such as `tenant.support.email` and a provider's `client_secret`. They can't yet be used inside policy files.

`mttx secret list` shows your secrets and their latest versions, never their values.

### Deployments

A deployment is an immutable snapshot of your configuration. It moves through a few states:

| State | Meaning |
| --- | --- |
| Pending | Created and waiting for approval. Devices don't see it. |
| Active | The configuration devices are syncing to. Only one deployment is active at a time. |
| Superseded | Was active, and a later approval replaced it. |

Approving a deployment activates it. Every activation is recorded with who approved it, so the history shows who changed what and when. The [audit log](./management/audit-log.md) keeps the same record, along with every other change, sign-in and sensitive read.

Useful commands:

| Command | Does |
| --- | --- |
| `mttx deployment list` | Lists deployments and shows which is active. |
| `mttx deployment get <deployment>` | Shows one deployment, including any warnings. |
| `mttx deployment approve [deployment]` | Approves a pending deployment and activates it. With no ID, it picks the newest pending one. |
| `mttx deployment approve <earlier-deployment>` | Rolls back: activates an earlier deployment again. |
| `mttx deployment export <deployment> <dir>` | Downloads exactly what a deployment contained. |

Some changes are risky, such as removing the access that lets someone approve. Approval shows these as warnings and needs `--force` to go ahead. Some changes can't be forced. For example, a deployment that would stop you from approving it is refused, and so is one that leaves the tenant with no administrator on the server's sign-in. If someone else's deployment became active after yours was created, approval warns that yours is based on an older configuration. Check what changed, then approve with `--force` if it's still right, or create a new deployment from the latest files.

## Roles and access

Who can do what is set in configuration, not on the server. There are two parts:

- **Roles** are named sets of permissions. Two are built in: `administrator` has every permission, and `self-enrollment` can only enroll a device as its user. You can define your own in `tenant.roles`.
- **Access entries** in `tenant.access` give a role to people or CI runs. Each entry names a provider, and can narrow the match by subject, claims, email or email domain. A person's permissions are the union of every entry that matches them.

```yaml
tenant:
  roles:
    helpdesk: [devices:read, devices:manage]
    viewer: [deployments:read, devices:read, secrets:read, apns:read]
  access:
    - role: administrator
      provider: mattrax
      subject: 4f1c…
    - role: administrator
      provider: entra
      claims:
        "http://schemas.microsoft.com/ws/2008/06/identity/claims/groups": 6f1c…-it-admins
    - role: helpdesk
      provider: entra
      email: alice@acme.example
    - role: self-enrollment
      provider: entra
```

`provider` is one of your providers' `id`s, or `mattrax`, which means Mattrax accounts (available when the server has Cloud Services on). Every entry must narrow by at least one of `subject`, `claims`, `email` or `email_domain`; Mattrax refuses a broad entry because it would match everyone the provider signs in.

These permissions can be granted:

| Permission | Covers |
| --- | --- |
| `deployments:read` | List and get deployments, export configuration, download files. |
| `deployments:write` | Create deployments, upload files. |
| `deployments:approve` | Approve a deployment, which activates it. Approving an earlier one is a rollback. |
| `secrets:read` | List secret names and versions. |
| `secrets:write` | Put and delete secrets. |
| `devices:read` | List and get devices and device actions. |
| `devices:manage` | Device actions, deleting devices, enrolling shared devices. |
| `devices:self-enroll` | Enroll a device as its user. |
| `apns:read` | Read the APNs certificate state. |
| `apns:write` | Create and import APNs requests. |
| `audit:read` | List and get audit events, and follow the live stream. See the [audit log](./management/audit-log.md). |
| `tenants:write` | Delete and restore the tenant. |
| `billing:manage` | Manage the tenant's Mattrax Cloud billing on mattrax.app. The server never checks it; it reports it when Cloud Services asks. |

Some rules keep access safe:

- Every tenant keeps at least one `administrator` entry on the server's sign-in. An outage of an identity provider can't lock you out.
- Activation is refused if it would take away your own permission to approve.
- A person whose only permission is `devices:self-enroll` is a user, not an administrator. They can enroll their own devices and nothing else.

To give someone access, add an entry and deploy. To remove someone, delete their entry and deploy. Their access ends when the deployment is approved.

## Continuous integration

Keep the repository on GitHub, or another Git host, so changes go through pull requests. CI can then check every change and create a deployment when a change is merged. An administrator still approves each deployment, and CI can't approve.

CI signs in with a short-lived OIDC token from its provider, so you don't store any Mattrax credentials in CI. You tell Mattrax which token issuer to trust, and which runs may act for the tenant:

- A **token provider** is a `providers` entry with `oidc` and no `client_id`. Token providers can't be used to sign in, only to present bearer tokens.
- An access entry with `provider:` set to that provider gives the run a role. Tokens are checked on every request.
- Set `subject` on every token-provider entry. It's the exact `sub` of the token, so a token from any other repository or role doesn't match.

### GitHub Actions

GitHub's token subject names the repository and the branch or tag that ran. Create a role for CI that can create deployments and list secrets, which is what `mttx deployment create` needs. Add it to your configuration and deploy:

```yaml
tenant:
  providers:
    - id: github
      oidc:
        issuer: https://token.actions.githubusercontent.com
  roles:
    ci: [deployments:write, secrets:read]
  access:
    - role: ci
      provider: github
      subject: repo:acme/acme-mdm:ref:refs/heads/main
```

Mattrax reads this from the active deployment, so deploy and approve this change by hand before CI can use it.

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

`id-token: write` lets the job request the OIDC token. `mttx` detects GitHub Actions and requests the token itself, so no other setup is needed. In CI, `mttx validate` checks your files, including roles and access. It fetches definition sources the first time, so CI needs network access, or a cache, unless you pass `--offline`. `mttx deployment create` checks the rest against the server before it uploads anything.

### AWS

AWS can issue an outbound OIDC token for an IAM role. Enable it once per account:

```bash
aws iam enable-outbound-web-identity-federation
```

Then trust the account's issuer, which AWS shows in its token, and the role:

```yaml
tenant:
  providers:
    - id: aws
      oidc:
        issuer: https://<id>.tokens.sts.global.api.aws
  roles:
    ci: [deployments:write, secrets:read]
  access:
    - role: ci
      provider: aws
      subject: arn:aws:iam::123456789012:role/deploy
```

Mattrax accepts a token whose audience is your server's URL. Pass the token to `mttx` in `MTTX_OIDC_TOKEN`, from whatever job runs it:

```bash
MTTX_OIDC_TOKEN=$(aws sts get-web-identity-token --audience https://mdm.example.com \
  --signing-algorithm ES384 --query WebIdentityToken --output text) \
  mttx deployment create -m "Deploy from AWS"
```

Other CI systems work the same way. Add a token provider for their issuer, pin `subject` to the exact identity you trust, and pass their token in `MTTX_OIDC_TOKEN`.

### Working with agents

`mttx init` writes an `AGENTS.md` file to your repository. Coding agents such as Claude Code, Codex and Cursor read it automatically. It explains how the configuration is laid out, which commands to use and the rules to follow:

- Run `mttx validate` after every change.
- Never put secret values in the repository.
- Create deployments, but never approve them. To roll back, approve an earlier one only when asked.
- Never run device actions, such as a wipe, unless asked.

Agents use the same `mttx` commands you do, so they can check their own work. An agent with `audit:read` can also check why a device is in its current state with `mttx audit list` and `mttx audit tail`. Approval stays with you. Edit `AGENTS.md` to add your organisation's own conventions.

## Single sign-on

You can connect your identity provider, such as Microsoft Entra ID, Google Workspace or Okta, so people sign in with their work account. Mattrax supports SAML 2.0 and OpenID Connect (OIDC).

Each provider is listed in `tenant.providers` and gives people a sign-in option. Once a provider is declared, it's used like this:

- **Sign-in.** People sign in at your tenant's start URL, `<server>/login/<tenant>`, and pick a provider. Mattrax then decides their permissions from `tenant.access`. A person who matches no entry is told they have no access to the tenant.
- **Sessions.** A session belongs to the server, not to one tenant. A person who signs in through a provider can use every tenant on the server that trusts the same provider.
- **Lifetimes.** OIDC sessions are rechecked with the provider every 5 minutes, so removing someone in your identity provider takes effect quickly. SAML sessions last as long as the provider's `max_session_age`, which defaults to 12 hours. When one ends, the web dashboard and `mttx` sign the person in again. Silently, if the identity provider still has them signed in.

### One app per server

Register one application per Mattrax server in your identity provider, not one per tenant. Every tenant on that server that uses the provider declares the same app. Two tenants on the same server that use Entra or Google share a sign-in with the same app.

### URLs for your identity provider

`<server>` is your server's public URL and `<tenant>` is your tenant ID.

| Setting in your identity provider | Value |
| --- | --- |
| SAML entity ID (identifier) | `<server>/auth/sso/metadata` |
| SAML reply URL (ACS URL) | `<server>/auth/sso/acs` |
| OIDC redirect URI | `<server>/auth/sso/callback` |
| Sign-on URL, or app tile link | `<server>/login/<tenant>` |

Mattrax starts every sign-in from the start URL. An app that only has the sign-on URL can't start an unsolicited sign-in, so people always begin from the start URL or a link to it.

### What Mattrax reads from a sign-in

- **Subject.** For OIDC, the `sub` claim. For SAML, the NameID. A SAML assertion with a `transient` NameID is refused, because its subject changes on every sign-in.
- **Email.** Only verified email counts. For OIDC, that's `email` when `email_verified` is true. For SAML, the `email` attribute, then the standard `emailaddress` claim, then the NameID when its format is `emailAddress`.
- **Claims.** Every other attribute or claim is kept as it arrives, so access entries can match on groups or any custom claim.

Access entries match against these, so a group in Entra or a custom claim in Okta works without extra mapping.

### Entra ID (SAML)

1. In the Entra admin center, go to **Enterprise applications**, choose **New application**, then **Create your own application**. Choose the option to integrate an application not in the gallery.
2. Under **Single sign-on**, choose **SAML**. Set **Identifier (Entity ID)**, **Reply URL** and **Sign on URL** from the table above.
3. Under **Attributes & Claims**, keep the default `emailaddress` claim, which Mattrax reads. To match on groups, add a group claim.
4. Copy the **App Federation Metadata Url**.
5. Assign the users and groups who should be able to sign in.

Then declare the provider. The `id` is what your access entries refer to:

```yaml
tenant:
  providers:
    - id: entra
      name: Acme (Entra ID)
      saml:
        metadata_url: https://login.microsoftonline.com/<directory-id>/federationmetadata/2007-06/federationmetadata.xml?appid=<app-id>
  roles:
    helpdesk: [devices:read, devices:manage]
  access:
    - role: administrator
      provider: entra
      claims:
        "http://schemas.microsoft.com/ws/2008/06/identity/claims/groups": 6f1c…-it-admins
    - role: helpdesk
      provider: entra
      email: alice@acme.example
```

Entra sends groups under the full claim URI, `http://schemas.microsoft.com/ws/2008/06/identity/claims/groups`. Use that name in access entries, as above.

With `metadata_url`, Mattrax refetches the metadata when Entra rotates its certificates, so nothing needs changing.

### Google Workspace (SAML)

1. In the Google Admin console, go to **Apps** > **Web and mobile apps** > **Add app** > **Add custom SAML app**.
2. Download the **IdP metadata** file and save it in your repository, for example `sso/google-metadata.xml`.
3. Set **ACS URL** and **Entity ID** from the table above, and the **Start URL** to the sign-on URL. Leave **Name ID format** as `EMAIL`.
4. Under **Attribute mapping**, map **Primary email** to `email`.
5. Turn the app on for the organisational units that should use it.

```yaml
tenant:
  providers:
    - id: google
      name: Acme (Google Workspace)
      saml:
        metadata: !File sso/google-metadata.xml
  access:
    - role: administrator
      provider: google
      email: jane@acme.example
```

Google's metadata has a certificate that lasts five years. Inline metadata identifies the provider by its certificates, so when Google rotates them, edit the file, deploy, and approve. People sign in again through the new certificates. The metadata must contain exactly one identity provider. A file that lists several is refused.

### Okta (OIDC)

Register Mattrax as a web application with your provider, using the OIDC redirect URI from the table above. Store the client secret as a secret, as shown in [Secrets](#secrets):

```yaml
tenant:
  providers:
    - id: okta
      name: Acme (Okta)
      oidc:
        issuer: https://acme.okta.com
        client_id: 0oa1example
        client_secret: !Secret okta-client-secret@1
        authorization_params: {}
      max_session_age: 12h
  access:
    - role: administrator
      provider: okta
      claims:
        groups: it-admins
```

Mattrax always requests `openid`, `email` and `profile`, and `offline_access` only when the provider lists it in `scopes_supported`. OIDC providers must issue refresh tokens, or the sign-in is refused, because Mattrax rechecks the session's claims with the provider every 5 minutes. Google only issues a refresh token when it shows the consent screen, so set `authorization_params` to `access_type=offline` and `prompt=consent`. `authorization_params` can't change the scopes or the sign-in checks.

### Mattrax SSO

Mattrax SSO is the built-in provider of Mattrax Cloud. It signs in any Mattrax account. Self-hosted servers can use it too when [Mattrax Cloud Services](./self-hosting.md#set-up-with-mattrax-cloud-services) is on. Mattrax SSO has no tenant provider entry. Use `provider: mattrax` in access entries, and narrow each one like any other entry, for example by `subject` (the Mattrax account ID), `email` or `email_domain`:

```yaml
tenant:
  access:
    - role: administrator
      provider: mattrax
      subject: <account id>
    - role: viewer
      provider: mattrax
      email_domain: acme.example
```

A Mattrax account's claims are `sub`, `email`, `email_verified` and `name`.

When Cloud Services asks, the server reports what its `mattrax` entries grant, so mattrax.app shows each account the tenants it has access to. Cloud Services never decides access: the server checks every request against the tenant's access.

## Getting help

- Run `mttx validate` to check your configuration before deploying.
- Run `mttx auth status` to see which identity you're signed in as and what you can do in the tenant.
- See the [self-hosting guide](./self-hosting.md) for running your own server, and [pricing](./pricing.md) for Mattrax Cloud plans.