# Tenant Setup

`mttx init {path}`:

- fail if existing configuration is found
- ask the user where to create (either Mattrax Cloud or enter a server URL and use `/api/v1/health` to ensure it's okay, show error if not).
  - ask for tenant name and use it in config and when creating tenant
  - create the tenant in Mattrax server and then set URL into `mattrax.yaml` with the default template.

`mttx validate`:

- resolve and then validate the yaml against our known schema. Highlighting all issues with errors rendered like Rust compile errors so they point to line of issues with clear writeup of what went wrong and how to resolve it.
- This is basically `mttx deployment create`, running full-checks without pushing to server so it can be done offline.
- Resolving the YAML configuration must fail with good error on:
  - missing file path (`!File` and the JSON equilvent)
  - missing secret (from server)
  - Handle `extends` for composing files (allow composing JSON and yaml together)

Allow configuration to be YAML or just raw-JSON (detected on file path extension).

Any configuration property can use `!Secret` or `!File`. For `!File` on a regular field we will inline the value like it was written in yaml (failing on non-text files), instead of the S3 link we do on specically supported fields (like org logo).

`mttx deployment create`:

- resolve and validate the yaml, then push it up to the server as a new deployment. This is a checkpoint of all the Gitops configuration. This just stages the change it must be approved separately.
- we need to ensure all reference secrets exist. This should be done on server. We should clone all encyrpted secrets into the specific deployment as they are strickly versioned.

`mttx deployment approve`:

- approve a deployment setting it as the primary deployment.

`mttx deployment promote {version}`:

- promote a specific version to production. This could allow for rollback or that sorta thing.

`mttx deployment list`:

- also alias `deployment ls`
- show all deployments and active one

`mttx deployment get {id}`:

- shows all information about a deployment (when created, what it contains, etc.)

`mttx deployment download {id} {path}`:

- maybe download is not the best subcommand name so feel free to change it.
- allows downloading configuration for a specific deployment to a local path.

`mttx secret list`:

- also alias `secrets ls`
- don't show secret values just that they exist

`mttx secret create {name?}`:

- allow setting secret. name is optional and will be prompted for if not provided.
- allow piping secrets into command `echo SECRET > mttx secret create bruh`, etc.
- replaces an existing secret
- ask user and have flag for creating a new deployment as clone of previous one with secrets updated (this should probs use some ETag type thing so the deployment is created off the previous one???)

`mttx secret delete {name?}`:

- have alias for `secret remove` and `secret rm`.

Secrets should be encrypted using a secret we provide via env var to the running container so if S3 leaks we still have some protection.
