# Policy catalogue

The policy designer on `/designer` and in the dashboard reads static catalogue files. Apple
and Android ship as one file each; Windows is split so browsing does not download the whole
dataset.

The catalogue also powers the CIS benchmark templates. See
[CIS benchmark templates](/reference/cis-templates) for the template format, coverage and
regeneration commands.

## What ships

| File                            | Size    | Loaded when                            |
| ------------------------------- | ------- | -------------------------------------- |
| `manifest.json`                 | ~240 KB | On every designer mount                |
| `apple.json`                    | ~2.2 MB | Apple tab opened                       |
| `android.json`                  | ~270 KB | Android tab opened                     |
| `windows/index.json`            | ~150 KB | Windows tab opened                     |
| `windows/<collection-key>.json` | ~20 KB  | A collection is selected or referenced |
| `windows/search.json`           | ~6.9 MB | First non-empty Windows search         |
| `windows/admx.json`             | ~470 KB | First ADMX import                      |
| `third-party-apps.json`         | ~17 KB  | Third-party apps section               |

`windows/index.json` holds one summary per collection: `id`, `key`, `name`, `identifier`,
`group`, `kind`, `surface`, `deprecated`, `minOs`, `propertyCount`.

The uncompressed Windows payload is about 20 MB in total, but a browse-and-configure visit
transfers roughly 150 KB plus a few tens of kilobytes per collection. The search index is
fetched once per session and is never requested for browsing.

## Regenerating

The catalogue is generated from the vendors' published schemas; never hand-edit anything
under `apps/web/public/catalog/` or `data/catalog/`.

```bash
pnpm catalog:sync
```

The command downloads and normalises all three sources, writes `manifest.json`,
`apple.json` and `android.json` into `apps/web/public/catalog/`, writes the raw Windows
catalogue to `data/catalog/windows.json`, then splits Windows into the files the designer
loads. The whole run needs network access; the committed catalogue sources mean the app and
its build do not.

| Platform | Source                                                                                                           | Format |
| -------- | ---------------------------------------------------------------------------------------------------------------- | ------ |
| Apple    | [`apple/device-management`](https://github.com/apple/device-management) (`release`, MIT)                         | YAML   |
| Android  | [Android Management API discovery](https://androidmanagement.googleapis.com/$discovery/rest?version=v1)          | JSON   |
| Windows  | [`royklo/IntuneSettingsCatalogData`](https://github.com/royklo/IntuneSettingsCatalogData) (Microsoft Graph data) | JSON   |

The adapters live in `apps/web/scripts/catalog-sync/`. See
[Catalogue sources](/reference/catalogue-sources) for why these sources were chosen and
the licensing caveats around the generated data.

## Third-party applications

`third-party-apps.json` is a curated, hand-reviewed catalogue (not produced by
`catalog:sync`) of common applications and their managed settings. The designer's
**Third-party apps** section offers the entries that document the active platform:

| Platform | Compiles to                                                                    |
| -------- | ------------------------------------------------------------------------------ |
| Apple    | `com.apple.ManagedClient.preferences` with the app's preference domain (macOS) |
| Windows  | Policy CSP `Replace` nodes for the Chrome/Edge ADMX settings                   |
| Android  | `applications[].managedConfiguration` in the Managed Google Play policy        |

Each entry names its vendor sources in `sources`. Adding an application means editing that
JSON file and extending `thirdPartyApps.test.ts`; no designer code is duplicated per app.

iOS managed app configuration is not part of this catalogue: the templates target macOS
managed preferences, Windows CSP and Android managed configuration.

## ADMX imports

Administrators can import a vendor Administrative Template instead of finding the OMA-URI by
hand. The Windows tab's **ADMX templates → Import** flow accepts a `.zip` containing the
template, or an `.admx` and its matching `.adml` (the pair is matched by base name, so
`chrome.admx` finds `en-US/chrome.adml`). Everything is parsed in the browser; the files are
never executed.

The importer distinguishes two paths:

| Template | Delivery |
| -------- | -------- |
| **Microsoft in-box** (`namespace` starts `Microsoft.Policies.`) | Matched by policy name and class to the catalogue entry that already exists. No upload is needed. |
| **Third-party vendor** | The ADMX is ingested with the Policy CSP, then its policies are configured. |

### OMA-URI scheme

In-box Microsoft policies are written to the URI the catalogue already carries:

```
./Device/Vendor/MSFT/Policy/Config/<area>/<PolicyName>
```

Most areas are `ADMX_<name>`; some templates Windows exposes directly under an area such as
`DeviceInstallation` or `InternetExplorer`.

Vendor templates have no catalogue area. The ADMX text is first installed with:

```
./Device/Vendor/MSFT/Policy/ConfigOperations/ADMXInstall/<AppName>/Policy/<FileId>
```

`<AppName>` comes from the ADMX namespace (its last segment, sanitised), and `<FileId>` from
the file name. The setting itself is then written to:

```
./Device/Vendor/MSFT/Policy/Config/<AppName>~Policy~<Category>~<Category>/<PolicyName>
```

or the `./User/` root for a `class="User"` template. `<Category>~<Category>` is the
`parentCategory` chain from the template, root first.

Both paths send the same payload:

```xml
<enabled/>
<data id="ElementId" value="2"/>
<data id="ListElement" value="one&#xF000;two"/>
```

A disabled policy sends `<disabled/>` and no data. The ADMX file is required on the device
for vendor policies; the ADML is display-only and is not uploaded. Microsoft blocks ingested
templates from writing to most system registry keys, which is why in-box policies must use
the catalogue entry rather than ingestion.

### Supported constructs and limits

Supported: `boolean`, `decimal`, `longDecimal`, `text`, `enum` (numeric or text values),
`list` and the deprecated `multiText`, plus ADML `text`, `checkBox`, `textBox`,
`decimalTextBox`, `longDecimalTextBox`, `dropdownList`, `comboBox`, `listBox` and
`multiTextBox` presentations.

Rejected with a visible reason: unknown element types, enum/list items without a value,
`<valueList>`, `trueList`/`falseList`, duplicate element ids, policies without a name and
by-name collisions that the namespace cannot resolve. The importer also refuses DTDs and
entity definitions (XXE), caps each file at 1 MiB and each import at 4 MiB, 500 policies and
64 zip entries.

The designer saves one device-scoped Windows configuration, so user-scoped templates are
listed but cannot be added there; use the policy editor for those.

`windows/admx.json` is generated by `pnpm catalog:split` and maps a lowercased policy name to
the catalogue area, scope and collection id. It covers both `ADMX_*` areas and the
ADMX-backed areas the catalogue groups under **Administrative Templates** (for example
`DeviceInstallation` and `InternetExplorer`). It is loaded only when the import dialog
opens.

To rebuild only the split Windows files after replacing `data/catalog/windows.json`:

```bash
pnpm catalog:split
```

The split writes `apps/web/public/catalog/windows/`, removes stale collection files and is
deterministic: collections are sorted by id, properties keep source order and no timestamps
are written. The output is generated by `pnpm web dev`, `pnpm web build` and the catalogue
test, and is not committed.

Verify an already-generated checkout without writing:

```bash
tsx apps/web/scripts/split-policy-catalog.ts --check
```

The split command accepts `--source <file>` and `--out <dir>`.

## Loader API

`apps/web/src/lib/policy-designer/catalog.ts`:

- `loadManifest()` — platform metadata and statistics.
- `loadPlatformIndex(platform)` — summaries for browse and name search.
- `loadCollection(platform, collectionId)` — one full collection, cached.
- `loadSearchIndex(platform)` — per-property search text, cached.
- `loadAdmxCatalogueIndex()` — the ADMX policy-name lookup used only by the importer.
- `searchCollections(summaries, query)` and `searchIndexProperties(index, query)`.
- `resetPlatformCache(platform)` — drop caches for retry.

Collection files replace `/` with `--` in the id
(`windows/settings/above-lock` → `windows--settings--above-lock.json`), recorded as `key`
in the index.

## Documentation links

The designer and the policy editor link each entry to the vendor's documentation.

- **Windows** uses the `source` URL the catalogue already carries per property,
  falling back to the collection's Policy CSP reference when a property has no
  source of its own. Third-party app settings are compiled from vendor data,
  not from Policy CSP, so they do not receive the generic Microsoft link.
- **Apple** has no stable URL scheme for payload and declaration types, so
  `apps/web/src/lib/policy-designer/documentation.ts` holds a curated map from
  catalogue identifiers to `developer.apple.com` pages. Types Apple documents
  more than once (for example `com.apple.MCX`) are keyed by identifier and
  collection name. Mobileconfig payloads that are not Apple payloads (for
  example `com.google.Chrome`) get no Apple documentation link.

Types missing from the curated map (legacy payloads Apple no longer documents,
custom payloads and future catalogue additions) link to
`profile-specific-payload-keys` or `devicemanagement-declarations` instead of a
guessed slug, so an unknown type never produces a dead link. Links open in a new
tab and are covered by `documentation.test.ts`.

## How selections become policies

| Selection         | Stored as                                 |
| ----------------- | ----------------------------------------- |
| Apple designer    | `mttx.apple.custom.designer`              |
| Apple declaration | `mttx.apple.declaration.d<hash>`          |
| Windows settings  | `mttx.windows.custom.<id>` OMA-URI nodes  |
| Android settings  | `mttx.android.policy.<id>` AMAPI fragment |

An imported ADMX policy is stored in the same `mttx.windows.custom.designer` configuration as
other Windows settings. Vendor templates add an `ADMXInstall` node before the policy node, so
removing the last imported policy also removes the installed template.

The designer is optional. You can upload a `.mobileconfig`, write a declaration or send a
Windows/Android configuration through the API.

## Updating the catalogue

1. Run `pnpm catalog:sync`.
2. Review the generated `data/catalog/windows.json` diff and commit it with any adapter
   changes.
3. Deploy the web Worker; the split catalogue is regenerated by the build and is part of
   its assets.

The catalogue is static. Changing it does not change existing policies until a policy is
saved with a new selection.

## Next

- [Catalogue sources](/reference/catalogue-sources)
- [Policies](/manage/policies)
- [Apple DDM](/platforms/apple/ddm)
- [Windows policies](/platforms/windows/policies)
