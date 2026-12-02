# Apps & Books (VPP)

Apple Business Manager Apps & Books provides volume licences for apps and books. Mattrax
uses a location token to sync the licence pool and assign a licence either to a device
serial or to a directory person's Apple Account.

## What you need

- An Apps & Books location token (`.vpptoken`) from Apple Business Manager.
- For device licences, devices enrolled in Mattrax with a serial number.
- For user licences, directory people with an **Apple Account**. Set the explicit Apple
  Account on the person when their Managed Apple Account (or the personal Apple Account
  registered for volume purchasing) differs from their directory email; otherwise the
  email is used. User Enrollment (BYOD) devices do not report a serial, so a user licence
  is the only way to license them.
- An APNs certificate, so installed apps can be pushed to devices.

## Upload the token

**Settings → Management → Apps & Books → Connect**, or:

```bash
curl -X PUT "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/vpp/token" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "token": "<base64 .vpptoken content>" }'
```

Mattrax accepts the raw `.vpptoken` content or the base64 sToken, normalises it and
validates it by listing assets. The token is sealed with `AUTH_SECRET`.

## Sync the licence pool

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/vpp/sync" \
  -H "Authorization: Bearer $MATTRAX_TOKEN"
```

Sync pages `GET /v2/assets`, enriches names and bundle ids from the tenant application
catalogue or ABM app metadata, and stores total, available, assigned and retired licences.
Assets that disappear from Apple are zeroed but kept for history.

Each purchased app also gets an application catalogue entry (`platform: apple`,
`source: store`, `storeId` = adamId, name and bundle id from Apple), so it can be assigned
and installed without retyping the store id. An existing entry for the same store id is
updated rather than duplicated; an entry with a different source (an uploaded build, for
example) is never rewritten.

### Automatic sync

A tenant whose token is active is synced once a day by the scheduled maintenance job, and
a token that has never synced is included on the next run. The manual endpoint above still
forces an immediate refresh. A failed automatic sync is recorded on the token row
(`status` and `lastError`) exactly like a failed manual sync, and is retried the next day.

Microsoft/Intune purchased apps are not synced. Microsoft has no public per-tenant
"purchased apps" licence API equivalent to Apple's VPP `/v2/assets`: Intune manages its own
Apple VPP tokens and reports app assignments, not a reusable licence pool. Mattrax would
have to become an Intune partner just to duplicate a pool it cannot assign from, so this is
deliberately out of scope rather than silently reported as zero licences.

## Assign and install

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/vpp/assets/$ADAM_ID/install" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "devices": ["device_id"], "groups": ["group_id"] }'
```

The response reports `assigned`, `queued`, `skipped` and `failed`.

For each eligible Apple device, Mattrax:

1. Checks the asset is device-assignable and has an available licence.
2. Associates the licence by serial.
3. Records `device_vpp_assignment` with state `assigned`.
4. Decrements the local pool.
5. Queues `InstallApplication` with `PurchaseMethod: 1` and pushes the device.

The install is not marked successful until the device reports the app in its inventory.

### Assign to directory people

User-assigned managed distribution associates the seat with an Apple Account instead of a
serial. This is the supported path for personally owned devices enrolled with User
Enrollment, which do not report a serial, and it is the only way Apple allows books to be
distributed. Link the person to their device in Mattrax if you also want Mattrax to queue
the app install; otherwise Apple still makes the licensed item available to that Apple
Account.

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/vpp/assets/$ADAM_ID/assign-users" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "users": ["user_id"], "userGroups": ["directory_group_id"] }'
```

The person's explicit `appleAccount` is sent to Apple as `clientUserId`, falling back to
their directory email when it is unset. The value is stored with the assignment, so a
later directory rename cannot orphan the seat. Mattrax:

1. Refuses a disabled person, a person with no email, or an Apple Account that already
   holds a seat of the same asset.
2. Reserves one available licence per person and associates it with `clientUserIds`.
3. Records `user_vpp_assignment` with state `assigned` once Apple reports `COMPLETE`,
   or `pending` while its event is still processing.
4. Queues `InstallApplication` on the enrolled Apple devices linked to those people and
   pushes them.

The response reports `assigned`, `pending`, `queued`, `skipped` and `failed`. A group
expands to its active members; duplicates and disabled people are not charged a seat.
When the request names `userGroups`, the groups that contained each person are recorded
as that seat's scope, so leaving every granting group returns the seat automatically. A
direct `users` assignment has no group scope and is only released when explicitly
requested, disabled, or deleted.

Seat assignment has no per-group exclusion list: selecting a directory group includes
every enabled member of that group. Exclude a person by removing their seat explicitly
(or by disabling them) rather than by adding a policy-style exclusion, which does not
affect Apps & Books scope.

### Fleet seat view

Applications → **Apps & Books** shows every licence pool for the tenant's location with
purchased, assigned, available and over-allocated seat counts, the directory people who
hold user seats, and a warning when local assignments exceed the purchased total. Apple's
reported assigned count can lag the local rows, so the view uses the larger of the two and
reports the excess separately. Availability is the stored pool capped by the unassigned
part of the purchased total (`min(storedAvailable, total - assigned)`), and retired
licences are shown rather than counted as free seats.
Apple's documented event statuses are `PENDING`, `COMPLETE` and `FAILED`. A `PENDING`
seat keeps its reservation and is settled by the scheduled Apps & Books sync; only a
terminal `FAILED` event returns it to the pool.

## Release a licence

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/vpp/assets/$ADAM_ID/release" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "devices": ["device_id"] }'
```

Release requires a revocable asset and an active assignment. It disassociates the licence,
marks the assignment `revoked` and returns the seat to the pool. It does **not** queue an
uninstall command.

An uninstall requested from the application catalogue does the reverse: the seat is
returned automatically once the device reports an application inventory that no longer
contains the app. A licence is never released on the strength of the command alone.

Release a user licence with:

```bash
curl -X POST "$MATTRAX_URL/api/v1/tenants/$TENANT_ID/vpp/assets/$ADAM_ID/release-users" \
  -H "Authorization: Bearer $MATTRAX_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{ "users": ["user_id"] }'
```

This disassociates the Apple Account with `clientUserIds: [...]`, marks the local row
`revoked` and returns the seat to the pool. It does not uninstall the app from devices.
The scheduled Apps & Books sync releases seats held by a disabled directory person and
seats whose group scope no longer contains them, so a leaver disabled by directory sync
does not keep a seat. Deleting a directory person through SCIM, or merging a duplicate
row away, releases every active seat first; a failed release aborts the delete so the
licence is never stranded. Every release is written to the audit log with the reason
(`disabled`, `out-of-scope`, `user-deleted` or `user-merged`).

## Where VPP fits with the app catalogue

- **VPP** — licensed App Store apps, assigned by device serial, installed from the licence
  pool.
- **Application catalogue** — metadata for manifest, store or uploaded apps. A store entry
  can be installed with an iTunes Store id; a manifest entry needs a manifest URL.
- **Direct action** — `POST /devices/:id/action` with `install-app` and a `manifestUrl` or
  `iTunesStoreId`.

If a VPP token exists but is inactive or has no pool, Mattrax fails closed instead of
falling back to a user-account App Store install.

## Limitations

- User assignment prefers the person's explicit Apple Account and falls back to the
  directory email. A tenant whose directory does not carry the Managed Apple Account
  address must set the Apple Account on the person before assigning a user licence.
- Books are modelled as VPP assets. A user assignment makes the title available in the
  person's Books account, but Mattrax does not queue an MDM install for a book and there
  is no book reader integration.
- Microsoft/Intune purchased apps are not synced; see above.
- Release does not uninstall the app. Use Uninstall from the application catalogue and the
  licence is returned after inventory confirms the removal.
- Apps without a serial (for example Android devices) cannot receive a VPP licence.
- VPP sync and install require a valid APNs certificate for push delivery.

## API endpoints

| Method   | Path                                                   | Purpose                 |
| -------- | ------------------------------------------------------ | ----------------------- |
| `GET`    | `/api/v1/tenants/:tenantId/vpp`                        | Token status and org    |
| `PUT`    | `/api/v1/tenants/:tenantId/vpp/token`                  | Upload a location token |
| `DELETE` | `/api/v1/tenants/:tenantId/vpp/token`                  | Remove the token        |
| `POST`   | `/api/v1/tenants/:tenantId/vpp/sync`                   | Sync assets             |
| `GET`    | `/api/v1/tenants/:tenantId/vpp/assets`                 | Licence pools           |
| `GET`    | `/api/v1/tenants/:tenantId/vpp/assignments`            | Device assignments      |
| `POST`   | `/api/v1/tenants/:tenantId/vpp/assets/:adamId/install` | Assign and install      |
| `POST`   | `/api/v1/tenants/:tenantId/vpp/assets/:adamId/release` | Release a licence       |
| `POST`   | `/api/v1/tenants/:tenantId/vpp/assets/:adamId/assign-users` | Assign user licences |
| `POST`   | `/api/v1/tenants/:tenantId/vpp/assets/:adamId/release-users` | Release user licences |

## Troubleshooting

| Symptom                        | Check                                                                   |
| ------------------------------ | ----------------------------------------------------------------------- |
| Upload rejected                | Token is a location token, not a legacy VPP token; it has not expired   |
| Install fails closed           | Asset is not device-assignable, pool is empty, or the token is inactive |
| No devices eligible            | Only enrolled Apple devices with a serial are eligible                  |
| App installed but no inventory | Run **Refresh applications** on the device                              |
| Release rejected               | Asset is not revocable or the assignment is already revoked             |

## Next

- [Applications](/manage/applications)
- [Apple security and inventory](/platforms/apple/security)
