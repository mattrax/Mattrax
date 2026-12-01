# Agentic browser tests: evaluation

Tracked by [#1061](https://github.com/mattrax/Mattrax/issues/1061). This
directory is a **prototype**, not part of the CI gate. The Playwright suite
in `tests/e2e/` remains the source of truth.

## Verdict

[e2e](https://github.com/e2e-inc/e2e) is a good authoring tool and a poor
fit for this repository's CI gate today.

- It will not make CI faster. A replayed `agent.act` still drives the same
  browser actions; it removes model calls, not page work. A cache miss or
  hand-off adds model round trips (default budget: 25 calls and 120s per
  `act`).
- It does not address the failures we actually see. The last two browser
  failures were an exact asset-path change (`theme.spec.ts`) and a real
  skip-link click timeout (`landing.spec.ts`), not selector drift.
- It cannot own the suite yet. Mattrax signs in with passkeys, and the
  virtual authenticator is installed over a raw CDP `Page`, which e2e
  deliberately does not expose to test code.

The useful part is local authoring: `npx e2e mcp` lets a coding agent drive
the app and turn the steps into test lines. That needs no new CI job and no
migration.

## What was actually built

On a worktree at `oscar/o/e2e-agentic-probe`:

- `e2e` 0.25.0 and `@e2e-dev/web` 0.17.0 added to the root.
- `e2e.config.ts` mirrors `packages/config/playwright.config.ts`
  (1440x900, 4 workers, 60s test timeout, `E2E_BASE_URL` override).
- `fixtures.ts` reuses the Playwright global-setup session file, so the
  prototype can run beside the existing suite without a second
  registration.
- `settings-navigation.e2e.ts` ports the "old Legal address redirects to
  About" test with deterministic locators and no agent step.

Verified locally against the dev server and MySQL:

| Check                                      | Result                                                |
| ------------------------------------------ | ----------------------------------------------------- |
| `e2e list` collects the ported spec        | yes                                                   |
| `e2e run` on the ported test               | passed (1.4s, 3 runs)                                 |
| Playwright on the same test                | passed (2.2-2.4s, 3 runs)                             |
| TypeScript on the config, fixture and spec | clean                                                 |
| `agent.act` with no model configured       | fails the whole run in 183ms with `MODEL_UNAVAILABLE` |

The 1.4s vs 2.3s difference is not a suite speed-up: Playwright's global
setup validates the shared session with an API call, and e2e did not have
that cost because the fixture reads the file directly. It says nothing
about the 183-test suite.

## CI cost

The browser job currently takes **4:09-6:38** end to end, with about 25s of
setup and 183 tests. Two things follow:

1. **Replay is not free.** The cache skips the model, not the browser. Each
   recorded action is still matched (role, name, test id, context), waited
   for and checked against an end state. There is no action Playwright does
   not also do.
2. **A parallel job costs runner minutes.** Adding `e2e` as its own job
   repeats checkout, install, build/migrations and server boot. Only the
   browser download is shared: `@e2e-dev/web` pins `playwright-core`
   **1.65.1**, the same version as `@playwright/test`, so it reuses
   `chromium-1255` from `~/.cache/ms-playwright`.

A cache miss is the expensive case. CI defaults to a read-only cache, so a
stale recording either hands off to a model on every run (unbounded
latency and spend) or, with `--strict-cache`, fails the job with
`REPLAY_STALE`. Neither is a CI speed-up.

## Brittleness

The cache key includes the test name, its `describe` block, the target, the
instruction, the params and the agent. Renaming a test, moving its file or
re-wording a goal invalidates the recording. This repository changed
`tests/e2e/` in **119 commits in 60 days** (`helpers.ts` alone 32 times in
90), so that maintenance is not hypothetical.

On replay, controls are matched by role, name, test id and surrounding
context, which is the same information the current Playwright locators use.
A copy change that keeps the role and name replays fine in either runner. A
rename either fails a Playwright locator or forces a hand-off/model call (or
a stale-cache failure) in e2e. The brittleness moves; it does not disappear.

Several current specs are **not expressible as goals at all**:

- `settings-navigation.spec.ts` checks bounding boxes, scroll positions and
  keyboard focus order.
- `theme.spec.ts` checks exact asset URLs.
- `a11y*.spec.ts` runs axe.

Those are intentional exact assertions. Replacing them with
`agent.assert` would make them non-deterministic and cost a model call on
every run (agent judgments are never cached).

## Migration blockers

Counts are call sites in `tests/e2e/`:

| Playwright usage                           |    Count | e2e today                                                                 |
| ------------------------------------------ | -------: | ------------------------------------------------------------------------- |
| `page.request` (shares cookies)            |       66 | `request` has no cookies; pass a `cookie` header from `browser.cookies()` |
| `page.context().newCDPSession` (WebAuthn)  | 1 helper | **No raw `Page`.** `Browser` has no CDP method                            |
| `page.evaluate`                            |       71 | `browser.evaluate`                                                        |
| `page.keyboard`                            |       52 | `browser.keyboard`                                                        |
| `page.route`                               |       41 | `browser.route`                                                           |
| `page.emulateMedia`                        |        7 | no equivalent ("not yet")                                                 |
| `context.newPage` (second user)            |        8 | no second context; drive the other user through the API                   |
| `page.waitForLoadState`                    |        5 | no equivalent                                                             |
| `page.on('console'/'pageerror')`           |       13 | `addInitScript` + a window array                                          |
| `page.getByTitle`                          |        4 | `browser.locator('[title=...]')`                                          |
| `globalSetup` (migrations, shared session) |        1 | a wrapper script or a service                                             |
| `use.storageState` file                    |        1 | sessions are run-scoped and encrypted; no file import                     |

The two hard ones are authentication and the shared session:

- 29 specs call `bootstrapSession`, 11 call `register`. Every one needs the
  virtual authenticator installed over CDP. e2e's `web({ connect })` attaches
  Chromium over CDP, but test code cannot open a CDP session, so enabling
  `WebAuthn` needs an out-of-band Chrome launch plus a per-worker CDP client.
  That is a real project, not a config change.
- e2e sessions cannot import our `mattrax-e2e-shared-session-*.json`. The
  fixture in this directory bridges it, but it makes the e2e run depend on
  Playwright having run first. In CI that is an ordering constraint between
  jobs, or a duplicate registration path.

Smaller issues: the runner needs Node 24.8+ (or 22.22.3+ on Node 22); the
repo declares `>=22.12.0` and CI uses Node 22, which is fine today but is a
narrower floor. e2e also brings its own runner, reporters, trace format,
filter and cache commands, so reviewers have another tool to learn.

## Options

1. **Keep Playwright; add nothing (recommended).** The current suite already
   uses semantic locators, hydration waits, a shared session and polling.
   The observed failures were product/asset bugs, which no runner can heal.
2. **Author with e2e, gate with Playwright.** Run `npx e2e mcp` locally with
   a coding agent to explore a flow and produce locator assertions, then
   commit the Playwright spec. No CI change, no runtime cost.
3. **Nightly advisory pilot.** One CRUD flow (for example invitations),
   non-required, `--strict-cache`, a pinned model and a spending cap. This
   is the only way to learn whether authoring is cheaper in practice, but
   it needs the auth bootstrap solved first and must not block merges.
4. **Full migration.** Not recommended. It would trade deterministic
   locators for a cache to maintain, add model dependency to any miss, and
   still need a replacement for the CDP-bound auth helpers.

## If a pilot is approved

- Solve session bootstrap first: start Chrome with a CDP endpoint, enable
  `WebAuthn` and add the virtual authenticator from a service or wrapper,
  then point `web({ connect })` at it. Prove one passkey sign-in before
  porting any flow.
- Keep the `.e2e.ts` suffix and the `tests/e2e-agentic/` directory, so
  neither runner collects the other's files.
- Commit `.e2e/cache/` and run CI with `--strict-cache`; a stale recording
  should fail, not call a model.
- Pin one model, set a provider spending limit and
  `E2E_TELEMETRY_DISABLED=1`.
- Run it inside the existing browser job, after Playwright, rather than as a
  new job; that reuses the build, schema, browser and server.
- Cap it with `--max-failures` and keep it `continue-on-error` until the
  recording cache has been stable for several weeks.

## Reproduce

```sh
pnpm install
pnpm cloud db:migrate
pnpm web dev &                    # port 9050

# Create the shared session the Playwright suite normally writes.
E2E_BASE_URL=http://localhost:9050 pnpm exec tsx -e \
  'import("./packages/config/playwright-global-setup.ts").then(m => m.createSharedSession())'

E2E_BASE_URL=http://localhost:9050 pnpm exec e2e run tests/e2e-agentic
```

A test with `agent.act` needs a model; locator-only tests do not.
