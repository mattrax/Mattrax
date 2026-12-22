# Mattrax

Mattrax is an open-source device management system for Windows, Apple and Android. It manages devices through each platform's native management protocol.

## Goals

- **Easy to self-host.** Few dependencies, cheap to run, simple to upgrade.
- **Configuration as code.** A fleet's desired state lives in files in a Git repository. Changes are reviewed like any other code change.
- **Agent-first.** Agents can make changes, check their own work and debug problems using the same tools as humans.
- **Humans stay in control.** Every change is tracked, reviewed before it reaches devices and easy to roll back. Show the impact of a change and flag likely mistakes before they cause harm.
- **Clear device state.** It is easy to see what a device should have, what it actually has and why the two differ.
- **Validate before deploying.** Tooling catches invalid or risky configuration early, so agents and humans get fast feedback.
- **Proactive.** Administrators can define automations that find and fix problems, rather than waiting for them to be reported.
- **Composable.** Policies, software and baselines can be shared and imported instead of rewritten.

## Parts

- **Mattrax Cloud Services** - the services we provide for users to Mattrax, including for self-hosting. This is part of `apps/landing` and is only offered by us (it's distributed with a non-open source licence).
  - TODO: Auth, billing, APNS roots.
- **Mattrax Cloud** - Mattrax server running in our environment. This is for people who don't want to have to host Mattrax on their own infrastructure. We use the same binary/Docker Image as self-hosting, however as it's a trusted environment we have some better connection with Mattrax Cloud Services.
- **Mattrax Server** - The Rust Mattrax MDM server `apps/mattrax`. This is what run in Mattrax Cloud and self-hosted.

## Concepts

- **Tenant**: one organisation managed by Mattrax. A tenant has its own configuration, devices and deployments. Each tenant is configured by one repository. Mattrax Cloud hosts many tenants, and people can create them without help. A self-hosted server usually has one tenant. A tenant is created with `mttx init`, and its repository is linked by the `tenant.id` and `tenant.server` written into `mattrax.yaml`.
- **Configuration**: the files in a tenant's repository. They describe the desired state of the tenant, including organisation settings, accounts, policies, software and groups.
- **Account**: a person who administers a tenant. Accounts are defined in configuration with a name and email. An account authenticates either through SSO (SAML or OIDC) from a tenant-linked identity provider, or as a Mattrax account stored in the database using passkeys and email sign-in codes. A login gives access to every tenant whose active configuration lists the email. Only accounts can approve or promote deployments.
- **User**: a person in the organisation whose devices are managed. A user is not an account and cannot administer the tenant. Users authenticate only through SSO (SAML or OIDC) from a tenant-linked identity provider.
- **Device**: an endpoint managed by Mattrax.
- **Device action**: a server-initiated operation on one device, such as sync, restart, lock, wipe or unenroll. Actions are queued, delivered to the device, acknowledged and then completed or failed; a queued action can be cancelled before delivery.
- **Enrollment**: the process that gives a device an identity and a management channel.
- **Group**: a set of devices or users. Groups decide which policies and software apply to which devices.
- **Condition**: a rule on a policy entry that the server checks against facts a device reports, such as OS or OS version. A policy with conditions applies only to devices that match. Facts choose which policies apply and are never used for authorisation.
- **Policy**: a named set of device settings.
- **Software**: an application to install on devices.
- **File**: a binary asset that configuration references, such as an installer, icon or certificate. Files are stored by content hash.
- **Secret**: a sensitive value that configuration refers to by name and version (`!Secret name@version`). The value never goes into the repository and is stored encrypted. Each `secret create` adds a new immutable version. A new deployment may only reference the latest version of each secret. Deleting a secret soft-deletes it, and versions that existing deployments reference are kept until nothing references them.
- **Deployment**: an immutable snapshot of configuration, its files and its secrets. A deployment is planned, approved and then rolled out to devices. Creating a deployment records warnings for risky changes and approval requires acknowledging them with `force`; rolling back means rolling out an earlier deployment.
- **API token**: a short-lived, scoped credential that lets a client call the API for an account. Clients get API tokens through OAuth: the official web, CLI and desktop clients and third-party clients all use the same flow, and a refresh token renews them. A tenant created with the server admin token returns an initial OAuth grant for its owner, so the operator can start without email sign-in. CI authenticates with a GitHub Actions OIDC token instead. Only a hash of each token is stored. There are no long-lived personal tokens. Creating a tenant itself needs the server's admin token (`MATTRAX_ADMIN_TOKEN`), which is a server setting, not a concept.
- **Services account**: a person's login on mattrax.app (Mattrax Services), verified by email code. It is one Stripe customer and owns self-hosted tenant links. It is separate from a tenant's Accounts. Hosted Cloud tenants have no Services account.
- **Tenant link**: the persistent connection between one tenant and Mattrax Services, which vendor-signs APNs requests and sends email. Its ID (`tl_...`) identifies the tenant in Services, and every call is signed with the link's ML-DSA-65 key, which only the server holds. Billing is attached to the link.
- **Service outbox**: the server's queue of Services writes that can wait, such as email and APNs signing. Each row is one call, retried until it succeeds or expires; its ID makes the call idempotent.

Only introduce new concepts here if they have been approved.

## Style

Avoid useless tests, especially tests that validate external libraries or are tautological.

## Rules

Do edit `README.md` or add new content to `docs/*` without explicit approval. You should always update existing docs when functionality changes to keep them relevant.

Avoid comments in code. Avoid workarounds, fix issues as you find them.
