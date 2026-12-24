# 03. CLI and web UI

Depends on: 02 (API shapes).

## `mttx`

- **`mttx init`:** the init machine (`crates/client/src/machines/init.rs`) loses `AwaitingLink` and its poll. Creating is a single request:

  ```
  CheckingPath → ReadingHealth → CheckingCreator → SigningIn/WrongIdentity → AskingName → Reserving → Creating → Exporting → Writing → Done
  ```

  `Reserving` stays, because the pending file still makes a crash between create and write retry with the same ID.
- **`mttx services link` and `unlink`:** deleted, with `crates/client/src/machines/link.rs` and its tests. `mttx services status` remains and shows the last sync and any error.
- **`mttx apple apns setup`:**
  - creates the request;
  - prints and opens `approve_url`;
  - polls `GET apple/apns` until `signed`, then continues with the existing upload-to-Apple and import steps.

  The poll is a small sans-IO machine, the same shape as the old link poll, so the timeout behaviour carries over.
- **`mttx billing`** (new, tiny): calls `POST /tenants/:tenant/services/billing` and opens the URL.
- **Errors:** `not-linked`, `billing-required` and `cloud-tenant-always-linked` are deleted from the error mapping. `enrollment-limit` and `not-hosted` are added.

## Web UI (`apps/mattrax/web`)

- **`/new`:** submits and navigates to `/t/:tenant`. There is no `awaiting_approval` branch.
- **Tenant overview:**
  - the link card and the "link to Cloud Services" button are removed;
  - a small Services line shows the last sync or error;
  - hosted tenants get a "Billing" button, which opens the billing handoff;
  - an enrollment-limit warning shows when it applies.
- **Apple page:** "Request certificate" opens `approve_url` in a new tab and waits on the request state.
- **Account page:** the "Manage on mattrax.app" link stays.

## mattrax.app UI (owned by part 01, listed here for review)

- **Handoff page:** one screen, then Approve.
- **Dashboard:** a tenant list, with columns for origin, tenant, devices, APNs expiry and billing.
- **Tenant page:** members, warnings and billing.