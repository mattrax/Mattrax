# Performance baseline

Temporary. Deleted before the optimisation PR lands. Measured at `fa55d451` (`oscar/o/perf`) with
the configurations source at `mattrax/configurations@71284cb`, on an Apple M5 Max (128 GiB, macOS 27.3),
rustc 1.101.0 for the root workspace (release profile) and 1.99.1 with the editor's `dev` profile
(`opt-level = 2` for dependencies) for `apps/editor`. Nothing else was running during the runs.

## Reproduce

```sh
cargo bench -p mattrax-perf --bench time                 # criterion timings (median + 95% CI)
cargo build --release -p mattrax-perf --bins
./target/release/allocs 5                                # allocations, bytes, peak live delta per op
./target/release/deploy_e2e 30                           # in-process server deployments
cd apps/editor && cargo bench --bench perf --profile dev # editor timings
```

Fixtures: `benches/perf/fixtures/definitions` is a copy of `mattrax/configurations/definitions` (486 definitions,
2.48 MB as a bundle). `benches/perf/fixtures/tenant` is the example tenant (`mattrax.yaml` with a path definition
source, three policies, one icon).

## Root workspace: criterion (release)

Median per iteration; the bracket is criterion's 95% CI on the median.

| Area | Benchmark | Median | 95% CI |
| --- | --- | ---: | --- |
| definitions | `read_and_load_yaml_dir` (read 486 YAML files, parse, check; `mttx validate` with a path source) | 71.16 ms | [70.66, 71.47] ms |
| definitions | `load_bundle` (server deployment, `mttx` cache attach) | 13.45 ms | [13.40, 13.46] ms |
| definitions | `json_value_parse_only` (2.48 MB bundle into `serde_json::Value`) | 5.67 ms | [5.56, 5.80] ms |
| definitions | `bundle_encode` | 1.66 ms | [1.64, 1.67] ms |
| config | `resolve_example_tenant` (YAML, `!File`, policy compile, validate) | 199.7 µs | [198.2, 203.4] µs |
| config | `resolved_json_encode` | 1.02 µs | [1.02, 1.03] µs |
| config | `resolved_json_decode` | 2.42 µs | [2.42, 2.43] µs |
| policy | `compile_apple_restrictions` | 4.08 µs | [4.07, 4.09] µs |
| policy | `compile_windows_device_lock` | 429.5 ns | [427.0, 431.4] ns |
| android | `parse_validate_hello_policy` | 4.20 µs | [4.16, 4.24] µs |
| apple | `checkin_plist_decode` (DeclarativeManagement body) | 2.54 µs | [2.53, 2.55] µs |
| apple | `build_manifest_10_policies` (per device check-in, CPU only) | 19.75 µs | [19.15, 20.56] µs |
| apple | `stored_bundle_json_decode_10_policies` (per device check-in) | 4.63 µs | [4.55, 4.91] µs |
| audit | `query_parse` | 1.12 µs | [1.12, 1.13] µs |

## Root workspace: allocations (`allocs 5`, per operation)

Counting global allocator in the bin only. `bytes/op` includes realloc growth. `peak live delta` is the live-byte high water mark above the starting point.

| Area | Benchmark | allocs/op | bytes/op | peak live delta |
| --- | --- | ---: | ---: | ---: |
| definitions | `read_and_load_yaml_dir` | 1,092,548 | 163.4 MB | 51.8 MB |
| definitions | `load_bundle` | 439,095 | 36.8 MB | 21.7 MB |
| definitions | `json_value_parse_only` | 166,110 | 21.5 MB | 21.2 MB |
| definitions | `bundle_encode` | 16 | 8.4 MB | 4.2 MB |
| config | `resolve_example_tenant` | 1,174 | 354 KB | 126 KB |
| config | `resolved_json_encode` / `decode` | 10 / 60 | 4.7 KB / 8.4 KB | 2.6 KB / 5.6 KB |
| policy | `compile_apple_restrictions` | 127 | 14.0 KB | 7.5 KB |
| policy | `compile_windows_device_lock` | 22 | 857 B | 433 B |
| android | `parse_validate_hello_policy` | 131 | 79.9 KB | 71.5 KB |
| apple | `checkin_plist_decode` | 41 | 13.7 KB | 11.2 KB |
| apple | `build_manifest_10_policies` | 703 | 124 KB | 83 KB |
| apple | `stored_bundle_json_decode_10_policies` | 113 | 25.6 KB | 21.4 KB |
| audit | `query_parse` | 63 | 4.9 KB | 2.2 KB |

## End to end

| Scenario | Result | Peak RSS |
| --- | --- | --- |
| `mttx validate --offline` on the example tenant (release, 486 definitions from a path source) | 0.10 s wall (5 warm runs 0.10–0.11 s; first cold run 0.54 s), 0.08–0.09 s user | 104.5–105.4 MB |
| `mattrax serve` (release, sqlite + fs, `MATTRAX_SERVICES=off`) startup | ready after 0.087 s | 57.2 MB idle |
| Same server, 5,000 `GET /api/v1/health` at concurrency 16 (client: Node-less `fetch` in the same machine) | 9,960 req/s, p50 1 ms, p90 2 ms, p99 9 ms, 0 errors | 57.3 MB after load |
| `deploy_e2e 30`: in-process `TestServer`, create draft + upload 2.48 MB bundle + commit, one Windows policy | median 15.99 ms (min 15.19, max 23.38) per deployment | 116.9 MB |

The deployment run goes through the router and handlers in process (no TCP), with testkit's in-memory storage. It does not include MySQL or S3.

## Editor (`apps/editor/benches/perf.rs`, dev profile)

| Benchmark | Median | 95% CI |
| --- | ---: | --- |
| `definitions_read_and_load_yaml_dir` | 85.07 ms | [80.53, 95.07] ms (noisy) |
| `check_apple_restrictions_valid` (one keystroke on a valid profile) | 16.19 µs | [16.13, 16.31] µs |
| `check_apple_restrictions_typo` (editor fixture, `allowCamer`) | 276.6 µs | [274.1, 281.1] µs |
| `check_windows_device_lock` (valid) | 261.1 µs | [258.5, 262.1] µs |
| `resolve_folder_config` | 65.21 µs | [64.76, 68.25] µs |

Editor allocations were not counted. These numbers are not directly comparable to the root release numbers.

## Profile hotspots

Samples from samply (`--save-only`), symbolicated with `atos` against the binary built with `line-tables-only` debug info. Percentages are of samples in that run. "incl" is inclusive. Paths are relative to the repo.

### 1. Definitions from YAML (`read_and_load_yaml_dir`, 71 ms)

- `crates/source/src/node.rs:128` `SourceMap::new`: collects one `usize` per character into `char_offsets`. Leaf `vec/spec_from_iter_nested.rs:41` is 9.4% self. Incl 9.7%.
- `crates/source/src/node.rs:192` `parse_document` → saphyr loader and parser (`saphyr-parser scanner.rs:2297` 5.9% self, `scanner.rs:528` 3.5% self). Incl 42.9%.
- `crates/source/src/node.rs:154` `SourceMap::span`, `node.rs:145` `position` (`chars().count()` per call), and `crates/source/src/diagnostic.rs:33` `Span.file: PathBuf`, cloned for every node. Incl 8.3% (`span`), 3.8% (`position`), and 4.1% in drop glue (`ptr/mod.rs:844`). This is most of the 1.09 M allocations.
- `crates/source/src/node.rs:278` (11.7% incl), `:256` (10.8%), `:239` (5.2%) and `:261` (3.4%): the `convert` arms that turn YAML into `Node`.
- `crates/source/src/node.rs:93-101` `to_json` (`Node` to `serde_json::Value`, a second tree). Incl about 6%.
- `crates/definitions/src/load.rs:35` `read_dir`: 7.3% incl, mostly file IO. `check.rs:54` `check_definition` 3.6%.

### 2. Bundle load (`load_bundle`, 13.5 ms; also the core of deployment)

- `crates/definitions/src/load.rs:177` `serde_json::from_slice::<Value>`: 26.8% incl. Includes `core/str/converts.rs:91` `from_utf8` (5.4% self) and BTreeMap inserts for `serde_json::Map` (`alloc/collections/btree/map.rs:1063`).
- `crates/definitions/src/load.rs:185` typed deserialise from the `Value` through `serde_path_to_error` (`serde_json/value/de.rs:151`, `serde_path_to_error/de.rs:732`): 36.1% incl.
- `crates/definitions/src/load.rs:189` → `check.rs:54` `check_definition` → `check.rs:424` `check_settings`: 16.8% incl (14.0% in `check_settings`).
- Allocator leaves (`libsystem_malloc`, `free`, `realloc`): 32% of samples.

### 3. Server deployment (`create_deployment`, 16 ms per deployment)

- `crates/api-backend/src/handlers_deployments.rs:90` → `crates/api-backend/src/deployment_prepare.rs:162`: 80.8% incl.
- `crates/api-backend/src/deployment_prepare.rs:249` loads and re-parses the whole definitions bundle for each source on every deployment (no cache keyed by the bundle's sha). Then the `load_bundle` breakdown from area 2 applies: 27% Value parse, 36% typed decode, 17% check.
- `crates/definitions/src/check.rs:424` `check_settings` at 14% incl is the largest check cost inside that.
- `crates/api-backend/src/auth.rs:513`, `auth.rs:301`, `dpop.rs:85` (DPoP verify): about 5% incl together. Per request, not per deployment.
- Allocator leaves: 27% of samples.

### 4. Editor per-edit check (`check_bytes`, 16 µs to 276 µs)

- Typo'd key (276 µs): 94% in `crates/policy/src/lint.rs:476` `levenshtein` via `lint.rs` `closest` (~line 460), called per unknown key over every setting of the payload. `levenshtein` builds a `Vec<char>` and a new `Vec` per row.
- Valid Windows device-lock (261 µs): 83% in `format_inner` from `crates/policy/src/lint.rs:246-256`. The candidate list (`format!("{}/{}", target, key)` for every Windows CSP setting) is built on every check, even when every key resolves. It is only needed in the unknown-key branch.
- Valid Apple profile (16 µs): 28% in `mttx_source` (parse) and 9% in `mttx_policy` (lint). `lint.rs:348` `settings_map` does a linear `settings.iter().find` per entry.
- Typo profile also shows `regex_syntax` 6.3% self. `crates/policy/src/lint/value.rs:166` and `value.rs:290` compile a `Regex` per call.

### 5. Config resolve (`resolve_example_tenant`, 200 µs)

- `crates/domain/src/lib.rs:408` `Sha256::from_bytes` (hand-written `sha256()` at `lib.rs:422`): 36.4% self, for one 33 KB icon.
- `crates/config/src/resolve.rs:1119` `resolve_file_tag` (reads and hashes every `!File`): 36.1% incl. Kernel frames (`libsystem_kernel`, likely file reads) are about 23% of samples.
- `crates/config/src/resolve.rs:443` `load_policies` → `resolve.rs:511` `load_policy` → `parse_document`: 23% incl.
- `crates/config/src/resolve.rs:926`, `945`, `1031` `resolve_tags`: 45.8% incl.

### 6. Apple device check-in (from reading, CPU only; not profiled)

- `crates/api-backend/src/apple_deploy.rs:517` `active_manifest_for_device` reads the bundle from storage, JSON-decodes it, and rebuilds the manifest for every device check-in (`apple_device/mdm.rs:618`, `:1061`). Measured CPU: 4.6 µs decode plus 19.8 µs `build_manifest` for 10 policies. The storage round trip is not measured.
- `apple_deploy.rs:404` `build_manifest` recomputes every declaration and the manifest token each time.
- `apple-dm-protocol/src/lib.rs:48` `CheckinRequest::from_plist` parses into `plist::Value` first, then deserialises: 2.5 µs.

## Not measured

- MySQL depot and S3 storage. All server numbers use sqlite and in-memory storage.
- Device sync end to end (signed Apple check-ins, Android DM envelope). Only the decode and manifest pieces above are benchmarked. `android-dm-protocol/src/envelope.rs` is not covered.
- Audit event serialisation and the audit store. Only filter parsing is covered.
- API JSON handlers beyond the deployment path. `mttx deploy` client work beyond `load_bundle`, `bundle()` and the hashing it does.
- Editor allocation counts, and editor release-profile numbers (building rune in release was not worth it at this stage).
- A load test on authenticated routes. Only the health route was driven.
- Profiles for Android, audit and Apple parse paths. They are each a few µs.

## Ranked opportunities (estimates from profile shares, not measured changes)

1. **Cache the parsed definitions catalogue by bundle sha** (server deployments, `mttx` attach, editor). Bundles are content-addressed and immutable, like `config_cache.rs`. Removes about 80% of deployment CPU (16 ms to about 3 ms, >5x). Low risk.
2. **Remove the `Value` round trip for bundles and YAML.** Deserialise `Source` straight from bytes (`from_slice`, or borrowed `&str` fields). For YAML, deserialise typed definitions from saphyr directly, and keep the span tree only for error reporting. `load_bundle` 13.5 ms to about 5 to 6 ms (-55 to -60%). YAML path 71 ms toward about 35 ms. Allocations roughly -60%.
3. **Span and Node memory layout** (`node.rs:128`, `node.rs:145-154`, `diagnostic.rs:33`). Share the file path (`Arc<Path>` or a file index) instead of a `PathBuf` per span. Compute the char column only for diagnostics. Drop each file's tree after it is converted, so the peak does not hold all 486. Estimate for the YAML path: allocations from 1.09 M down to under 200 K, peak from 52 MB to under 20 MB, time -30 to -40%. This alone is close to the 40% target for `mttx validate`.
4. **Lint hot paths** (`lint.rs:246-256` lazy candidates, `lint.rs:476` two-row levenshtein without per-call Vec, `lint.rs:348` keyed setting lookup, `value.rs:166/290` compile regexes once with `OnceLock`). Per-edit check: Windows 261 µs toward about 20 µs; typo 276 µs toward about 10 µs. Largest win for the editor, and it also speeds up `mttx lint` and the server's lints.
5. **Use the `sha2` crate** (already in the dependency graph) instead of the hand-written `sha256()` (`domain/src/lib.rs:422`). Hashing is 36% of config resolve, and every bundle upload and attach hashes 2.5 MB. Expect 3 to 5x faster hashing, or more with the ARM SHA extensions. About -70 µs per resolve, a few ms per bundle attach.
6. **Allocator** (mimalloc, then jemalloc for comparison). Allocator leaves are 18% (YAML), 32% (bundle), 27% (deployment) and 9% (config) of samples. Expect 10 to 20% on the alloc-heavy paths, and little on the rest. Measure after 2 and 3, since they remove most of the churn.
7. **Apple check-in manifest cache** keyed by (deployment sha, device facts). Stops reading and decoding the bundle from storage on every DDM sync. CPU cost is small (about 25 µs), so the win is the storage round trip, which needs measuring with the real storage backend first.
8. **Config resolve: skip re-reading and re-hashing unchanged assets** (`resolve.rs:1119`). Kernel frames are about 23% of samples. Matters for editor folder open and `mttx validate` loops only.

## Environment notes

- The server needs `MATTRAX_RESTART_STATE_DIR` set to a short path on macOS. The default `<data-dir>/run` under `$TMPDIR` overflows the Unix socket path limit and the server exits at startup ("the state directory is too long for a control socket path"). I used `/private/var/folders/ft/fkt3bwqd01g7f54wvyz9wgjc0000gn/T/mxr`.
- samply was already installed. No system tools were installed. `cargo flamegraph` and `xctrace` were not used.
- New dev dependencies: `criterion 0.7` (root `mattrax-perf` and `apps/editor` dev-dependencies). Both are for this temporary bench only.

## Linux allocator (Docker, linux/arm64)

Built in `rust:1.100-slim-bookworm` (release profile, the same tree at `b05a575e`) in three variants: `mimalloc` (shipped), `system` (the `#[global_allocator]` removed from `mattrax` and `mttx`) and `jemalloc` (tikv-jemallocator 0.6.1 as the `mattrax` global allocator only). Run in `debian:bookworm` containers on Docker Desktop (arm64, glibc) with `MATTRAX_SERVICES=off`, `MATTRAX_ANALYTICS=off`, sqlite and fs storage on tmpfs. Load from the host with `oha -c 16`: 5,000 `GET /api/v1/health`, then 2,000 `GET /api/openapi.json`. Memory is from `/proc/1/smaps_rollup`, medians of 6 runs (mimalloc, system) or 3 runs (jemalloc). Sizes in MB (kB / 1024).

| Variant | Idle RSS | Idle PSS | After health RSS | After openapi RSS (PSS) | Peak (VmHWM) | Health req/s (p50) | Openapi req/s (p50) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| mimalloc | 48.2 | 47.5 | 49.4 | 61.3 (60.6) | 62.3 | 18,778 (0.82 ms) | 1,653 (9.38 ms) |
| system | 48.2 | 47.5 | 49.4 | 59.0 (58.3) | 61.8 | 18,711 (0.81 ms) | 1,586 (9.63 ms) |
| jemalloc (3 runs) | 157.7 | 157.1 | 204.0 | 218.6 (217.9) | 218.6 | 18,376 (0.84 ms) | 2,160 (7.25 ms) |

`mttx validate --offline` on the example tenant, 9 runs each in `debian:bookworm` with `/usr/bin/time -v`: mimalloc median max RSS 40.2 MB, system 39.3 MB. Wall time is 0.07–0.09 s for both; `time` resolves 10 ms.

Decision: keep mimalloc for `mattrax` and `mttx` on Linux. Idle RSS is identical to system, RSS after 7,000 requests is +3.9% (peak +0.8%), and `mttx` is +2.5%, all within the +10% bar. The openapi throughput difference (system about 4% lower median) is within the run-to-run spread. jemalloc is rejected: its idle RSS is 3.3× the others with the default configuration in this container, so it would need tuning to be worth considering, and it would still need a Windows build gate.
