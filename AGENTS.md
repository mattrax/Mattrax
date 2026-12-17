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

## Concepts

Items marked **Open** still need a decision.

- **Tenant**: one organisation managed by Mattrax. A tenant has its own configuration, devices and deployments. Each tenant is configured by one repository. Mattrax Cloud hosts many tenants, and people can create them without help. A self-hosted server usually has one tenant. A tenant is created with `mttx init`, and its repository is linked by the `tenant.id` and `tenant.server` written into `mattrax.yaml`.
- **Configuration**: the files in a tenant's repository. They describe the desired state of the tenant, including organisation settings, accounts, policies, software and groups.
- **Account**: a person who administers a tenant. Accounts are defined in configuration with a name and email. An account signs in once with a code sent to its email, and that login gives access to every tenant whose active configuration lists the email. Only accounts can approve or promote deployments.
- **User**: a person in the organisation whose devices are managed. A user is not an account and cannot administer the tenant.
- **Device**: an endpoint managed by Mattrax.
- **Enrollment**: the process that gives a device an identity and a management channel.
- **Group**: a set of devices or users. Groups decide which policies and software apply to which devices.
- **Policy**: a named set of device settings.
- **Software**: an application to install on devices.
- **File**: a binary asset that configuration references, such as an installer, icon or certificate. Files are stored by content hash.
- **Secret**: a sensitive value that configuration refers to by name. The value never goes into the repository. It is provided when a deployment is created and stored encrypted.
- **Deployment**: an immutable snapshot of configuration, its files and its secrets. A deployment is planned, approved and then rolled out to devices. Rolling back means rolling out an earlier deployment.
- **API token**: a credential that gives a client access to one tenant's API. A tenant's first token is returned when it is created. More are made with `mttx token create` or exchanged from a GitHub Actions OIDC token. Only a hash of the token is stored. Creating a tenant itself needs the server's admin token (`MATTRAX_ADMIN_TOKEN`), which is a server setting, not a concept.

Do not introduce new concepts without approval. Document every approved concept here.

## Style

Avoid useless tests, especially tests that validate external libraries or are tautological.