# 11. Docs, tests and final removals

Each part updates the docs and tests it affects as it lands, following the `AGENTS.md` rule: update existing docs when behaviour changes. This part is the final sweep, and the checklist for confirming nothing was missed. New doc pages listed here are approved by approving this plan.

## Docs

| File | Change |
|---|---|
| `docs/guide.md` | "Create a tenant" (`:28-58`): sign in, then `mttx init`, with no owner email. Remove "Signing in later" `--device` (`:50`). `accounts` → `tenant.access`/`tenant.roles` (`:92,112,143`). Remove the Apple `code:` example (`:185`). `deployment promote` → approve (`:214`). "Manage administrators" (`:219-238`) → roles and access. "Set up GitHub" (`:240-272`) → token providers and access entries for GitHub Actions and AWS. "Single sign-on" (`:326-431`) → tenant providers, SAML metadata, one app per server, start URLs and session lifetimes, with a section each for Entra ID (SAML), Google Workspace (SAML) and Mattrax SSO. |
| `docs/self-hosting.md` | Required `MATTRAX_PUBLIC_URL`. The server provider (`MATTRAX_SSO_*`) and `MATTRAX_LOGIN_CLAIM`. The setup walkthrough with Cloud Services off. Remove email (`:269-296`), SMTP and `EMAIL_FROM`. Rewrite "Set up with Mattrax Services" (`:182-262`) for the link flow. Rewrite "Mattrax Cloud" (`:327-363`). New: "Running more than one replica", covering MySQL and S3, no sticky sessions, and the reverse proxy for volumetric limits. Mattrax SSO bootstrap: start with an `email=` or `email_domain=` login claim, and move to the organisation claim after linking. |
| `docs/management/android.md` | Remove "Enroll with a link" and `token_ttl_minutes` (`:79-118`). Add the enrollment URL, work-email discovery with the TXT verification, and My device vs Shared device. |
| `docs/management/apple.md` | Remove `code:` and `mttx enrollment create` (`:80-95`). Add the enrollment URL. |
| `docs/pricing.md` | Billing per organisation; trial per organisation; free Cloud devices per tenant. Remove sign-in codes and SMTP (`:17,27,35-64`). |
| `apps/mattrax/cloud/README.md` | Remove the IAM `email` policy and the email section (`:59-90`). Update the analytics redaction note (`:55-57`). |
| `apps/mattrax/cloud/deploy.sh` | Drop `AWS_REGION` for email. Cloud `mattrax.env`: `MATTRAX_PUBLIC_URL=https://manage.mattrax.app`, `MATTRAX_CLOUD_PLATFORM_KEY`, plus the database, storage and secret settings. Everything else defaults. `MATTRAX_CLOUD_PLATFORM_KEY_ID` is removed. |
| `apps/mattrax/README.md` | Replace the settings table (`:5-18`) with the env-only table from part 01 §1a, without the argument column, `MATTRAX_BUCKET_URL` or `MATTRAX_CLOUD_PLATFORM_KEY_ID`. |
| `.env.example` | Add `MATTRAX_LOGIN_CLAIM` and commented `MATTRAX_SSO_*` lines. |
| `docs/developer/testing.md` | New (approved here): the test layers, how to add a property to `crates/sim`, how to replay and record a failure, and the choice-trace rule (parts 13 and 14). |
| `apps/landing/README.md` | `:95-126`, per parts 07 and 12: the services app routes and the organisation model. |
| `apps/mattrax/web/README.md` | The dashboard routes and shell (part 09), and that tenant pages beyond the overview are future work. |
| `mdm/mattrax.yaml` | Replace `tenant.ci.github`, `accounts:` and the stale `authentication:` block with `tenant.providers`, `tenant.roles` and `tenant.access`. |
| `apps/mttx/templates/AGENTS.md` | Per part 00. |

## Tests: the final check

- **Every removed table** has no depot trait method, SQL, conformance test (`crates/depot/src/conformance.rs`) or purge statement left.
- **Every removed route** has no endpoint in `crates/api`, no client method and no OpenAPI entry. `tests/openapi.rs` passes.
- **Grep for zero hits** in `apps/mattrax`, `apps/mttx` and `crates/`, outside tests that assert absence:
  - `MATTRAX_ADMIN_TOKEN`, `MATTRAX_REGISTRATION`, `MATTRAX_SMTP_URL`, `MATTRAX_OIDC_`, `MATTRAX_SAML_`, `MATTRAX_CLOUD_PLATFORM_KEY_ID`;
  - `Health.registration`, `LoginMode`, `owner_email`;
  - `tenant_accounts`, `deployment_accounts`, `api_tokens`, `refresh_tokens`, `oauth_clients`, `oauth_requests`, `service_outbox`, `enrollment_sessions`;
  - `deployment_promote`, `deployments:promote`, `enrollments:create`;
  - `allowed_domains`, `tenant.ci`, `ExpiringMap`, `RateLimiter`, `client_ip`, `webauthn`;
  - `Mailer` and `ses` (the landing Worker keeps its own SES mailer);
  - `EffectLedger` in `apps/android`, `pending_enrollment` and `sync_in_progress` in `android-dm-engine`, `CommandState` in `crates/depot/src/lifecycle.rs`, `eq_ignore_ascii_case("NotNow")` and friends in `apple_device/mdm.rs`, `Problem { code: String }`, and raw request paths in `crates/client` (part 14);
  - `crates/testkit/src/android.rs` is deleted (replaced by the `Agent` machine in `crates/sim`).

## Final removals

- **Old plans:** delete `AGENTS_PLAN.md`, `CLI_AUTH_DPOP_PLAN.md`, `OIDC_PLAN.md`, `PLATFORM_MERGE_PLAN.md`, `SERVER_SIMPLIFICATION_PLAN.md`, `SERVICES_BETTER_AUTH_PLAN.md` and `TENANT_FLOWS.md`. This folder replaces them; that is done when this plan is accepted.
- **TODO:** remove the lines this refactor resolves:
  - "Merge accounts into authentication with OAuth/OIDC";
  - "Remove web auth specific endpoints";
  - "Can we replace the auth flow with OAuth";
  - "Ensure only people who are authorised can enroll";
  - "SSO during enrollment";
  - "Enrollment authorization".