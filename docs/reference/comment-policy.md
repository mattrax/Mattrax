# Comment policy

Comments are part of the code, not a substitute for it. A comment is justified only when it
tells a future maintainer something the code, its types and its tests cannot: why a decision
was made, which external behaviour is being accommodated, what security property is being
protected, or what constraint has no mechanical representation.

This reference records the repository-wide audit for issue #1054 and the policy that follows
from it.

## Audit method

The audit covered every TypeScript and TSX source file under `packages/*/src`,
`apps/web/src`, `apps/cloud/src` and `apps/cli/src` (1,672 files at the audit snapshot).
The scan found 18,348 comment blocks before the audit: 8,276 JSDoc blocks, 10,048 line
comments and 24 block comments. It then:

1. Checked every `{@link}` target, every repo-relative path mentioned in a comment, and
   every backticked identifier that looked internal.
2. Extracted each comment with the surrounding code and reviewed a stratified sample of
   roughly 1,600 blocks across the protocol, domain, API, backend, dashboard and test
   layers. Flagged blocks were verified by hand before editing.
3. Read the high-risk categories in full: configuration defaults, security boundaries,
   external protocol quirks, generated files, lint suppressions and cross-package mirrors.
4. Replaced enforceable invariants with types or shared definitions where the change stayed
   small and behaviour-preserving.

The audit left 18,319 blocks: 18,294 unchanged, 29 removed outright and 25 rewritten. The
small net reduction is deliberate: most comments in this repository explain `why`, not
`what`. The audit changed the comments that did not earn their place rather than deleting
the rationale that makes the non-obvious parts reviewable.

Merging `integration/issue-sweep-2` added new features and 338 new comment blocks. A
follow-up pass over those blocks corrected five stale comments (compiled-script delivery,
the compiled-language constant, catalogue release application scope, dashboard table
spacers, and the default device search match mode). The merged tree has 18,637 blocks across
1,690 files.

## Inventory

The table classifies the remaining blocks by their primary purpose. The categories overlap,
so the counts are approximate and should be read as relative sizes, not a partition. Counts
come from keyword and placement heuristics, with the "other" bucket sampled by hand.

| Category                             |                                      Blocks | What it covers                                                                                                                  | Why it remains                                                                                                                                                                                                                                                                                              |
| ------------------------------------ | ------------------------------------------: | ------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Public contract documentation        |                                       3,504 | JSDoc on exported types and functions: units, defaults, null meaning, ownership, opaque payloads                                | TypeScript carries the shape but not the semantics. A lone `string` does not say "base64 DER", "seconds", "null means never consented", or "present only for a built-in role". These are the facts an API consumer needs and they cannot be inferred from a type.                                           |
| Security and authorisation rationale |                                       2,213 | Why a check exists, which threat it stops, what must never be logged, tenant isolation, token scoping, fail-closed paths        | The code shows the check; it does not show the attack that motivated it. These comments are the difference between a reviewer preserving a boundary and "simplifying" it away.                                                                                                                              |
| External protocol behaviour          |                                       1,500 | Apple MDM/DDM/ADE/APNs/VPP, Microsoft Graph/Entra, Stripe, SCIM, RFC 6749/7644/8894, WebCrypto, MySQL/InnoDB                    | Vendor quirks are not discoverable from this repository. Examples: Apple returns 400 rather than 410 for an unsupported service type; Graph delta links must be persisted, not recomputed; MySQL unique indexes admit multiple NULLs. Removing these forces every maintainer to rediscover the wire format. |
| Design rationale and trade-offs      |                                       1,592 | Why one approach was chosen, what breaks with the alternative, ordering constraints between writes, cache/refresh ownership     | This is the category that keeps architectural decisions reviewable. It is also the category most often abused: every entry should answer "what would a reader get wrong without this?".                                                                                                                     |
| Invariants and constraints           |                                         614 | "must", "never", "only", "at most one" statements about runtime state, database rows, ordering, concurrency or external systems | A real invariant belongs in a type or a test. The remaining 614 are the ones types cannot express: row-level state machines across transactions, database uniqueness, protocol ordering, and security boundaries. Where a type could express it, the comment was removed (see below).                       |
| Performance and resource bounds      |                                         341 | Query counts, page sizes, batch sizes, deadlines, memory caps, index choices                                                    | Bounds are product decisions, not incidental details. The number is in the code; the reason for the number usually is not.                                                                                                                                                                                  |
| Lint and type suppressions           |                                         439 | `oxlint-disable`, `ts-expect-error`, `SAFETY:` for unavoidable casts                                                            | Tooling requires a suppression where the checker cannot see the proof. Each one carries the proof in the reason so the next reader can decide whether it still holds. Suppressions without a reason are not acceptable.                                                                                     |
| Section and navigation markers       |                                         157 | Dividers and permission banners in very large modules                                                                           | Pure navigation. They earn their place only in files that are too large to scan otherwise; they should not be added to ordinary modules.                                                                                                                                                                    |
| Generated-file notices               |                                           4 | "Auto-generated" markers on checked-in output                                                                                   | Legal/tooling requirement. Never edit the body below one.                                                                                                                                                                                                                                                   |
| Test scaffolding and fixtures        | 2,177 (counted across the categories above) | Why a fixture is shaped a certain way, why a clock is injected, what a fake deliberately does not implement                     | Good test comments explain the setup that is not obvious; they do not narrate the assertion. The audit removed assertion narration such as "Verify the CSR subject".                                                                                                                                        |
| Field and helper semantics           |                                       3,093 | Short field docs, test seams, units, "expires 2035" fixture notes, injected clocks, default sources                             | These are mostly one-liners whose value is that they sit next to the declaration. They are kept when they add a unit, a default source, a null meaning or a test-only purpose.                                                                                                                              |

The "other" bucket is the residual of the heuristic classification. It contains the short
field and helper docs above; it is not uncategorised rationale.

## What the audit changed

The audit removed or rewrote comments that were stale, contradictory, or restated the code.
Representative fixes:

- A comment claimed `is not ""` included NULL rows while the query excluded them.
- A nested-group comment described an insert above a delete block.
- The Apple BYOD discovery timeout was documented as failing "the test" rather than the
  request.
- The SCEP decryption comment described passing raw DER; the code passes PKCS#8 PEM.
- The SCEP client-auth EKU was described as a Microsoft extension; it is the standard IETF
  EKU.
- `wrapLongitude` claimed `[-180, 180)` while it deliberately returns `180` instead of
  `-180`.
- A JSDoc block for the directory-link patch sat on the wrong function.
- A duplicated JSDoc block in `app-shell.tsx` described sheet-local navigation that the
  implementation no longer uses.

Where a comment encoded a real invariant, the invariant moved into the type system or a
shared definition:

| Invariant                                                                                | Enforcement                                                                                                                     |
| ---------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| Apple licence association takes serials or Apple Accounts, never both                    | `VppLicenceTarget` is a union with the opposite list typed `never`; the service cannot construct both.                          |
| An active VPP user assignment must name its Apple Account; only a failed row may omit it | `VppUserAssignmentInsert` is a discriminated union on `state`.                                                                  |
| Counter series never carry histogram buckets, and histogram series always do             | `Metric` is generic over `CounterSeries` or `HistogramSeries`; the optional fields and their "histogram only" comment are gone. |
| The dashboard and the Entra lock use the same stale-run window                           | One `ENTRA_SYNC_STALE_MS` in `enterprise-domain`; `entra-id` and the web app import it instead of mirroring a literal.          |
| The policy designer stores a property under exactly one identity                         | One `valueKey` in `catalog.ts`; `build.ts` re-exports it instead of duplicating the expression.                                 |
| Device statuses in search match the database enum and its order                          | The Drizzle enum and search list derive from `DEVICE_STATUSES`.                                                                 |
| `navFor` renders exactly the sidebar section ids                                         | Already enforced by `app-shell.test.ts`; the comment now points at the test instead of asking for manual synchronisation.       |

## Policy

### 1. Prefer code, then tests, then comments

If a name, type, schema, or test can state the rule, use it. Comments are the last resort,
not the first design tool. Specifically, prefer:

- a discriminated union over "exactly one of";
- `readonly` and branded types over "do not mutate" and "not a raw string";
- `satisfies` and schema-derived types over "keep in sync";
- `Omit`/`Pick` and shared constants over duplicated shapes and literals;
- an exhaustive switch or `Schema.Literals` over "one of the following values";
- a focused test over "must happen once" and "is idempotent".

### 2. Write only what the code cannot say

A comment should add information. Acceptable reasons are:

- **Why**: the decision, trade-off, or alternative that was rejected.
- **Threat**: the security property and what would break without the check.
- **Protocol**: a vendor or RFC behaviour that is not visible in this repository.
- **Bound**: why a particular limit, deadline, batch size or index exists.
- **Opaque contract**: units, defaults, null meaning, ownership, or encoding that the type
  does not carry.
- **Tooling**: a suppression with the proof the checker cannot see.

"This function validates the input", "Return the result", "Increment the counter" and
similar narration are not acceptable.

### 3. Invariants must have an enforcement point

An invariant comment must say, or make obvious, what enforces it. If the answer is "nothing
but this comment", either encode it, test it, or state the runtime/operational reason it
cannot be enforced. "Must" without an enforcement point is a bug report, not documentation.

### 4. Keep the audit trail honest

- Fix a stale comment in the same commit as the code that invalidated it.
- A TODO must link to an issue. No issue, no TODO.
- Do not leave commented-out code; delete it. Git remembers.
- Do not describe a future migration as if it already happened. Use the current tense for
  what the code does today.
- A test comment explains why the fixture or setup is unusual, not what the next assertion
  asserts.

### 5. Public documentation has a higher bar

JSDoc on exported contracts is read by people who cannot see the implementation. It should
state the semantics that are not in the type: units, defaults, nullability, ownership,
opaque encodings, and which errors are expected. It should not repeat the declaration.

### 6. Keep suppressions reviewable

Every lint or type suppression states the proof on the same line or immediately above it.
If the proof stops being true, the suppression must be removed with the code that needed
it. `SAFETY:` comments are reserved for casts the type system cannot eliminate, and they
must name the runtime fact that makes the cast valid.

## Review checklist

When reviewing a comment, ask:

1. Does the code already say this? Delete it.
2. Does a type or test already enforce this? Delete it and point at the enforcement.
3. Is it still true after this change? If not, fix or delete it now.
4. Does it explain why, a threat, a protocol quirk, a bound, or an opaque contract? Keep it.
5. Is it a "must" with no enforcement point? Encode it, test it, or explain the constraint.
6. Would a new maintainer get this wrong without the comment? If not, it is noise.
