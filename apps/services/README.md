# Mattrax hosted services Worker

Cloudflare Worker that signs Apple Push Notification service (APNs) certificate requests
after a person verifies their email address and passes Turnstile. See
`PLAN_APPLE_MDM.md` §6 for the flow.

## Endpoints

| Method | Path | Auth | Purpose |
| --- | --- | --- | --- |
| `POST` | `/v1/apns/links` | none, rate limited per IP | Create a link from a CSR and tenant metadata. |
| `POST` | `/v1/apns/links/:id/email` | Turnstile | Send a 6-digit verification code. |
| `POST` | `/v1/apns/links/:id/verify` | Turnstile | Verify the code and get a short-lived session token. |
| `POST` | `/v1/apns/links/:id/approve` | verified session | Sign the CSR and build the plist. Idempotent. |
| `GET` | `/v1/apns/links/:id?poll_token=...` | poll token | Link status and signed plist. |
| `GET` | `/link/:id` | none | Verification page used in the browser. |
| `GET` | `/health` | none | Fails with 503 if the vendor identity is missing or invalid. |

Codes, poll tokens and session tokens are stored only as SHA-256 hashes. Codes expire after
10 minutes, allow 5 attempts, and are rate limited per email, per link and per IP.

## Deploy

1. Install `wrangler` and `worker-build` (`cargo install worker-build`).
2. Create a D1 database and put its ID in `wrangler.toml`:
   ```sh
   wrangler d1 create mattrax-services
   wrangler d1 migrations apply DB --remote
   ```
3. Configure a Cloudflare Email Service `send_email` binding named `EMAIL` with a verified
   sender domain matching `EMAIL_FROM`, and create a Turnstile widget; set its site key in
   `TURNSTILE_SITE_KEY` under `[vars]`.
4. Set the secrets:
   ```sh
   wrangler secret put APPLE_VENDOR_CERT
   wrangler secret put APPLE_VENDOR_KEY
   wrangler secret put TURNSTILE_SECRET
   ```
   The vendor certificate and private key must match. Never commit them.
5. Check the health endpoint and deploy:
   ```sh
   cargo check -p mattrax-services --target wasm32-unknown-unknown
   wrangler deploy
   ```

For local development, replace the D1 `database_id` with a local/preview database or run
`wrangler dev --local` after applying migrations locally, and use a test Turnstile secret/site
key pair. Do not log request bodies, codes, tokens or secrets in production.

## Configuration

Variables in `wrangler.toml`:

- `PUBLIC_URL`: public origin used to build `verification_url` and the HTML page
  (default `https://services.mattrax.app`).
- `TURNSTILE_SITE_KEY`: Turnstile site key rendered into `/link/:id`.
- `EMAIL_FROM`: sender address for verification emails.

Secrets: `APPLE_VENDOR_CERT`, `APPLE_VENDOR_KEY`, `TURNSTILE_SECRET`.
Bindings: `DB` (D1) and `EMAIL` (Cloudflare Email Service `send_email`).
