# android-dm-engine

The Rust MDM runtime embedded in the Android DPC app. Kotlin owns only the
Android shell (Compose UI, DPC receiver, foreground service, Keystore, DPM
adapter, scheduler, notifications and optional Google adapters); Rust owns all
management state and protocol work.

## Modules

- `platform.rs` — the typed async `Platform` boundary and the in-memory
  `FakePlatform` used by tests.
- `model.rs` — the JSON `Snapshot`, `Intent` and `OsEvent` types shared with
  Kotlin, matching `docs/android-dm-bridge.md`.
- `crypto.rs` — encoding, PKCE and retry helpers.
- `http.rs` — HTTP/1.1 over rustls with standard WebPKI HTTPS verification and
  an SSE reader; request/response envelopes are applied by the engine.
- `store.rs` — SQLite persistence in app-private storage.
- `engine.rs` — the public `Engine` (`start`, `stop`, `submit_intent`,
  `snapshot`, `on_event`), sync exchange, manifest/declaration cache, offline
  activation evaluation, setting reconciliation with a ledger, command
  execution, enrollment flows, envelope transport and SSE reconnect loop.

## Behavior notes

- State is written before external effects (planned ledger entries, pending
  enrollment/session state, command receipts).
- Unknown settings or unsupported predicates are reported as `unsupported`
  without partially applying a declaration or releasing its previous state.
- DPM settings that become unmanaged are released where the registry marks
  them releasable; non-releasable values are dropped from the ledger without
  pretending they were reset.
- Server-initiated unenroll acknowledges receipt before cleanup, releases
  managed settings, reports completion, then deletes the key. User-initiated
  unenroll is disabled by the evaluated `management.userUnenrollDisabled`
  policy setting (allowed when unset) and notifies the server best-effort
  before deletion.
- Capability-gated paths return explicit `play_services_missing` or
  `managed_google_play_unavailable` failures.

## Verification

```sh
cargo test -p android-dm-engine
cargo check -p android-dm-jni
```

Tests use `FakePlatform` and a local rustls server with generated keys to
exercise enrollment, encrypted sync, status reporting, SSE and unenroll.
