---
# Search title; the page heading below is what readers see.
title: "Self-hosted MDM with Docker, SQLite or MySQL"
titleSuffix: "Mattrax Docs"
description: "Self-host Mattrax, the open-source MDM, from a single Docker image. Runs on SQLite and local storage, or MySQL and S3 for larger fleets."
---

# Self-hosting

Mattrax ships as a single container image published to
[GitHub Container Registry](https://github.com/mattrax/Mattrax/pkgs/container/mattrax):

```bash
docker pull ghcr.io/mattrax/mattrax:latest
```

The image defaults to SQLite and local file storage under `/opt/mattrax`, so it
runs without a database or object store. Point it at MySQL and S3 when you need
shared or durable storage for a larger deployment.

## Run the container

```bash
docker run -d --name mattrax \
  -p 9005:9005 \
  -v mattrax-data:/opt/mattrax \
  -e MATTRAX_SECRET_KEY="$(openssl rand -base64 32)" \
  -e MATTRAX_PUBLIC_URL="https://mdm.example.com" \
  ghcr.io/mattrax/mattrax:latest
```

Set `MATTRAX_PUBLIC_URL` to the public HTTPS origin that devices and browsers
use. Enrollment links and passkeys are tied to this origin. Put an HTTPS reverse
proxy in front of the container and forward to port `9005`.

The image includes a health check against `GET /api/v1/health`. Everything —
the web UI, API, Apple routes and Android device management — is served on port
`9005`. Android devices use standard HTTPS plus application-layer encrypted
envelopes, so no extra ports or client certificates are needed. See
[Android device management](./android-dm.md).

## Image tags

| Tag | Tracks |
| --- | --- |
| `latest` | The newest stable release. |
| `<version>` / `<major>.<minor>` | An immutable release tag. |
| `main` | The latest build from `main`. |
| `sha-<short>` | A specific commit build. |

Images are built for `linux/amd64` and `linux/arm64`. The release workflow is
the only publisher.

## Configuration

| Setting | Environment variable | Default |
| --- | --- | --- |
| Data directory | `MATTRAX_DATA_DIR` | `/opt/mattrax` |
| Database | `MATTRAX_DATABASE_URL` | `sqlite://<data-dir>/mattrax.db` |
| File storage | `MATTRAX_STORAGE_URL` (or `MATTRAX_BUCKET_URL`) | `fs://<data-dir>/storage` |
| Listen address | `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` |
| Public origin | `MATTRAX_PUBLIC_URL` | — |
| Encryption key | `MATTRAX_SECRET_KEY` | Required in release builds |
| Mattrax Services | `MATTRAX_SERVICES_URL` | `https://mattrax.app` |
| SMTP for email | `MATTRAX_SMTP_URL` | — (or `log:` to log codes) |
| Email sender | `MATTRAX_EMAIL_FROM` | Required with `MATTRAX_SMTP_URL` |

`MATTRAX_SECRET_KEY` must be 32 random bytes encoded as base64, for example
`openssl rand -base64 32`. Keep it stable: it encrypts secrets and PKI keys at
rest.

Database URLs use `sqlite://<path>` or
`mysql://<user>:<password>@<host>:<port>/<database>`. Storage URLs use
`fs://<path>` (or `file://<path>`), `s3://<bucket>`, or an
`http(s)://<endpoint>/<bucket>` S3-compatible endpoint. S3 credentials come from
`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`;
`AWS_ENDPOINT_URL` overrides the endpoint and `AWS_REGION` sets the region.

Back up the data directory, or the configured database and storage backend. The
server creates missing database tables on startup.

## Mattrax Services

A tenant can link to Mattrax Services for APNs certificate signing and email.
Link it from its configuration directory with `mttx services link` (or answer
yes when `mttx init` offers it). Linking shows a user code and fingerprint and
opens <https://mattrax.app> to sign in, enter the code and add billing. The
server generates an ML-DSA-65 key for the link, keeps its private key encrypted
at rest, and signs every request to Services. Linking is optional: the server
works without Services, but you must supply your own Apple MDM vendor
certificate and SMTP.

`mttx services status` shows the link, billing status, outbox count and any
warnings; `mttx services retry` retries queued Services requests and refreshes
the link; `mttx services unlink` revokes and removes the link. Queued APNs
signing requests and email are retried in the background and retained in the
service outbox. Email uses SMTP when `MATTRAX_SMTP_URL` is configured, and
otherwise Mattrax Services when the tenant is linked; sign-in codes are sent
synchronously with one attempt. Linked tenants also receive
`apns_certificate_expiring` emails 30 and 7 days before their APNs certificate
expires. Tenant warnings never affect `GET /api/v1/health`: a failing Services
link or certificate expiry never restarts the container.

To re-key a link (for example after moving a tenant to a new server), open the
tenant's page on mattrax.app, create a one-time re-key code, and run
`mttx services link --rekey tl_... --code <code>` on the new server.

## Mattrax Cloud (hosted image)

Hosted Mattrax Cloud is built with the optional Cargo feature `cloud`
(`cargo build -p mattrax --features cloud`). It is off by default and core
handlers work unchanged without it. When enabled, the server provisions a hosted
tenant link when a tenant is created and exposes the Cloud billing endpoints
(`POST /api/v1/tenants/{tenant}/services/cloud/checkout` and `/portal`).
Usage is reported hourly to Services, and hosted tenants over 5 active devices
on the free tier get a `cloud_device_limit` warning and admin email.

Configure the platform key with these environment variables:

| Setting | Environment variable | Required |
| --- | --- | --- |
| Platform private key | `MATTRAX_CLOUD_PLATFORM_KEY` | Yes with `cloud` |
| Platform key ID | `MATTRAX_CLOUD_PLATFORM_KEY_ID` | No, default `platform:1` |
| Server origin | `MATTRAX_PUBLIC_URL` | Yes with `cloud` |

`MATTRAX_CLOUD_PLATFORM_KEY` is the base64 PKCS#8 DER private key of a pure
ML-DSA-65 key pair. `MATTRAX_PUBLIC_URL` is sent as `server_origin` when a
hosted link is created. If either the key or public URL is missing or invalid,
the server fails at startup with a clear configuration error.

The Worker's `PLATFORM_KEYS` JSON object must contain the matching platform
public key, keyed by the same ID (for example
`{"platform:1":"<base64 raw 1952-byte public key>"}`). Generate a key pair with
`mttx_services_sdk::SigningKey::generate()`, export `to_pkcs8_base64()` for
`MATTRAX_CLOUD_PLATFORM_KEY` and `public_key_base64()` for
`PLATFORM_KEYS`. Keep the private key secret.

If Services cannot be reached while creating a Cloud tenant, tenant creation
still succeeds and the generated link key is kept encrypted in a pending local
link row. The server retries provisioning in the background with backoff and
shows a `services_link_error` warning until the hosted link is created.
