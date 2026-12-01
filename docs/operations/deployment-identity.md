# Deployment identity

A self-hosted deployment identifies itself with an Ed25519 key pair. The key
pair gives services a stable, cryptographic identity for licence calls and
analytics, without turning the licence key into a long-term signing secret.

Hosted Cloud does not use this mechanism. It keeps the Cloudflare Worker
version id as its deployment id.

## Creation

The first request that needs the identity generates it and stores one row in the
deployment's MySQL database:

| Column                                   | Contents                                                            |
| ---------------------------------------- | ------------------------------------------------------------------- |
| `public_key`                             | base64url raw Ed25519 public key                                    |
| `fingerprint`                            | `sha256:<64 hex>` over the raw public key                           |
| `sealed_private_key`                     | base64url PKCS#8 private key, AES-256-GCM sealed with `AUTH_SECRET` |
| `created_at`, `updated_at`, `rotated_at` | audit timestamps                                                    |

Creation is idempotent across restarts and first-boot races: concurrent starts
insert into the same singleton row, and every process reads back the persisted
key. The row lives in MySQL, so losing the storage volume does not lose the
identity as long as the database survives.

The public key and fingerprint are not secret. The private key is never logged,
returned by the API, or written to the database in plaintext.

### Inspect it

```bash
DATABASE_URL='mysql://…' \
  pnpm --filter @mattrax/cloud deployment:identity show
```

This prints the fingerprint, the derived deployment id, the public key and the
timestamps. Decrypting the private key is not part of `show`.

## Rotation

Rotation is a two-sided operation. Services keeps the old public key usable
while the deployment rolls out the new one, then an operator revokes it.

1. Register the new key and replace the local row in one command:

   ```bash
   DATABASE_URL='mysql://…' \
   AUTH_SECRET='…' \
   MATTRAX_LICENSE_KEY='mtx_lic_…' \
   ORIGIN='https://mdm.example.com' \
     pnpm --filter @mattrax/cloud deployment:identity rotate
   ```

   The new public key is registered first. If registration fails, the local row
   is left untouched so the running deployment keeps its old key. A licence key
   and origin are required; an offline rotation must say `--no-register`
   explicitly, and services will reject the new key until it is registered.

2. Restart the deployment. New processes sign with the new key; the old key
   remains registered for a process that has not restarted or for a rollback.

3. Revoke the old key when the overlap is over:

   ```bash
   CLOUDFLARE_ACCOUNT_ID='…' CLOUDFLARE_API_TOKEN='…' \
   MATTRAX_SERVICES_D1_ID='…' \
     pnpm --filter @mattrax/services deployment:identity revoke \
       --license <deployment-licence-id> \
       --fingerprint 'sha256:<old>'
   ```

   List registered keys with the same command's `list` subcommand. The vendor
   support path also has a `register` subcommand for a public key supplied by
   an operator.

Rotating changes the fingerprint and therefore the analytics deployment id. A
key is intended to live for the life of the deployment; rotate only for a
compromise, a lost `AUTH_SECRET`, or an explicit identity change.

## What is sent to services

The deployment key is registered with the licence that authenticates the
installation. Registration is authenticated by `MATTRAX_LICENSE_KEY` and binds
the deployment origin on first contact, exactly like the rest of the licence
API.

Once registered:

- the daily usage report (`POST /api/platform/billing/usage`) is signed;
- the hourly heartbeat (`POST /v1/deployment/heartbeat`) is signed;
- the public key and fingerprint may travel with those bodies so a new
  installation can register on its first licence call.

A signature covers the request method, path, Unix timestamp and SHA-256 of the
exact JSON body. Services accepts a timestamp within five minutes of its clock,
looks the fingerprint up against the licence, and checks that the key is not
revoked. The deployment and services hosts must therefore have synchronised
clocks (NTP); a clock drift beyond five minutes rejects otherwise valid usage
and heartbeat calls. A present-but-invalid or incomplete signature is rejected;
it never falls back to the bearer. Requests without any signature headers remain
accepted with the bearer alone, so older installations keep working.

No private key, signature or licence key is written to logs.

## Analytics and privacy

Self-hosted API analytics use a stable deployment id derived from the public
fingerprint:

```text
deployment_id = dp_<sha256 of the raw public key, hex>
```

The id survives restarts and image deploys, unlike the old `selfhost` value
(which collapsed every installation together) or the Cloudflare version id
(which changes on every deploy). The fingerprint is public derivation material;
it cannot be used to sign requests.

The dashboard's browser analytics still uses the dashboard build hash as its
`deployment_id`; it is not yet wired to the API's fingerprint-derived value.
That is a stable id for one running build, not for the installation across
upgrades.

Analytics remains opt-in through `POSTHOG_KEY`. Product events contain the same
metadata as before: request path, method, status, tenant and role identifiers,
and the deployment id. Request bodies, cookies, query strings, emails and
tokens are not sent. Push metadata never reaches the Mattrax operator.

## AUTH_SECRET recovery

The private key is sealed with the deployment's `AUTH_SECRET`. If
`AUTH_SECRET` is rotated, lost or restored from a different backup, the stored
private key can no longer be opened. The deployment fails closed for signing:
usage and heartbeat fall back to the bearer, analytics continues using the
stored public fingerprint, and the server logs that the identity is
unavailable.

Recovery options:

1. Restore the previous `AUTH_SECRET`. This is the only way to keep the same
   fingerprint and deployment id.
2. If the old secret is gone, run `deployment:identity rotate` with the new
   `AUTH_SECRET` and a licence key. The new key is registered, the new
   deployment id is used, and the old key can be revoked once no old process is
   running.

Never copy the database between deployments without also protecting the
matching `AUTH_SECRET`. A restored database with a different secret has a
public identity it cannot sign with.
