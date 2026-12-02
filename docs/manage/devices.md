# Devices

The device list is the operational home for a fleet. It supports server-side search,
filters, sorting, pagination, CSV export and bulk delete.

## Find devices

**Devices** supports:

- Free text search across the columns the table shows (see
  [What search matches](#what-search-matches)).
- Filters: status, platform, group, health, push state, last seen.
- Sort by name, health, last seen, enrollment date or status.
- API pagination up to 200 rows per page; the dashboard shows 50.

The table itself is windowed. The paged fleet table always mounts only the rows
in and around the viewport (at most 40), and a client table starts windowing above
60 rows. More than 12 visible columns are windowed to at most 12 mounted columns.
Dashboard table widgets window above 20 rows and mount at most 24, measuring the
card and each row so wrapped cells stay aligned. Scrolling, keyboard navigation,
selection and the row-move animation all operate on the full row set, not just the
mounted window.

### What search matches

Search is case-insensitive and substring-based by default, across the columns
below. The **Contains / Starts with** control beside the search box switches to
the index-backed prefix mode described after the table.

| Column            | Examples                                     |
| ----------------- | -------------------------------------------- |
| Name              | management name and device-reported name     |
| Serial, asset tag | `C02XK1AB`, `ASSET-42`                       |
| Model             | model name, model identifier, `dmIdentifier` |
| Platform          | `Apple`, `Windows`, `Android`                |
| Status            | `enrolled`, `unenrolling`                    |
| OS                | version, edition and build                   |
| Groups            | group names, not only the group filter       |
| Notes             | device notes                                 |
| Attributes        | values of registered attributes              |
| Timestamps        | enrollment and last seen (UTC)               |

The API exposes two matching modes for `q` through the `match` parameter.
`substring` is the default for the API and the dashboard. `prefix` is an
opt-in index-backed mode, selected with **Starts with** beside the search box: the
management name (not the device-reported name), serial (not asset tag) and
`dmIdentifier` are separate `LIKE 'text%'` ranges on their own tenant-leading
B-tree index, combined with `UNION ALL` so the outer query only reads the matched
ids. It is the right choice for selective as-you-type lookups on very large
fleets; a broad prefix still materialises every match before ordering, which can
cost more than Contains, so switch back when a term is short or common. Prefix
mode deliberately does not search status, model, notes, OS, groups, attributes,
local accounts, timestamps or the platform label. Those columns have no
tenant-leading prefix index (or, for status, a broad prefix makes MySQL abandon
the index), and adding any of them makes the optimizer scan the tenant. Use the
**Status** filter for status, and **Contains** (`substring`) for the other columns.
**Upgrade note:** **Starts with** searches only the management name, serial and
`dmIdentifier`; the status label moved to the **Status** filter, and
model/notes/OS/group/attribute/local-account text remains available through
**Contains**.

Substring mode (the default) is index-backed for selective terms. The device
table keeps a generated, normalised `search_document` column (the eleven
searchable device columns, lower-cased and stripped to `[a-z0-9]`) and a
normalised `search_org` token, covered by one ngram FULLTEXT index. A bounded
probe decides the plan:

- Fewer than 1,024 FULLTEXT matches: the query materialises the small union of
  the FULLTEXT branch and the group/attribute/local-account/platform/status/
  timestamp branches, then joins the ids back by primary key. The LIKE
  predicates stay inside the FULLTEXT branch as the exact verifier, so
  punctuation, cross-column adjacency and tokenisation can never change the
  result set.
- 1,024 or more matches: the broad term keeps the ordered-name-index LIKE plan,
  which can stop once it has a page instead of materialising every match.
- Terms shorter than 4 characters after normalisation, terms that normalise to
  nothing, and terms with no device-text FULLTEXT match (for example a group or
  attribute-only hit) use LIKE directly. Three-character ngram phrases are not a
  reliable superset of LIKE.

A trigger keeps a normalised organisation token in `search_org`; the ngram
FULLTEXT index covers that column and the generated document, and the query
requires the tenant token. A common word in another tenant therefore cannot
inflate this tenant's FULLTEXT scan.

Requirements: MySQL 8/26 with InnoDB FULLTEXT and the built-in `ngram`
parser. PlanetScale/Vitess and other MySQL-compatible proxies without FULLTEXT
or the ngram parser are not supported. `ngram_token_size` is startup-only: the
self-host Compose file pins `--ngram-token-size=2`, and an existing container
must be recreated to pick up a changed setting. The migration raises a warning
(not an error) when the token size is not 2; the query also guards every term
with `char_length(term) >= @@ngram_token_size`, so a different token size
falls back to LIKE for shorter terms instead of silently losing rows. Keep the
default 2 for the expected coverage; the 4-character threshold keeps token
sizes up to 4 correct.

Upgrade note: this migration adds a stored generated column, backfills
`search_org` and builds a FULLTEXT index. MySQL uses a COPY/rebuild for this
DDL, so a large fleet needs a maintenance window for the table rebuild and FTS
build. Every step is guarded in `information_schema` and the triggers are
installed before the backfill: if a step fails (for example disk space), fix the
cause and re-run the same migration. The `search_org`, `search_document`,
FULLTEXT index and triggers are intentionally outside the drizzle snapshot;
`db:generate` does not manage them.

Enrollment and last-seen timestamps are stored, searched and shown in **UTC**. A query is
treated as a timestamp only when it is a real four-digit year (`2026`), an ISO-like date
(`2026-11-10`, `2026-11`, `2026-11-10 05:06`), a slash date (`10/11/2026`,
interpreted as both day/month and month/day because the order is ambiguous), a
time (`05:06`) or a month name form (`Nov`, `4 Nov 2026`, `Nov 4 2026`). Other
numbers (`2`, `26`, `4`) are matched as text against the columns above; use the
**Last seen** filter or `notSeenSince`/`staleDays` for relative dates.

### Keyboard

The device table is fully operable without a mouse. The same bindings appear in the
command palette (`Cmd/Ctrl+K`) and in the search and columns tooltips:

| Key                 | Action                                                    |
| ------------------- | --------------------------------------------------------- |
| `/` or `Cmd/Ctrl+F` | Focus the table search                                    |
| `Escape`            | Clear the search (and the selection outside a text field) |
| `↑` / `↓`           | Move between rows                                         |
| `Enter`             | Open the focused row                                      |
| `Cmd/Ctrl+A`        | Select every row on the current page                      |
| `R`                 | Refresh the list                                          |

### Bulk actions across a filter

Ticking every row on the current page offers **Select all N matching this filter** in
the bulk bar. The action then applies to every device the active filter matches, not
just the visible page; the bar shows the total and any filter, search or page change
clears the selection. The ids are resolved through the same search endpoint the table
uses, and a single action is capped at 10,000 rows (it reports an error instead of
silently acting on part of the fleet). Every id is still authorised on the server when
the action runs.

API:

```bash
curl "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/search?q=macbook&status=enrolled&proto=apple&limit=50" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

Query parameters:

| Parameter            | Values                                                                  |
| -------------------- | ----------------------------------------------------------------------- |
| `q`                  | Free text (see [What search matches](#what-search-matches))             |
| `match`              | `substring` (default), `prefix` (opt-in index-backed mode)              |
| `status`             | `enrolling`, `enrolled`, `unenrolling`, `unenrolled`                    |
| `proto`              | `apple`, `win`, `android`                                               |
| `groupId`            | Group id                                                                |
| `notSeenSince`       | ISO timestamp                                                           |
| `staleDays`          | Integer                                                                 |
| `health`             | `healthy`, `attention`, `missing`, `critical`, `unknown`, `stale`       |
| `push`               | `failing`, `invalid`                                                    |
| `lostMode`           | `active`, `inactive` (Apple Lost Mode)                                  |
| `localAccount`       | `without-secure-token`, `not-seen-30-days`                              |
| `setup`              | `awaiting` (ADE held in Setup Assistant), `complete`                    |
| `limit` / `offset`   | Pagination                                                              |
| `sort` / `direction` | `name`, `health`, `lastSeenAt`, `enrolledAt`, `status` and `asc`/`desc` |

`GET /api/v1/tenants/:tenantId/devices` returns every device without pagination. Prefer
`/devices/search` for large fleets.

### Saved views

**Views** in the device toolbar saves the current combination of search, filters,
sort, direction and visible columns under a name. Operators no longer rebuild "MIA
Macs" or "pilot iPhones" every morning.

- **Save current view** stores the filters, sort, columns and page size.
- **Update** rewrites a saved view with the current table state.
- **Rename** changes the name, description and visibility.
- **Duplicate** makes a copy; a member who cannot publish gets a private copy.
- **Delete** removes the view. A copied URL still contains the filters, so it keeps
  working after the view is gone.
- **Set as my default** opens that view whenever **Devices** is opened with no
  explicit search params. Clearing the default restores the built-in unfiltered list.

Applying a view writes its query into the URL (and a `view` marker) instead of
keeping state in the page. The URL remains the source of truth, so copying the
address bar reproduces the same view for a teammate. The `columns` search param
holds the visible table columns; a view also records the page size.

Visibility and permissions:

| Visibility | Who can open it     | Who can edit or delete it     |
| ---------- | ------------------- | ----------------------------- |
| Private    | Its owner           | Its owner                     |
| Tenant     | Every tenant member | Roles with **Manage devices** |

A member with **View devices** can create and manage private views. Publishing a
tenant view (and editing or deleting one) requires **Manage devices**
(`devices.write`). Creating, updating, deleting and choosing a default are written
to the audit log. When a member leaves the tenant, their private views and their
default are removed; published tenant views stay with the tenant.

References age gracefully: if a saved view filtered on a group or attribute that was
later deleted, opening it drops that reference, tells you, and keeps the rest of the
view. If the default view is missing, the page falls back to the normal unfiltered
device list.

API:

| Method   | Path                                             | Purpose                          |
| -------- | ------------------------------------------------ | -------------------------------- |
| `GET`    | `/api/v1/tenants/:tenantId/device-views`         | List private and tenant views    |
| `POST`   | `/api/v1/tenants/:tenantId/device-views`         | Create a view                    |
| `PATCH`  | `/api/v1/tenants/:tenantId/device-views/:viewId` | Update name, visibility or query |
| `DELETE` | `/api/v1/tenants/:tenantId/device-views/:viewId` | Delete a view                    |
| `PUT`    | `/api/v1/tenants/:tenantId/device-views/default` | Set or clear your default view   |

A view query is the same shape as the device search filters plus `columns` and
`pageSize`, for example:

```json
{
  "name": "MIA Macs",
  "visibility": "tenant",
  "query": {
    "proto": "apple",
    "health": "missing",
    "sort": "lastSeenAt",
    "direction": "desc",
    "columns": ["name", "health", "lastSeen"],
    "pageSize": 50
  }
}
```

Views are read-only query wrappers. They do not become dynamic groups and do not
change the dashboard widget or report definitions.

## Health in the list

The **Health** column shows each device's derived rollup (healthy, attention, **MIA**,
critical, unknown) using the same computation as the health filter, the fleet summary and
the device page. Reasons are not a separate request: hovering or focusing the badge lists
the rule labels that pulled the device out of `healthy` (for example "FileVault off" or
"Device has not checked in for more than 14 days and is still enrolled"). Devices with no
reasons show a quiet badge with no tooltip.

MIA (missing in action) is a distinct state between stale and unenrolled. The check-in
timeline is:

| Check-in age                                          | State                                                                     |
| ----------------------------------------------------- | ------------------------------------------------------------------------- |
| ≤ 7 days                                              | Healthy unless another rule applies.                                      |
| > 7 days                                              | **Stale** — `attention`, with a `stale` reason.                           |
| > 14 days                                             | **MIA** — the `missing` level, still enrolled.                            |
| Past the configured auto-unenrol (30 days by default) | Daily maintenance unenrols the device, so it reads `critical`, never MIA. |

Precedence is fixed: an unknown enrollment status wins; then `critical` (including an
unenrolled device or a critical rule such as a full disk); then MIA; then warnings
(`attention`); then `healthy`. An `unenrolled`/`unenrolling` device is never MIA, and a
device that has never checked in stays `attention` because there is no check-in age to
measure. `stale` remains the broad "not checking in" filter and includes MIA devices;
`health is missing` matches only the MIA level.

Health is derived from declarations and inventory fields, not stored on the device row.
The list therefore computes it once per response:

- `/devices/search` reads the declarations for the page it is returning (one query) and
  attaches `health` to every row.
- Sorting by `health` is a server sort. Ascending lists the worst devices first —
  `critical`, `missing`, `attention`, `unknown`, `healthy` — so it matches the "needs
  attention" filter and the dashboard's health counts. The two agree because both call the
  same rollup.
- `GET /devices` (the unpaginated listing) omits `health` to avoid reading declarations
  for an entire fleet; use the search endpoint when the field is needed.

The tenant overview also shows a dismissible **MIA** banner when one or more enrolled
devices are MIA, linking to the `?health=missing` device list. Dismissal lasts for the
browser session, so the warning is proactive without blocking the page.

## Export

From the dashboard, open **Settings → Attributes** and choose **Export devices**. That
download includes every device in the tenant; it does not carry the device-list filters.
Use the query parameters below to narrow an API export.

```bash
curl "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/export?status=enrolled" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -o devices.csv
```

CSV columns: name, serial, model, platform, status, OS version, OS build, last seen,
enrolled at, asset tag, model number, FileVault, battery health, capabilities, inventory
updated, groups and local accounts. Visible custom attributes follow as `attribute:<key>` columns. Export
is capped at 10,000 rows; a truncated response sets `X-Export-Truncated`.

## Custom attributes

Tenants define their own device fields — cost centre, warranty end, loaner owner, anything
else they track — instead of putting them in notes. A definition has a stable key, a label,
a type (`text`, `number`, `boolean`, `date` or `select`), optional select options, a
required flag and a visibility (`visible` attributes get table columns and CSV columns;
`hidden` ones are API-only). The first four visible attributes are shown as fleet
table columns by default; further attribute columns are declared and can be enabled
from the table's **Columns** menu, so a tenant with dozens of attributes does not push
the operational columns off the first screen.

### Sources

Every attribute has a source:

- **Manual** (the default) — the dashboard, CSV import and enrollment questions write the
  value.
- **Script** — the value is written only by the bound script's reported output. Manual
  writes (dashboard, API, CSV import and enrollment questions) are rejected, so a refresh
  cannot be confused with an administrator's edit.
- **Directory** — reserved for a directory connector. No connector collects it yet, so the
  attribute still accepts manual values; the dashboard labels it "not implemented".

### Collecting values from a script

A script-sourced attribute is bound to one script in the attribute editor. The script prints
either:

- **one JSON object**, keyed by the attribute key (or the binding's **Output key**):
  `{"antivirus":"CrowdStrike","agent_version":"7.12"}`; or
- **one value per line**, in the order the bound attributes are listed in
  **Settings → Attributes**.

Every value is validated against the attribute's type, options and length (the same rules
manual values use) before it is written. A missing key or line, an empty value, a value of
the wrong type, or a failed run records an error for that device and attribute and leaves
the previous value in place. Only attributes declared in this tenant and bound to that exact
script are written; an unexpected key in the JSON is ignored.

Collection uses the script's existing trigger — interval, cron, login, logout,
network change, install or a manual run — so there is no second scheduler. **Collect now**
on the device page queues one manual run of the bound script for that device through the
normal run path, including its expiry, output cap and redaction. The script must be assigned
to the device or one of its groups; an unassigned script cannot be delivered.

The device page shows each script-sourced value with its source, the last successful
collection and the most recent error. Script values appear everywhere a manual value does:
table columns, free-text search, the attribute filter, `attribute:<key>` CSV export,
`${attribute.<key>}` policy variables and the audit log (every change is recorded with
`source: script`, the script id and the run id).

Collection is available on Apple devices through `mattraxd`. Windows and Android are not
supported: Android has no script command, and the Windows agent does not implement the
script channel yet. **Collect now** reports that instead of queueing a run nothing would
collect.

Manage the registry from **Settings → Attributes**. Keys are lowercase identifiers
(`[a-z][a-z0-9_]*`, maximum 64 characters) because they become CSV headers and policy
variables; they cannot be renamed after creation. Deleting a definition deletes every
device value for it, and any policy that still references its variable is rejected until
the reference is removed.

### Values on a device

The device page has an **Attributes** panel with one editor per visible attribute. Saving
sends only changed keys; emptying a field sends an explicit clear. Required attributes
reject empty values, select attributes must use one of their options, dates are
`YYYY-MM-DD`, booleans canonicalise to `true`/`false`, and numbers normalise through
`Number`.

```bash
curl -X PUT "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/$DEVICE_ID/attributes" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "values": { "cost_centre": "EMEA", "warranty_end": "2027-01-31" },
    "replace": false
  }'
```

`values` merges: listed keys are written, `null` clears that key, and unlisted keys are
left alone. Set `"replace": true` to clear every registered key that is absent. Every
write and clear is audited with the keys but not the values.

### CSV import

Bulk values go through a CSV with a `serial` column and one `attribute:<key>` column per
attribute (a bare key or the label is also accepted):

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/attributes/import" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d "$(jq -n --rawfile csv values.csv '{ csv: $csv }')"
```

Empty cells clear the value, unknown columns and duplicate serials are reported, and the
response lists a status per row. An export from **Settings → Attributes** can be edited and
re-imported unchanged. Imports are capped at 1,000 rows and do not create devices: a
serial that is not in the tenant fails that row.

Script-sourced attributes are exported for visibility but ignored on import, so editing and
re-importing an export never writes or clears a value the script owns.

The device list's search box matches attribute values as well as the built-in columns.
The toolbar also filters on one registered attribute (select attributes filter on their
options); the filter is stored in the URL with the other device filters, so a view can be
shared.

### Enrollment questions

**Settings → Enrollment → Enrollment questions** turns a registered attribute into a
prompt on the public enrollment page. The enrolling person enters the hardware serial
(and optionally the device name and asset tag when the tenant enables them), then answers
the questions. Answers are validated with the same type, option and requiredness rules as
the dashboard and stored against the serial. When a device with that serial first checks
in, the answers become device attribute values (audited with the `enrollment` source).

A question can override the attribute's prompt and required flag. Questions are presented
in order and the platform instructions are hidden until the form is submitted.

## Device detail

The detail page opens with the Apple artwork for the model identifier (Windows and
Android fall back to their platform glyph) and a two-line identity: management name
and reported model. An **Overview** table carries the inventory facts in plain
English — management name, device name, vendor, model, asset tag, serial, OS,
version, build, disk size/used, full-disk encryption, activation lock (when the
device reports it), last seen and enrolled. A row is omitted when the device has
not reported that fact, rather than printing "Unknown". Apple serials link to
Apple's warranty coverage checker.

The **Scope** tab shows the manual groups that include the device, the dynamic
groups whose current rules match it, and every policy in effect with its resolved
setting kinds and delivery state. Delivery comes from the DDM declaration status
the device reports for each policy/kind. Windows and Android show "Not tracked"
because the dashboard does not yet map their platform delivery records to a
policy; their command history still shows each delivered configuration. Groups can
be added or removed from the device page for users with write permission.

The detail page and API expose:

- Identity and inventory (serial, model, OS, disk, FileVault, battery, capabilities).
- Android management state (management mode, ownership, API level, security patch,
  applied policy, enrollment token, network operator, RAM).
- Groups and effective policy.
- Health and reasons.
- Commands and activity timeline.
- DDM declaration status.
- Installed applications, with the last report time and a stale marker.
- APNs push health.
- Apple user channels: per-user binding, last check-in, push health and reported profiles.
- Identity certificate counts.
- FileVault recovery-key presence, format (`plaintext` or unwrapped-on-reveal CMS),
  escrow age and whether the last security report is stale.
- The managed local administrator created during macOS ADE setup; the password is
  sealed at rest and revealed through a step-up read.
- Lost Mode state and the last reported location, plus macOS local accounts.
- ADE setup state (`Awaiting setup` or released) with the setup release timestamp.
- Activation Lock bypass-code presence and `IsActivationLockManageable`.
- Passcode and software-update state, lockdown mode, managed-certificate count and
  `mdm.app` entries.
- Policy delivery mode (`ddm` or `legacy`) with the recorded reason.

Notes are shown read-only in the sidebar, rendered as Markdown. They are editable
from the **Edit details** sheet, which also carries the management name and asset
tag. The device list has a Notes column (available from the column picker) and the
Groups column shows the membership count with the group names in a tooltip.

### Device names

Every platform reports a name for the device, and Mattrax keeps two:

- `physicalName` — the name the device reports for itself. Apple sends it in a
  `DeviceInformation` query response (`DeviceName`), Windows in
  `DevDetail/Ext/Microsoft/DeviceName`, and Android reports the enterprise `displayName`
  or the hardware model.
- `name` — the management name shown in lists, search and dashboards.

Precedence, highest first:

1. a name an administrator sets with `PATCH /devices/:id`,
2. the name the device reports for itself, while the management name is still empty or a
   placeholder (`serial`, model, UDID/DeviceID, Android resource id, or the previous
   reported name),
3. the enrolment placeholder (`serial ?? model ?? udid`).

A rename on the device therefore follows through to the dashboard, and an
administrator's rename is never overwritten by the next check-in.

### Applying the management name to the device

The two names above are separate by design: renaming in Mattrax changes the
management label, not the name the operating system presents in System Settings,
AirDrop, the terminal hostname or a print queue. **Edit details → Apply name to
device** closes that gap on supervised Apple devices.

- The option defaults off. Apple does not report supervision, so Mattrax cannot
  tell a supervised device from an unsupervised one; enable it on a device you
  know is supervised. Saving a name with the option on queues Apple's
  `Settings` command with `DeviceName`.
- While the option is on, the Apple check-in re-applies the management name when
  the newest evidence says the device carries a different one. A push is
  attempted at most once a day, whatever the previous outcome, so an OS that
  ignores the value does not receive a command on every check-in. A name longer
  than Apple's 63-character limit is skipped and recorded as a skipped push
  instead of being queued.
- `appliedName` and `appliedNameAt` record the last name the device
  acknowledged, not the name that was merely queued.
- When `name` differs from the newest known device name — the later of the
  device's report and the acknowledged value — the device page shows a **Name
  drift** chip and a one-click **Apply to device** action. The action pushes
  the current management name without changing either name.
- Turning the option off stops check-in re-applies. It never clears the last
  applied name or renames the device back.
- Apple User Enrollment (BYOD) devices are excluded: they are not supervised and
  Apple rejects the `Settings` command.
- Windows and Android name delivery are not implemented yet. AMAPI's
  `displayName` is an enterprise label rather than the user-visible Android
  device name, and `mattraxd` has no rename command; the API rejects an opt-in on
  those platforms instead of storing a flag that does nothing.

Every rename and every queued push writes an audit event, and the queued
`Settings` command appears in the device's command history with its result. A
failed push is shown there like any other failed command.

### Lock screen message

A shared iPad or loaner iPhone can show a return message and its asset tag on the
lock screen, so the person holding it knows who to call and which asset to quote.
The **Lock screen message** card on the device page previews the message and
installs Apple's `com.apple.shareddeviceconfiguration` profile.

- The action is available only on supervised iPhone and iPadOS devices. macOS,
  tvOS, visionOS, Windows, Android and Apple User Enrollment (BYOD) devices are
  refused with an explanation.
- `LockScreenFootnote` is required (up to 500 characters). **Include asset tag**
  adds the device's asset tag as `AssetTagInformation`; a device without an
  asset tag cannot include one, and the API refuses the request instead of
  sending an empty value.
- Applying a message stores it as the device's override. The card shows what was
  last installed (`appliedLockScreenMessage`, the applied asset tag and the
  time) and the latest `InstallProfile`/`RemoveProfile` delivery state.
- While a message is configured, the Apple check-in re-installs the profile when
  the message, the asset tag or the management name changes. An unchanged,
  failed install is retried at most once a day, so an OS that rejects the
  profile is not hammered on every check-in.
- A policy can provide a group default with the
  `mttx.apple.lockScreenMessage` configuration
  (`{ "message": "…", "includeAssetTag": true }`). The device card shows which
  policy supplied the default; **Use policy default** clears the override, and the
  check-in removes the profile when no message remains.
- Every install/removal and every applied override is audited, and the profile
  command appears in the device's command history with its result. A failed
  install is shown there like any other failed command.
- Apple has no dedicated "clear lock screen message" command. Mattrax removes
  the profile instead, which clears the message on the next check-in.

### Lost Mode

The **Lost Mode** card locks a lost iPhone or iPad and shows a return message.
It is offered only on supervised iPhone and iPadOS; macOS, tvOS, visionOS,
watchOS and Apple User Enrollment (BYOD) are refused with a specific reason.
Apple requires a message or phone number, and the footnote is optional.

- **Start lost mode** (or **Update message** while active) queues
  `EnableLostMode`; **End lost mode** queues `DisableLostMode`; **Play sound**
  queues `PlayLostModeSound` and is only offered while Lost Mode is active.
- After Lost Mode is acknowledged Mattrax queues Apple's `DeviceLocation`.
  The card shows the latitude/longitude, accuracy and sample time with an
  **Open in Maps** link. Location is hidden and discarded when Lost Mode ends.
  Location is personal data and is returned to anyone who can read the device
  (no extra step-up); limit `devices.read` accordingly. While the device stays
  lost it is refreshed at most once an hour.
- The device list has a **Lost Mode** filter (`lostMode=active`) and a lost
  device carries a `lost_mode` health reason, so it never looks healthy.

### Local accounts

macOS reports local accounts through Apple's `UserList`. The device page shows
them in a **Local accounts** card — short name, full name, UID, GUID, admin
marker, SecureToken state and login state — with a **Refresh** button that
queues a new inventory. Mattrax also queues `UserList` at macOS enrolment and
daily for stale inventories.

Metadata only: Apple never returns passwords, home directories or keychain
data. Apple does **not** report administrator status or last-login time, so only
the managed `mattrax-admin` account is marked as an admin; everything else is
`unknown` rather than guessed. Because of that there is no "unexpected admin"
filter or health rule: production data could never produce one. Fleet filters
`localAccount=without-secure-token` and `localAccount=not-seen-30-days` are
available. The latter matches Macs whose local-account inventory has not been
refreshed in 30 days (Apple does not report a per-account login time); a Mac
that has never reported is included.

`UserList` requires supervision on macOS and is forbidden for Apple User
Enrollment. A Mac whose supervision state is wrong reports a command failure;
Mattrax shows that failure in command history rather than pretending it
inventoried the Mac.

The local-account health reason (a managed administrator without a SecureToken)
is on by default; a tenant can opt out with `localAccountHealthEnabled: false`.

### Managed local administrator password

**Rotate password** on the Local accounts card replaces the password of the
account Mattrax created during ADE setup. It requires a Mac, the GUID Apple
reported for that account, and an escrowed password; an older enrolment without
a GUID is refused. The new password becomes revealable only after the Mac
acknowledges `SetAutoAdminPassword`. The action needs a step-up grant and is
audited without the password.

Tenants can opt in to scheduled rotation (30, 60 or 90 days). Daily maintenance
queues at most 25 rotations per tenant per run and skips devices with one
already in flight.

### Inventory clocks

`inventoryUpdatedAt` records the last hardware/OS report and `applicationsUpdatedAt` the
last installed-application report. Both are per device, so they always describe one
platform:

| Platform | Inventory source                                               |
| -------- | -------------------------------------------------------------- |
| Apple    | DDM status items on check-in; daily `InstalledApplicationList` |
| Windows  | Six-hourly DevDetail/DevInfo `Get`; daily app inventory `Get`  |
| Android  | Every `ENROLLMENT`/`STATUS_REPORT` notification                |

The device payload returns `applicationsStale: true` when the application inventory is
missing or older than seven days, so the dashboard can show that the software list is out
of date instead of presenting it as current.

Apple devices are refreshed automatically: the daily maintenance run queues an
`InstalledApplicationList` command for every enrolled Mac or iPhone whose inventory is
missing or more than a day old, and skips devices with a refresh already queued or in
flight. `refresh-applications` on the device page stays available for an immediate
collection. Windows asks for `Win32AppInventory` and the deployed MSI state once a day,
and Android ingests `applicationReports` from every status notification, so application
inventory no longer depends on somebody pressing a button.

Useful endpoints:

```text
GET  /api/v1/tenants/:tenantId/devices/:id
GET  /api/v1/tenants/:tenantId/devices/:id/health
GET  /api/v1/tenants/:tenantId/devices/:id/activity
GET  /api/v1/tenants/:tenantId/devices/:id/commands
GET  /api/v1/tenants/:tenantId/devices/:id/declarations
GET  /api/v1/tenants/:tenantId/devices/:id/effective-policy
GET  /api/v1/tenants/:tenantId/devices/:id/applications
GET  /api/v1/tenants/:tenantId/devices/:id/recovery-key
```

`GET .../activity` accepts `limit` (1–200, default 50) and returns
`{ events, hasMore, nextCursor? }`. Pages are newest first across every source
(audit log, commands, declarations, certificates and device lifecycle) and use a
keyset cursor: pass `nextCursor` back as `cursor` until `hasMore` is false. Each
page reads at most `limit + 1` rows per source, so paging depth does not add
reads. `offset` is retired; any non-zero value without a `cursor` returns `400`.
The dashboard exposes the same walk as "Load older activity".

The audit source includes MDM protocol activity: check-ins, policy deliveries, status
reports that changed something, command results and failed requests. A failed check-in
shows the protocol phase, a bounded reason, the verified client address and the identity
certificate serial/fingerprint, which is enough to distinguish a bad device identity from
a malformed payload. Repeated check-ins are folded into one entry per device, fixed time bucket, user and
presenting identity; the event's `mdm.checkin` row reports the count and bucket start, so
a quiet device is not mistaken for a missing one. See [Audit, webhooks and billing](/admin/operations#what-mdm-records).

## Edit a device

```bash
curl -X PATCH "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/$DEVICE_ID" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "name": "Reception Mac", "assetTag": "AST-1042", "notes": "Front desk" }'
```

Only `name`, `notes` and `assetTag` are editable. Inventory fields come from the device.

## Actions

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/$DEVICE_ID/action" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "action": "sync" }'
```

| Action                         | Apple                         | Windows       | Android     | Step-up      |
| ------------------------------ | ----------------------------- | ------------- | ----------- | ------------ |
| `sync`                         | APNs wake-up                  | Not supported | Push policy | No           |
| `lock`                         | Yes (PIN)                     | No            | Yes         | Yes          |
| `wipe`                         | Yes (PIN)                     | Yes           | Yes         | Yes          |
| `return-to-service`            | iOS 17+/tvOS 18+/visionOS 26+ | No            | No          | Yes          |
| `restart`                      | Yes                           | Yes           | Yes         | Yes          |
| `shutdown`                     | Yes                           | No            | No          | Yes          |
| `clear-passcode`               | Yes                           | No            | No          | Yes          |
| `install-app`                  | Manifest or Store id          | No            | No          | Yes          |
| `collect-security-info`        | Yes                           | No            | No          | No           |
| `refresh-applications`         | Yes (manual refresh)          | No            | No          | No           |
| `collect-activation-lock-code` | Yes (supervised)              | No            | No          | Yes          |
| `rotate-filevault-key`         | Yes                           | No            | No          | Yes          |
| `set-recovery-lock`            | Yes (Apple silicon)           | No            | No          | Yes          |
| `set-lock-screen-message`      | Yes (supervised iPhone/iPad)  | No            | No          | No           |
| `verify-recovery-lock`         | Yes (Apple silicon)           | No            | No          | Yes          |
| `start-lost-mode`              | Yes (supervised iPhone/iPad)  | No            | Yes         | Yes          |
| `stop-lost-mode`               | Yes (supervised iPhone/iPad)  | No            | Yes         | Yes          |
| `play-lost-mode-sound`         | Yes (while in Lost Mode)      | No            | No          | Yes          |
| `refresh-local-accounts`       | Yes (macOS)                   | No            | No          | No           |
| `rotate-local-admin-password`  | Yes (macOS ADE admin)         | Yes (LAPS)    | No          | Yes          |
| `fresh-start`                  | No                            | Yes (Enterprise/Education, explicit data choice) | No | Yes + approval |
| `collect-diagnostics`          | No                            | Yes (Windows 10 1903+; 24h archive) | No | Yes |
| `rotate-bitlocker-key`         | No                            | Yes (Entra/hybrid, encrypted) | No          | Yes          |
| `reset-password`               | No                            | No            | Yes         | Yes          |
| `clear-app-data`               | No                            | No            | Yes         | Yes          |
| `request-device-info`          | No                            | No            | Yes         | Yes          |
| `relinquish-ownership`         | No                            | No            | Yes         | Yes          |
| `unenroll` (endpoint)          | Yes                           | Yes           | Yes         | Android only |

The action menu is capability-driven: `GET /api/v1/tenants/:tenantId/devices/:id` returns an
`actions` array for the device. The API rejects an action that is not in that list, so a
Windows device never accepts `sync` (it has no push channel; changes are applied at the next
SyncML poll) and an unenrolled device accepts nothing. The list is derived from the platform,
the enrollment status, reported action capabilities, the OS build/edition, join state and the
effective LAPS policy. A Windows Pro or Home device does not advertise Fresh Start; a device
that has not reported its build does not advertise diagnostics; and a device without an
encrypted Entra/hybrid join does not advertise BitLocker rotation. The rejection names the
missing prerequisite instead of queueing a command that can never run.

Windows LAPS and BitLocker reveal are not device actions: they are device-scoped reads that
require `devices.recovery_key`, a fresh step-up and a reason. Every reveal is audited.
BitLocker keys are listed and fetched from Microsoft Entra ID (they are not collected by an
agent); Windows LAPS passwords are read from the tenant's Entra-backed store. See
[Windows](/platforms/windows/) for prerequisites and limits.

Commands are recorded with a lifecycle and a delivery deadline:

| Status       | Meaning                                                                            |
| ------------ | ---------------------------------------------------------------------------------- |
| `queued`     | Waiting for the device's next check-in.                                            |
| `sent`       | Handed to the device; waiting for its result.                                      |
| `accepted`   | The device acknowledged an asynchronous command and is processing it. Never re-delivered. |
| `deferred`   | The device answered `NotNow` (for example while locked). Retried every 10 minutes. |
| `succeeded`  | Terminal. Reported by the device, or reconciled from the state it reported.        |
| `failed`     | Terminal. Reported by the device, or reconciled from the state it reported.        |
| `expired`    | The deadline passed before the device ran it.                                      |
| `superseded` | A newer command made it obsolete (a wipe supersedes a pending lock).               |
| `cancelled`  | The device left management before delivery.                                        |

| Command                           | Delivery deadline |
| --------------------------------- | ----------------- |
| Lock, clear passcode              | 15 minutes        |
| Restart, shutdown                 | 30 minutes        |
| Security info, device information | 24 hours          |
| ADE setup commands                | 24 hours          |
| App install                       | 24 hours          |
| Installed-application inventory   | 7 days            |
| Erase                             | 7 days            |

An expired command is never delivered and never retried, so a lock queued three weeks ago
on an offline laptop does nothing when the device finally appears. The deadline is returned
as `expiresAt` by `GET /api/v1/tenants/:tenantId/devices/:id/commands`, alongside a
`statusLabel` for the lifecycle and the command's target `locURI` when it has one
(Windows policy and inventory commands always do).

Windows policy `Replace`/`Delete` commands and inventory `Get` requests are stored in the
same command history as imperative actions, with a stable row id per OMA-URI, so a device
status can always be matched to the command that caused it. Because those rows are derived
from device state rather than operator work, daily maintenance prunes them after 30 days
by default, independently of the 90-day terminal-command window. Pass
`windowsCommandRetentionDays` to `runMaintenance` to change the window; `0` keeps the rows
indefinitely. Pruning only removes delivery bookkeeping: if a setting needs to be delivered
again later, the deterministic id means the new row reuses its identity.

Queueing is idempotent: a request identical to one already queued or in flight on the same
device returns that command with `deduplicated: true` instead of inserting a second one.
Queueing a wipe supersedes every other pending action - including an earlier wipe, which is
why double-clicking **Erase** leaves exactly one erase queued - and a newer lock replaces
the previous lock PIN.

### Return to Service

`return-to-service` erases an iPhone, iPad, Apple TV or Apple Vision Pro and lets it enrol
itself again. Apple does not support Return to Service on macOS, and Mattrax refuses the
action there with an explanation instead of sending an erase Apple will ignore.

The erase carries:

- the device's effective **Wi-Fi profile**, so it can rejoin the network after erasing;
- the signed enrollment profile for devices that are not assigned in Apple Business Manager;
  ADE devices re-fetch their profile from Apple's ADE flow instead (the response reports
  `automatedDeviceEnrollment: true`);
- the escrowed **bootstrap token**. iOS/iPadOS/visionOS 26+ require it for Return to Service
  with app preservation, so the action refuses when the device has not escrowed one.

Before queueing, Mattrax requires an enrolled Apple device, a Wi-Fi configuration assigned to
it, and (on 26+) an escrowed bootstrap token. Missing prerequisites are reported as an
actionable `400` rather than sending an erase that cannot re-enrol. The action is recorded on
the device timeline; when the device comes back and sends its next `TokenUpdate`, Mattrax
records the completed re-enrolment.

Devices whose ADE profile sets `is_return_to_service` also send a `ReturnToService` check-in
before erasing (for example when a user triggers it from Control Center). Mattrax answers it
with the same Wi-Fi profile and bootstrap token; with no Wi-Fi policy or for an unenrolled
device it answers `Enabled: false` and the device falls back to a normal erase.

Command state is reconciled against what the device reports, so a command the device has
already satisfied does not stay `sent` forever. A reported application inventory proves
whether a delivered install landed (when the catalogue entry resolves to a bundle id); an
install that is still assigned to the device and provably missing is queued again, up to
three attempts per day. A device that unenrolls or re-enrolls closes out its old commands.

When a device re-enrols into a **different** tenant, the Apple and Windows enrollment paths
remove the previous tenant's device row and relations (commands, policies, memberships,
secrets and inventory) once that tenant has proof the hardware moved (ABM/Autopilot or a
pre-registration), instead of waiting for stale-unenrol. Identity certificates issued to the
old row are revoked, and the old tenant gets a `device.deleted` audit event. Android devices
are bound to a single Android Enterprise and are not migrated through this path, so their
old row still waits for stale-unenrol.

The same deadline applies on every platform: Windows SyncML delivers every queued command in
one session but expires or retries each row on the same rules, and Android commands are
issued directly and rely on the Pub/Sub result. The daily maintenance run expires anything
still active past its deadline (Android has no other way to close a lost result) and prunes
terminal command history older than 90 days. The audit log keeps the record after the row is
gone.

## Users

Two different things are called "users" on a device page:

- **Linked directory users** are tenant-scoped Entra/SCIM directory people associated with the device
  (`GET/PUT /devices/:id/users`). Their device-scoped settings are delivered on the device
  channel, so they affect every login on the device. The checkbox list on the device page
  edits these.
- **Apple user channels** are the logins Apple itself manages over the MDM user channel.
  They carry push credentials, declarations, profiles and per-user commands, and they exist
  only for Apple devices. Link a channel to a directory person to deliver user-scoped
  settings to that login. The device page shows each channel's binding, last check-in, push
  health and reported profile count. See
  [User-scoped policies](/reference/user-scoped-policies/).

```text
GET  /api/v1/tenants/:tenantId/devices/:id/apple-users
POST /api/v1/tenants/:tenantId/devices/:id/apple-users/:userId/action
```

`GET .../apple-users` returns `{ enrollmentMode, users }`. `enrollmentMode` is `device` for a
normal device enrollment and `user` for an Apple User Enrollment (BYOD). Each user has
`platformUserId` (Apple's opaque `UserID` or `EnrollmentUserID`), the reported short and long
names, a `binding` (`authenticated`, `enrollment` or `unbound`), push health and the profiles
the channel last reported.

Per-user actions:

| Action             | Behaviour                                                              |
| ------------------ | ---------------------------------------------------------------------- |
| `sync`             | APNs wake-up to that user's token. Rejected when no token is stored.   |
| `refresh-profiles` | Queues `ProfileList` on the user channel; the answer fills `profiles`. |

Both require the write role, not a step-up. They are refused unless the device is enrolled,
the user channel exists on _this_ device, and the tenant owns the device.

The device channel and a user channel never share a queue. A command queued for the device
is not delivered on a user check-in, and a user command is only acknowledged by the same
user's channel. Results from a user channel never overwrite device inventory.

### Selective wipe (BYOD)

A personally-owned device is never offered a full erase. **Selective wipe** removes only
organisation data:

- **Apple User Enrollment**: retirement removes the MDM profile, the managed apps and
  their data, and the organisation's key. Personal apps, photos and accounts stay.
- **Android**: deleting the Google enterprise device removes the work profile and its
  data. The personal profile is untouched.

The action requires a step-up confirmation and can be gated by a
`device.selective-wipe` four-eyes policy. If a tenant only has a `device.wipe` policy,
selective wipe inherits it so the BYOD action cannot bypass the existing wipe gate. The
action is recorded on the device timeline with `selectiveWipe: true`.

Apple User Enrollment has its own APNs token on the user channel; Mattrax wakes that
channel rather than the device channel. If no user-channel push can be sent, the request
reports a conflict (the device is already marked `unenrolling` and leaves management on
its next check-in) instead of claiming the wipe was delivered. Removed work data cannot be
recovered and the device must be enrolled again to use work apps.

## Unenroll and delete

These are different operations.

**Unenroll** asks the device to remove management. Apple, Windows and Android support it:

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/$DEVICE_ID/unenroll" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

Apple and Windows move to `unenrolling` (Android goes straight to `unenrolled`) and
certificates are revoked. Apple completes removal at its next check-in (and a device that checks in after its tenant or device row is gone
receives `410 Gone`). Windows receives an OMA-DM `Exec` on
`./Vendor/MSFT/DMClient/Provider/Mattrax/Unenroll`; while the device is `unenrolling`, the
next session also deletes the OMA-URIs that were applied, then removes the management
account. A Windows device that removes management locally reports the `1226` Generic Alert
on its next check-in, which moves it straight to `unenrolled`. Android relinquishes
ownership by deleting the device from the tenant's Android enterprise, cancels queued
commands and moves the row straight to `unenrolled`; it requires a recent step-up grant
because it erases work data.

**Delete** removes the local device row and revokes certificates. It does not wipe or
unenroll the physical device. It also permanently destroys every escrowed secret recorded
for the device: the FileVault recovery key, Activation Lock bypass code, Recovery Lock
password, managed local administrator password and bootstrap token are rows in the
`device_secret` table. BitLocker recovery keys live in Microsoft Entra ID; Mattrax stores
only key metadata and a sealed copy after a reveal (`device_bitlocker_key`). All local rows
use cascading foreign keys. A Windows LAPS password is not included in the handover archive
and does not block deletion: it is re-readable from Microsoft Entra ID. The handover archive
includes every active BitLocker key that is cached locally; uncached keys stay in Entra. There is no grace period, recycle bin or
undo. If the hardware is leaving your organisation, hand it over first when a local-only
secret such as a FileVault key or BitLocker key may still be needed.

```bash
curl -X DELETE "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "ids": ["device_id"] }'
```

Bulk delete accepts a JSON body and returns per-device results.

### Hand over a device

Hand over a device before deleting it whenever its escrowed secrets may still be needed
after the lease ends or the hardware is replaced. One request exports one device or a
batch of up to 500 and writes a single sealed archive to object storage:

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/handover" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "x-mattrax-step-up: $STEP_UP_GRANT" \
  -H "Content-Type: application/json" \
  -d '{
    "ids": ["device_id"],
    "passphrase": "a long passphrase only you know",
    "reason": "Lease returned to IT"
  }'
```

The response contains `id`, `filename`, `expiresAt`, `deviceCount`, `secretKinds`
and a single-use `downloadToken`:

```bash
curl -o handover.json \
  "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/devices/handover/$ARCHIVE_ID/download?token=$DOWNLOAD_TOKEN" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

The download works once and the signed link expires after 15 minutes. The first
successful read marks the archive downloaded; daily maintenance then removes the object
and row. It also removes objects and rows whose `expiresAt` passed without a download.
A deployment that runs maintenance without object storage must configure an R2 lifecycle
rule on the `handovers/` prefix instead. The archive is a JSON envelope sealed with the
passphrase:
PBKDF2-HMAC-SHA256 with a random salt and 600,000 iterations derives an AES-256-GCM key,
and the envelope is versioned (`version: 1`) so the format can change later. The
passphrase, and every secret value, are never written to MySQL, the audit log, device
lists, CSV exports, webhooks or tenant exports.

Once decrypted, the archive contains the tenant name and creation time, and for each
device its internal id, name, serial, asset tag, notes and only the secret kinds that
device actually had:

```json
{
  "format": "mattrax.device-handover",
  "version": 1,
  "createdAt": "2026-11-23T09:00:00.000Z",
  "tenant": { "id": "tenant_id", "name": "Acme" },
  "devices": [
    {
      "id": "device_id",
      "name": "Reception Mac",
      "serial": "C02XXXXXXX",
      "assetTag": "AST-1042",
      "notes": "Front desk",
      "secretKinds": ["filevault_recovery_key", "local_admin_password"],
      "secrets": {
        "filevault_recovery_key": "AAAA-BBBB-CCCC-DDDD",
        "local_admin_password": "generated-password"
      }
    }
  ],
  "secretKinds": ["filevault_recovery_key", "local_admin_password"]
}
```

The export needs the `devices.handover` permission, the `device-handover` step-up
action and a reason of at least five characters. Both the export and the download are
audited per device as `device.handover_exported` and `device.handover_downloaded`,
with the archive id and secret kinds but never a value. Both events appear on each
device's timeline.

The reason is trimmed and truncated to 500 characters before it reaches the audit log.
The download is an authenticated GET whose signed token travels in the query string, so
reverse proxies, browser history and request logs can record the URL. The token is
single-use and expires after 15 minutes, and the endpoint still requires the caller's
session and `devices.handover` permission; do not paste the URL into tickets or chat.
Filenames include a short archive id so two handovers on the same day do not collide.

Deleting a device that still holds escrowed secrets is refused with a clear explanation
when the caller lacks `devices.handover`; the dashboard disables the delete button and
offers the handover export instead. For hardware disposal the handover archive is the
supported path, so keep both the file and the passphrase. Mattrax cannot reopen it for
you. A **cutover export** is a different operation: it is gated by `tenant.export` plus
the cutover step-up and embeds every `device_secret` (and the SCEP CA) in its own
passphrase-sealed archive for migration to another deployment. Handover does not replace
or change cutover, and cutover is not a device-disposal record.

### Opening a handover archive

The file is a JSON envelope with these fields:

| Field                   | Meaning                                                                                      |
| ----------------------- | -------------------------------------------------------------------------------------------- |
| `version`               | Envelope format version. Currently `1`; readers must reject versions they do not understand. |
| `kdf.name` / `kdf.hash` | `PBKDF2` / `SHA-256`.                                                                        |
| `kdf.iterations`        | `600000` in archives Mattrax writes. Readers reject anything below `100000`.                 |
| `kdf.salt`              | Standard base64, 16 random bytes, unique per archive.                                        |
| `cipher.name`           | `AES-GCM` with a 256-bit derived key.                                                        |
| `cipher.iv`             | Standard base64, 12 random bytes, unique per archive.                                        |
| `ciphertext`            | Standard base64 AES-GCM ciphertext including the authentication tag.                         |

AES-GCM authenticates the header with the additional authenticated data (AAD) string
`mattrax-passphrase-envelope:v1`. Do not change the version/AAD together: a mismatch is
indistinguishable from a wrong passphrase.

Decrypt locally; the passphrase never has to leave the operator's machine:

```bash
# Prefer a passphrase file or the environment so the secret stays out of shell history.
mattrax devices handover decrypt handover.json --passphrase-file ./passphrase.txt -o handover.decrypted.json
```

The command also opens `mattrax.cutover` archives. The two formats remain distinct on
purpose: cutover has a typed payload schema, a manifest and payload/ciphertext digests
that the import path validates, while a handover document is a disposal record with no
import path. Both use PBKDF2-HMAC-SHA256 with 600,000 iterations and AES-256-GCM.

A fixed test vector for the envelope (passphrase `mattrax-test-vector-passphrase`) is
exercised by `apps/cli/src/handover.test.ts`:

```json
{
  "version": 1,
  "kdf": {
    "name": "PBKDF2",
    "hash": "SHA-256",
    "iterations": 600000,
    "salt": "FDBLTH8GFKKKV96LErlAxA=="
  },
  "cipher": { "name": "AES-GCM", "iv": "TmbgporKfT9oXc4x" },
  "ciphertext": "eLaH9yyGPJizYHlwXgvEa2I8Jx6pKlsUe2aMopY/8FCKwwepgplhFqDswBpysIFvHEcc0P56R5YgHyVTX/hI0++4yvIVOuGI4z8LeVc="
}
```

It decrypts to `{"format":"mattrax.device-handover","version":1,"devices":[]}`.

## Pre-registration

Pre-register devices before they enroll to set a name, asset tag, notes and group:

```csv
serial,name,asset_tag,group,notes
C02XXXXXXX,Reception Mac,AST-1042,Macs,Front desk
```

1. Open **Settings → Enrollment → Pre-registered devices** and choose **Import CSV**.
2. Map or confirm the columns.
3. Review per-row issues and import.

Limits: 1,000 rows, RFC 4180 parsing. Header aliases are accepted (`serial_number`,
`device_name`, `asset`, `group_name`, `note`). Group names are matched case-insensitively
and must be unambiguous; prefer group ids for API imports.

Pre-registrations are consumed by Apple `Authenticate` using the serial. Windows
enrollment has no serial, and Android does not consume them.

API:

```text
GET    /api/v1/tenants/:tenantId/device-pre-registrations
POST   /api/v1/tenants/:tenantId/device-pre-registrations/import
DELETE /api/v1/tenants/:tenantId/device-pre-registrations/:id
DELETE /api/v1/tenants/:tenantId/device-pre-registrations
```

## Scripts and the device timeline

The device page's activity feed includes every script run. A terminal run writes
`script.run_completed` or `script.run_failed` with the script name, trigger, status, exit
code, duration and timeout flag. Output is never copied into the timeline; open the script's
run history to read, copy or download it.

Create and assign scripts in **Scripts**. Apple devices receive them as
`com.mattrax.script` profiles executed by `mattraxd`; Windows uses the same binary
because Windows MDM has no arbitrary-script CSP; Android is unsupported. See
[Scripts](/manage/scripts).

## Health

`GET /api/v1/tenants/:tenantId/device-health` returns fleet counts. The detail endpoint
returns reasons and a level. Health is derived, not a compliance policy. See
[Apple security](/platforms/apple/security) for the reason list.

## Next

- [Groups](/manage/groups)
- [Policies](/manage/policies)
- [Applications](/manage/applications)
- [Scripts](/manage/scripts)
