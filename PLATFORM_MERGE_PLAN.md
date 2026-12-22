# Platform Table Merge Plan

Status: draft, to be done after the auth refactor (`SERVER_SIMPLIFICATION_PLAN.md`)
Date: 2026-12-22

Apple and Android have separate copies of the same concepts. `AGENTS.md` has one **Device**, one **Enrollment** (enrollment tokens are already gone, `OIDC_PLAN.md` §2d) and one **Device action**, and the schema should match.

| Today | Target |
|---|---|
| `devices` (Android) + `apple_devices` | `devices`: shared columns (`tenant_id`, `platform`, `state`, `facts`, `manifest_token`, `current_certificate_id`, `enrolled_at`, `last_check_in_at`, …) plus `platform_state` JSON for protocol-specific fields (APNs push token and magic, unlock token, bootstrap token, request sequence…) |
| `issued_certificates` + `apple_issued_certificates` | `issued_certificates` with `platform` |
| `pki_state` (Android CA) + `apple_ca` | `certificate_authorities (tenant_id, issuer_id, platform, generation, cert_pem, key_storage_key, not_after, retired_at, is_current)`. `pki_state` stays as a generic key-value store if anything else uses it |

`apple_user_channels`, `apple_commands`, `apple_apns_requests` and the Android policy, declaration and manifest tables stay platform-specific, because they are protocol details with no shared equivalent.

**Open:**
- Which columns of `apple_devices` deserve real columns, because they are queried or filtered on (serial number, model, OS version), versus going in `platform_state` or `facts`?
- Does `device_actions` gain a foreign key to the merged `devices`?