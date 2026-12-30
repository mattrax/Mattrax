# Groups and policy targeting

Status: draft. Issues: #580 (group references in rules), #574 (partly: groups are what scoping will later build on). Follow-ups: [device users](README.md) (plan 2), [directory](README.md) (plan 3), [device state](README.md) (plan 4).

## Problem

Every device in a tenant gets every policy whose conditions it matches (`docs/policies/index.md`, "Who gets a policy"). An administrator can't give FileVault settings only to the finance team's Macs, try a policy on three pilot devices, or keep a Wi-Fi password off devices that shouldn't have it.

That last case is a leak today. Android devices receive the whole tenant manifest, every declaration in full, and decide for themselves which ones apply (`http/management/device.rs`, `android_deploy.rs`). Every Android device holds every Android policy in the tenant.

Conditions are also split by platform:

- **Apple:** `conditions: {os, os_version}` on the `policies:` entry, checked by the server (`apple_deploy.rs::build_manifest`).
- **Android:** `conditions:` inside the policy file, checked by the device.
- **Windows:** none.

AGENTS.md already defines a group ("set of devices or users; decides which policies and software apply"), but no code implements it.

## Goals

- One way to say which devices a policy is for, the same on every platform, written in the tenant repository.
- A device only receives the policies that apply to it.
- Rules about who a device belongs to (its user, its serial number) never reach the device.
- Rules about the device's own state (OS, version, model) are evaluated on the device wherever the platform allows. A policy then starts or stops applying straight after an OS update, without waiting for a check-in.
- Administrators can see which groups a device is in, why each policy does or doesn't apply, and who is in a group.
- Later plans add user-scoped delivery (plan 2) and directory facts such as claims and SCIM groups (plan 3) without changing this design.

## Non-goals

- User-scoped delivery: the macOS user channel, Shared iPad, Windows `./User/`. Plan 2.
- Matching IdP claims or directory groups. Plan 3.
- Resolving one setting set differently by two policies. See [Open questions](#open-questions).
- Staged rollouts (#1088) and scope tags for delegated administration (#574). Both can be built on groups later.

## Configuration

```yaml
# mattrax.yaml
groups:
  it-staff:
    match:
      - user: { provider: entra, email_domain: it.acme.com }
  pilot:
    match:
      - serial_number: [C02X1ABCD, C02X2ABCD]
      - user: { provider: entra, email: [ada@acme.com] }
      - group: it-staff
  finance-macs:
    match:
      - os: macos
        os_version: ">= 14"
        user: { provider: entra, email_domain: finance.acme.com }
    exclude: [loaners]
  loaners:
    match:
      - shared: true

policies:
  - path: policies/apple/filevault.apple.yaml
    groups: [finance-macs, pilot]
    exclude: [loaners]
  - path: policies/apple/sonoma-only.mobileconfig
    conditions:
      os: macos
      os_version: ">= 14"
  - policies/android/baseline.yaml
```

### Rules

The shape follows `tenant.access`: a list means "any of", and the fields of one entry mean "all of".

- `groups.<name>.match`: a list of **matchers**. A device is in the group when any matcher matches and no group in `exclude` matches.
- A **matcher** is a map of fact to constraint. It matches when every constraint holds.
- A policy entry has three optional fields:
  - `groups`: the policy applies to devices in any listed group. Without `groups`, it applies to every device, which is today's behaviour.
  - `exclude`: devices in any listed group never get the policy. Exclusion always wins.
  - `conditions`: one inline matcher, ANDed with the result. This replaces today's Apple `conditions` (same keys, so existing entries keep working) and the `conditions:` block inside Android policy files.
- Group names match `^[a-z0-9][a-z0-9_-]{0,62}$`. `all` is reserved.

### Facts

| Fact | Constraint | Platforms | Evaluated |
| --- | --- | --- | --- |
| `platform` | `apple`, `android`, `windows`, or a list | all | server |
| `os` | `macos`, `ios`, `ipados`, `tvos`, `visionos`, `android`, `windows`, or a list | all | device where possible |
| `os_version` | version constraint, `">= 14, < 18"` | all | device where possible |
| `model` | list of model identifiers (`Mac15,3`, `Pixel 8`) | all | device where possible |
| `supervised` | bool | Apple | device where possible |
| `management_mode` | `fully_managed`, `work_profile`, … | Android | device |
| `sdk_int` | integer constraint | Android | device |
| `capabilities` | list, all must be present | Android | device |
| `serial_number` | list | all | server, always |
| `shared` | bool: the device has no enrolling user | all | server, always |
| `user` | `{provider, subject?, email?, email_domain?}`. `subject` and `email` take a value or a list. | all | server, always |
| `group` | group name, or a list (any of) | all | expanded before evaluation |

The `user` matcher has the same fields as a `tenant.access` entry, minus `roles` and `claims`, and shares its matching code (see [Implementation](#implementation)). In this plan it matches the device's **enrolling user**: the `EnrolledUser` already recorded from the authenticated enrollment sign-in (Apple profile download, Android handoff). `provider` is the tenant provider's `id` or `mattrax`, and it is compiled to the provider's natural identity, as access entries are. Plan 3 adds `claims` and directory groups to the same matcher.

A fact that doesn't exist on a device's platform is false, not unknown, because it will never be reported. `sdk_int: ">= 30"` is false on a Mac. That's what lets one group span platforms.

A policy entry's `conditions` may only use facts that exist on that policy's platform. Using any other fact is a validation error, because it's always a mistake. Groups may mix facts from different platforms.

## How it works

### One expression, split at deployment time

Validation expands each policy entry into one boolean expression, its **target**:

```
target = (any of groups, or true) AND conditions AND NOT (any of exclude)
group  = (any of match) AND NOT (any of group.exclude)
```

`group:` references are inlined. Validation rejects cycles and reports the path (`pilot → it-staff → pilot`). After `NOT` is pushed down to the leaves, the target is in negation normal form over **atoms**: one fact and one constraint each.

Facts fall into two classes:

- **Identity facts** (`serial_number`, `shared`, `user`, and plan 3's claims and directory groups) are always evaluated on the server and never leave it.
- **Device facts** (`os`, `os_version`, `model`, `supervised`, `management_mode`, `sdk_int`, `capabilities`) are evaluated on the device when the platform can, and otherwise on the server from what the device last reported. `platform` is always known to the server, so it is folded away there.

For each device, the server **partially evaluates** each target: it substitutes the device's identity facts and platform and simplifies the result. Three outcomes are possible:

| Residual | Meaning | What the device receives |
| --- | --- | --- |
| `false` | The policy doesn't apply | Nothing. The policy isn't in the manifest. |
| `true` | The policy applies | The policy, unconditionally |
| An expression over device facts | The device decides | The policy, plus the residual compiled to the platform's predicate |

So the device only learns that "this policy applies when the OS is at least 14". It never learns that the policy is for finance users, or for one serial number. Two devices whose identity facts give the same residuals get the same manifest, so manifests are still shared across devices.

### Truth values

Evaluation is three-valued: true, false and unknown. A device fact the device hasn't reported yet is unknown, and so is a server-evaluated fact before its first report. `NOT unknown` is unknown. A policy is delivered only when its target is **true**. This is the same rule as today's "a policy with `os_version` doesn't apply until the device reports its version", and it means an unknown fact never slips a device past an `exclude`.

Identity facts are never unknown:
- A device with no enrolling user has `shared: true`, and every `user` atom is false.
- Every device reports its serial number at enrollment.

Devices that evaluate their own residual always know their own facts.

### Per platform

**Apple.** All Apple policies are already delivered as declarations through `apple_dm_policy::management_set`, with one activation (`app.mattrax.activation`) covering every configuration. Instead, `management_set` groups configurations by residual and emits one `com.apple.activation.simple` per distinct residual:
- an unconditional activation for `true` residuals, and
- one activation with a `Predicate` for each distinct device-fact residual.

The predicate is compiled to Apple's NSPredicate syntax over status items:

| Fact | Status item |
| --- | --- |
| `os` | `device.operating-system.family` (with `device.model.family` to tell iPad from iPhone) |
| `os_version` | `device.operating-system.version` |
| `model` | `device.model.identifier` |

The mapping is checked against Apple's status schema (`apple/device-management`, `declarative/status`). A fact with no status item, such as `supervised` if none exists, is evaluated on the server from `AppleFacts`.

NSPredicate compares strings, not versions. `os_version` constraints compile to `MATCHES` regular expressions over the dotted components. A property test checks that the regular expression agrees with `VersionConstraint::matches` on every version. The activation's identifier is derived from the residual's hash, so it stays stable across deployments while the residual is unchanged.

`build_manifest` already runs per device on the server, so the per-device step is cheap: it takes the target and the device's identity facts instead of `conditions`.

**Android.** The deployment still compiles every declaration once and stores them content-addressed. The sync handler in `http/management/device.rs` now builds the device's manifest: the declarations of every policy whose residual isn't `false`, with each activation's `conditions` replaced by the residual. That manifest is written to `android/manifests/{token}.json` if it isn't already there. Writes are idempotent and content-addressed, and devices with the same residuals share it. This way the next sync's `load_manifest` finds the device's previous token, and syncs don't become full resyncs.

Android `Conditions` today is a flat AND of constraints. It becomes the same expression (`all`, `any`, `not`, atoms) in `android-dm-policy::conditions`, and `evaluate_declarations` evaluates it. This changes the declaration format, so the agent reports a capability (`predicates`). For a device without that capability, the server evaluates the residual itself from the device's last reported facts, as it does for Windows, and sends unconditional declarations.

The `conditions:` block inside Android policy files is removed, and the condition goes on the `policies:` entry instead. No release has shipped yet (#1165), so this is a straight error with a message that names the new location. There's no deprecation period.

**Windows.** OMA-DM and WinDC have no device-side predicates, so the server evaluates the whole target in each session from the facts the device reports in that session. Windows enrollment doesn't exist yet. This plan defines `WindowsPolicy` targets so that delivery picks them up when it does.

### When membership changes

- **A deployment is approved:** devices are woken as they are today. Each recomputes its manifest from the new targets.
- **A device reports new facts:** a fact the device evaluates itself needs nothing from the server: Apple re-evaluates activations when a referenced status item changes, and the Android engine re-evaluates on each fact change. For a fact the server evaluates, the server recomputes on the same check-in.
- **Identity facts:** in this plan they only change through a new deployment. The enrolling user and the serial number are fixed for an enrollment. Plan 3 adds directory changes, which will need to wake the affected devices.
- **Leaving a group:** the policy disappears from the manifest, and the device removes it the same way it does today when a policy is deleted.

### Validation

These checks are pure and run in both `mttx validate` and the server's validation of a deployment:

- Every name in `groups`, `exclude` and `group:` exists.
- There are no cycles, and the error shows the path.
- `match` is not empty.
- `user.provider` names a provider in `tenant.providers`, or `mattrax`.
- Fact names and constraint types are known. Version constraints parse.
- A policy entry's `conditions` only use facts from that policy's platform.
- The fully expanded target of any one policy has at most 4,096 atoms. Deep `group:` nesting is allowed, but this bounds the cost of partial evaluation per sync.
- Serial numbers are compared case-insensitively. Emails and email domains are compared as `tenant.access` compares them.

## Seeing membership

| Surface | What it shows |
| --- | --- |
| `GET /api/v1/tenants/:tenant/devices/:device` | Adds `groups` (names) and `policies`: each policy's source and status (`applies`, `doesnt_apply`, `device_decides`, `waiting`). A reason comes with each status: the group or `conditions` that matched, the group that excluded the device, the residual the device evaluates, or the facts it's waiting for. |
| `GET /api/v1/tenants/:tenant/groups` | The groups in the active deployment, with their rules as written. |
| `GET /api/v1/tenants/:tenant/groups/:group/members` | Devices, paged with the same cursor and limit as `listDevices`. Each has `member: true \| false \| device_decides` and, for `device_decides`, the expected answer from the device's last reported facts. |
| Web UI | A groups page that lists the groups and opens one to show its rules and members. The device page gets a "Groups and policies" section built from the device detail. |
| `mttx` | `mttx groups list`, `mttx groups members <group>` and `mttx devices get` show the same data. |

All three endpoints need `devices:read`. Membership is computed when the request is made: the server loads the active deployment's targets once and evaluates each device in the page. Reading membership changes nothing and returns no sensitive material, so it records no audit event. Changes to groups are recorded as deployments, which are already audited.

A members request evaluates every device in the tenant to fill a page, which is fine for tens of thousands of devices. If that ever becomes slow, cache the evaluation in memory keyed by deployment and device version.

## Implementation

### New crate: `crates/core/targeting` (`mttx-targeting`)

A pure crate with no I/O, below `config-schema` and the protocol crates.

- `Fact`, `FactClass` (`Identity` or `Device`) and `Constraint`: a value set, a version constraint, an integer constraint or a bool.
- `VersionConstraint` and `Version` move here from `apple-dm-policy` and `android-dm-policy`, which both have a copy today, and both protocol crates re-use them.
- `Expr`: `All(Vec<Expr>) | Any(Vec<Expr>) | Not(Box<Expr>) | Atom(Atom) | True | False`.
- `Truth`: `True | False | Unknown`, with Kleene `and`, `or` and `not`.
- `Groups::compile(&BTreeMap<GroupName, GroupSpec>) -> Result<Groups, Vec<Issue>>`: name checks, reference checks, cycle detection and expansion.
- `Target::compile(groups, entry) -> Result<Target, Vec<Issue>>`: the expanded, NNF, simplified expression with the atom limit.
- `IdentityFacts { platform, serial_number, user: Option<UserFacts> }`, where `UserFacts { provider_identity, subject, email }`.
- `Target::residual(&IdentityFacts) -> Expr`. Partial evaluation that never leaves an identity atom in its output.
- `Expr::evaluate(&dyn DeviceFactSource) -> Truth`, used by the server for Windows and for devices that can't evaluate their residual, and by the membership endpoints.
- `Explanation`: what decided a target for a device, for the API.

### `config-schema`

- Add `groups: BTreeMap<GroupName, GroupSpec>` to `SourceConfig` and `ResolvedConfig`.
- Add `groups`, `exclude` and `conditions: Option<Matcher>` to `PolicySpec` and to each resolved policy type.
  - `ApplePolicy.conditions` becomes `Option<Matcher>`.
  - `AndroidPolicy` and `WindowsPolicy` gain the three fields.
- `Matcher` is a map with typed known keys and `deny_unknown_fields`. Its JSON Schema comes from the same type, so #1155 gets it for free.
- The `user` matcher and the identity part of `AccessEntry` share one `IdentityMatcher` type. Access compiles it into `CompiledEntry`; targeting compiles it into atoms. One matching function, `IdentityMatcher::matches(&UserFacts)`, serves both, so `tenant.access` and groups can't drift apart.

### Protocol crates

- **`apple-dm-policy`:** `management_set` takes `(ManagedPolicy, Expr)` pairs and emits activations per residual. Add `predicate::compile(&Expr) -> Option<String>`, which returns `None` if any atom has no status item; the caller then evaluates on the server. Delete `PolicyConditions` and `DeviceFacts::matches`.
- **`android-dm-policy`:** `Conditions` becomes the expression type. `predicates_disjoint` is kept for device-fact atoms only, and identity atoms count as possibly overlapping (see [Open questions](#open-questions)). `DeviceFacts` gains `model`. Remove `conditions` from `PolicyDocument`.
- **`android-dm-declarations`:** the activation and management declarations carry the expression. Add `Manifest::for_residuals(&CompiledPolicySet, &BTreeMap<PolicyId, Expr>) -> (Manifest, Vec<Declaration>)`.
- **`android-dm-engine`:** evaluate the expression, and report the `predicates` capability.

### Server

- **`deploy/apple_deploy.rs`:** store each policy's `Target` in the Apple bundle in place of `conditions`. `build_manifest` builds `IdentityFacts` from the device and computes residuals.
- **`deploy/android_deploy.rs`:** store targets with the compilation.
- **`http/management/device.rs`:** build the per-device manifest, write it if missing, and diff against the device's manifest as today.
- **`deploy/windows_deploy.rs`:** store targets next to `windows_bundle`.
- **Membership:** the functional core takes `(&Targets, &Device) -> DeviceTargeting`. Two shells call it: the device detail handler, and a paged members handler that reads devices from the depot.
- **No depot migration** for targeting. Android `facts` JSON gains `model`.
- **API types** in `crates/api/api` (`DeviceDetail.groups`, `DeviceDetail.policies`, `Group`, `GroupMember`), with generated client types for the web UI and `mttx`.

### Tests

- **Partial evaluation is sound:** for every target, identity facts and device facts, `residual(identity).evaluate(device) == target.evaluate(identity ∪ device)` under Kleene logic (`tear-pbt`, in `mttx-targeting`).
- **Identity never leaks:** for every target and identity facts, the residual contains no identity atom.
- **Exclusion is safe:** when a device fact is unknown and an excluding group depends on it, the target is never true.
- **Expansion terminates:** validated groups expand to the same expression regardless of map order. Every cycle is rejected with a path whose first and last names are the same.
- **Compiled predicates agree with the evaluator:**
  - For Apple, version regexes agree with `VersionConstraint::matches`, and the NSPredicate output round-trips through a small parser of the subset we emit.
  - For Android, the engine's evaluator agrees with `Expr::evaluate`.
- **Shared matcher:** `IdentityMatcher` gives the same answer for an access entry and for a group atom built from the same fields.
- **Simulator safety property** (`crates/testing/sim`): no device ever holds a declaration for a policy whose target, evaluated on that device's facts at that moment, is false. Today's Android behaviour fails this property, which is the leak.
- **Simulator liveness property:** after a deployment is approved and the device checks in, its manifest is exactly the policies whose target is true or device-decided.

## Edge cases

- **Group renamed:** the group is a new one. Policy identity is the policy's path, so policies don't move. Devices just see residuals recomputed.
- **Group referenced but deleted:** validation error.
- **Empty group:** valid. The policy applies to no devices. The members endpoint shows zero, which is the signal.
- **Device in no group with `groups` set:** gets nothing from that policy.
- **Shared device and `user` rules:** `user` atoms are false and `shared` is true, so `exclude: [some-user-group]` doesn't exclude shared devices.
- **Same serial number on two devices:** this happens after a re-enrollment. Each device record evaluates on its own; the old one is unenrolled.
- **Provider removed from `tenant.providers`:** a validation error while any group still references it. A device enrolled through a provider no longer listed keeps its `EnrolledUser`, and `user` atoms naming other providers are false for it.
- **Apple device without a status item** used in a residual: the server evaluates that residual from `AppleFacts`. The policy then changes at the next check-in, not instantly.
- **Old Android agent** without `predicates`: the server evaluates the residual, as described above.
- **Hand-edited old Android policy file with `conditions:`:** validation error that points at the `policies:` entry.
- **Very large serial lists:** this is the expected way to list devices by hand, and it costs one atom per group. Sets are kept as sets, so evaluation is a lookup.

## Open questions

- **Settings conflicts** (#1149). Two policies that both apply to a device can set one setting differently. Android today blocks the deployment unless the two policies' conditions are provably disjoint, and the engine fails both declarations at runtime. With groups, the server usually can't prove that two identity rules are disjoint. Until the conflict design is done, identity atoms are treated as possibly overlapping. That keeps today's behaviour, and it will block some configurations that are really disjoint. Apple has no conflict detection at all. The direction to explore is: settings conflict, not policies; definitions declare how values combine (most restrictive, union, exclusive); and device state reports which policy won.
- **Apple `supervised`:** is there a status item for it? If not, it's evaluated on the server.
- **Apple status items for `os`:** do they tell `ios` from `ipados` reliably, or does it need `device.model.family`?