# 10. Platform table merge

Depends on: 05. Runs in parallel with 06–09.

Apple and Android keep separate copies of the same concepts. `AGENTS.md` has one **Device**, one **Enrollment** and one **Device action**, and the schema should match.

## Target

| Today | After |
|---|---|
| `devices` (Android) + `apple_devices` | One `devices` table |
| `issued_certificates` (Android) | Dropped in part 05. Android never writes it: `current_certificate_id` is always `None` (`sql_impl.rs:3023`), and only `conformance.rs:1287` builds a `NewIssuedCertificate`. Android devices authenticate with `device_public_key_spki` and `request_sequence`. |
| `apple_issued_certificates` | Kept as is. Its binding becomes `udid` and `serial_number` (part 05). |
| `apple_ca` | Kept. It is the only certificate authority. |
| `pki_state` | Kept. It isn't the Android CA, as the earlier plan said: it holds only the server-wide Android management key (`management_key.rs`). |

## `devices`

```sql
CREATE TABLE devices (
  tenant_id         TEXT NOT NULL REFERENCES tenants(id),
  id                TEXT NOT NULL,
  platform          TEXT NOT NULL CHECK (platform IN ('android','apple')),
  state             TEXT NOT NULL CHECK (state IN ('enrolling','enrolled','unenrolling','unenroll_unconfirmed','unenrolled','revoked')),
  version           INTEGER NOT NULL DEFAULT 0,  -- compare-and-set for the Device machine (part 14)
  request_sequence  INTEGER NULL,    -- Android; own conditional update, outside the machine projection
  manifest_token    TEXT NULL,       -- Android; same
  approval_id       TEXT NULL,       -- Android; the approval that created the device, for idempotent completion (part 05)
  mode              TEXT NULL,       -- Android management mode; filtered (sql_impl.rs:3055-3072) and compared at completion (:2960)
  hardware_id       TEXT NULL,       -- Apple UDID
  public_key_spki   BLOB NULL,       -- Android device key
  serial_number     TEXT NULL,
  name              TEXT NULL,
  model             TEXT NULL,
  certificate_id    TEXT NULL,       -- Apple MDM identity certificate
  "user"            TEXT NULL,       -- {provider, subject, email}; null = shared
  enrolled_at       TEXT NOT NULL,
  last_check_in_at  TEXT NULL,
  facts             TEXT NOT NULL,   -- JSON; includes product_name, os_version, model_identifier, build_version
  platform_state    TEXT NOT NULL,   -- JSON; the Device machine's variant data: APNs token and magic, unlock and bootstrap tokens, last_woken_at…
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, hardware_id),
  UNIQUE (tenant_id, public_key_spki)
);
CREATE INDEX devices_certificate ON devices (certificate_id);
CREATE INDEX devices_state ON devices (tenant_id, state, last_check_in_at);
```

**Which fields get real columns.** Only fields that are queried, filtered or compared get one:

| Field | Used for |
|---|---|
| `udid` / `hardware_id` | Looked up at Authenticate (`sql_impl.rs:925`) |
| `certificate_id` | MDM request authentication (`:4340`) |
| `state` | List filters and limit counts (`:4414`, `:4480`) |
| `last_check_in_at` | The active-device count (`:3295`) |
| `serial_number` | Authenticate's mismatch check |
| `serial_number`, `name`, `model` | Search (`:4360-4375`) |

Display-only fields go in `facts`. Protocol state goes in `platform_state`.

**Device states** (the **Device** machine, part 14): `enrolling` (Apple, until `TokenUpdate`), `enrolled`, `unenrolling`, `unenroll_unconfirmed` (Android: the device didn't confirm), `unenrolled`, and `revoked` (set by an administrator through the device status update, `android_admin.rs:79,249`). The machine's variant data lives in `platform_state`, including Apple's `last_woken_at`. Protocol counters (`request_sequence`, `manifest_token`) are their own columns, with their own conditional update that doesn't bump `version`.

**`device_actions`** gets a composite foreign key `(tenant_id, device_id) → devices`. Its `platform` column is dropped, because the device row has it. It also gains:

- `state TEXT NOT NULL CHECK (state IN ('queued','delivered','acknowledged','completed','failed','cancelled'))`;
- `state_data` (JSON: failure code, outcome);
- `version INTEGER NOT NULL DEFAULT 0`.

The five timestamps stay as history.

**`apple_commands`** gets the same changes:

- `state` changes from free text to `CHECK (state IN ('queued','delivered','done'))`;
- `state_data` holds the parsed `CommandOutcome`;
- `version`;
- `device_action_id TEXT NULL`, with a composite foreign key to `device_actions`.

## What this removes

- The two-table paginated merge in `list_devices` (`android_admin.rs:313-405`).
- The platform-branched existence check in `device_action_create` (`sql_impl.rs:3330-3340`).
- The `UNION` in the active-device count (`sql_impl.rs:3289-3300`), which the heartbeat now uses (part 06).

`apple_user_channels`, `apple_commands` and `apple_apns_requests`, and the Android policy, declaration and manifest tables, stay platform-specific. They are protocol details with no shared equivalent.

## Count

27 tables after parts 01–06 → **26**.