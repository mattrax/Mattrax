# Performance results

Temporary. Delete this file before the PR leaves draft.

## Setup

- **Before:** `e00971b2` (sequential loader, no catalogue cache, system allocator).
- **After:** `eab30f76` (this branch).
- Apple M5 Max, 128 GiB, macOS 27.3, rustc 1.101.0. Nothing else running, and no builds during benchmark runs.
- Passes ran base, head, head, base, two each. Time is the mean of criterion's median estimates across the two passes. Allocation counts are deterministic and identical across passes.
- Both trees run the same bench code, copied from `eab30f76`, except for one line. `e00971b2` has no `load_dir`, so the base copy of `benches/perf/src/lib.rs` defines it as the serial `load(read_dir(..))`.
- Target: at least 40% lower time, and at least 40% lower peak memory. Per-operation peak is the allocator's peak live bytes above the starting point. End to end, memory is max RSS and peak footprint.

## Per area: criterion `time` and counting allocator

Met time: 5 of 18. Met memory: 4 of 18.

| # | Area | Benchmark | Time before | Time after | Δ time | Allocs before | Allocs after | Δ allocs | Bytes before | Bytes after | Δ bytes | Peak before | Peak after | Δ peak | Target (time / memory) |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 1 | definitions | `read_and_load_yaml_dir` (before: serial) | 76.28 ms | 14.72 ms | -81% | 1,092,548 | 408,450 | -63% | 163.9 MiB | 86.0 MiB | -48% | 57.5 MiB | 13.2 MiB | -77% | met / met |
| 2 | definitions | `read_and_load_yaml_dir_sequential` | 73.79 ms | 47.88 ms | -35% | 1,092,548 | 408,380 | -63% | 163.9 MiB | 85.7 MiB | -48% | 57.5 MiB | 11.0 MiB | -81% | missed / met |
| 3 | definitions | `load_bundle` | 13.52 ms | 4.20 ms | -69% | 439,095 | 57,134 | -87% | 35.1 MiB | 11.3 MiB | -68% | 20.7 MiB | 6.6 MiB | -68% | met / met |
| 4 | definitions | `json_value_parse_only` | 5.52 ms | 4.66 ms | -16% | 166,110 | 166,110 | 0% | 20.5 MiB | 20.5 MiB | 0% | 20.2 MiB | 20.2 MiB | 0% | missed / missed |
| 5 | definitions | `bundle_encode` | 1.99 ms | 1.63 ms | -18% | 16 | 16 | 0% | 8.0 MiB | 8.0 MiB | 0% | 4.0 MiB | 4.0 MiB | 0% | missed / missed |
| 6 | config | `resolve_example_tenant` | 216.12 µs | 110.31 µs | -49% | 1,180 | 894 | -24% | 358.4 KiB | 203.8 KiB | -43% | 128.6 KiB | 91.3 KiB | -29% | met / missed |
| 7 | config | `resolved_json_encode` | 0.96 µs | 0.94 µs | -3% | 10 | 10 | 0% | 4.6 KiB | 4.6 KiB | 0% | 2.5 KiB | 2.5 KiB | 0% | missed / missed |
| 8 | config | `resolved_json_decode` | 2.22 µs | 2.05 µs | -8% | 60 | 60 | 0% | 8.2 KiB | 8.2 KiB | 0% | 5.4 KiB | 5.4 KiB | 0% | missed / missed |
| 9 | policy | `compile_apple_restrictions` | 3.44 µs | 3.33 µs | -3% | 127 | 126 | -1% | 13.7 KiB | 13.6 KiB | 0% | 7.3 KiB | 7.3 KiB | 0% | missed / missed |
| 10 | policy | `compile_windows_device_lock` | 0.36 µs | 0.29 µs | -18% | 22 | 20 | -9% | 857 B | 785 B | -8% | 433 B | 433 B | 0% | missed / missed |
| 11 | policy | `lint_apple_restrictions_typo` | 137.56 µs | 12.14 µs | -91% | 11,713 | 210 | -98% | 1.2 MiB | 23.7 KiB | -98% | 13.2 KiB | 11.0 KiB | -17% | met / missed |
| 12 | policy | `lint_apple_restrictions_valid` | 12.80 µs | 10.95 µs | -14% | 332 | 275 | -17% | 40.1 KiB | 30.5 KiB | -24% | 16.7 KiB | 13.2 KiB | -21% | missed / missed |
| 13 | policy | `lint_windows_device_lock` | 159.41 µs | 2.14 µs | -99% | 8,879 | 61 | -99% | 651.3 KiB | 7.5 KiB | -99% | 372.8 KiB | 4.4 KiB | -99% | met / met |
| 14 | android | `parse_validate_hello_policy` | 3.36 µs | 3.06 µs | -9% | 131 | 129 | -2% | 78.1 KiB | 77.8 KiB | 0% | 69.8 KiB | 69.8 KiB | 0% | missed / missed |
| 15 | apple | `checkin_plist_decode` | 2.21 µs | 2.20 µs | 0% | 41 | 41 | 0% | 13.3 KiB | 13.3 KiB | 0% | 10.9 KiB | 10.9 KiB | 0% | missed / missed |
| 16 | audit | `query_parse` | 0.71 µs | 0.76 µs | +6% | 63 | 63 | 0% | 4.8 KiB | 4.8 KiB | 0% | 2.2 KiB | 2.2 KiB | 0% | missed / missed |
| 17 | apple | `build_manifest_10_policies` | 13.24 µs | 8.18 µs | -38% | 703 | 697 | -1% | 120.8 KiB | 112.6 KiB | -7% | 81.3 KiB | 81.3 KiB | 0% | missed / missed |
| 18 | apple | `stored_bundle_json_decode_10_policies` | 3.73 µs | 4.13 µs | +11% | 113 | 113 | 0% | 25.0 KiB | 25.0 KiB | 0% | 20.9 KiB | 20.9 KiB | 0% | missed / missed |

## End to end

| Scenario | Before | After | Δ | Target |
| --- | ---: | ---: | ---: | --- |
| `deploy_e2e 30`: median per deployment | 12.48 ms | 0.79 ms | -94% | met |
| `deploy_e2e 30`: max RSS | 80.9 MiB | 45.0 MiB | -44% | met |
| `deploy_e2e 30`: peak footprint | 68.1 MiB | 32.0 MiB | -53% | met |
| `mttx validate --offline` (example tenant): median wall, 18 runs | 0.11 s | 0.03 s | -73% | met |
| `mttx validate --offline`: max RSS, median | 109.4 MiB | 53.0 MiB | -52% | met |
| `mttx validate --offline`: peak footprint, median | 78.9 MiB | 46.9 MiB | -41% | met |
| `mattrax serve` idle: RSS | 52.9 MiB | 52.9 MiB | 0% | missed |
| `mattrax serve` idle: peak footprint | 35.5 MiB | 39.0 MiB | +10% | missed (regression) |
| `mattrax serve` after 5,000 health requests (c16): RSS | 53.5 MiB | 53.4 MiB | 0% | missed |
| `mattrax serve` after 5,000 health requests: peak footprint | 35.5 MiB | 39.5 MiB | +11% | missed (regression) |
| `mattrax serve` health throughput (oha, c16) | 65.7k req/s | 62.7k req/s | -5% | not targeted |

## Editor (`apps/editor/benches/perf.rs`)

| Benchmark | dev before | dev after | Δ dev | release before | release after | Δ release | Target (dev / release) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `check_apple_restrictions_typo` | 266.67 µs | 15.67 µs | -94% | 248.47 µs | 13.00 µs | -95% | met / met |
| `check_windows_device_lock` | 256.76 µs | 3.08 µs | -99% | 252.94 µs | 2.64 µs | -99% | met / met |
| `check_apple_restrictions_valid` | 16.32 µs | 14.50 µs | -11% | 13.96 µs | 12.69 µs | -9% | missed / missed |
| `resolve_folder_config` | 71.62 µs | 64.55 µs | -10% | 68.12 µs | 56.90 µs | -16% | missed / missed |
| `definitions_read_and_load_yaml_dir` | 77.20 ms | 54.78 ms | -29% | 75.70 ms | 51.75 ms | -32% | missed / missed |

Allocations are not counted in the editor harness, so editor memory is not measured.

## Misses and regressions

1. **`read_and_load_yaml_dir_sequential` time (-35%).** The YAML parser is still the per-file cost: this stream removed the node and span churn (allocations -63%, peak -81%), but parse time per file did not halve. The parallel loader (row 1) is what gets time to target.
2. **`json_value_parse_only`.** Reference row for `serde_json::Value` parsing that no code path uses any more. No code change; the -16% is run-to-run spread (base passes 4.8 and 6.3 ms).
3. **`bundle_encode`.** Not on the changed path; -18% is run-to-run spread (base passes 1.7 and 2.3 ms).
4. **`resolve_example_tenant` memory (-29% peak).** The peak is the parsed policy documents held during resolve. The sha2 change cut time and bytes but not the peak.
5. **`resolved_json_encode`, `resolved_json_decode`.** Not on the changed path; a few µs, and the moves are within noise.
6. **`compile_apple_restrictions`, `compile_windows_device_lock`.** Sub-µs to 3 µs operations whose cost is not in the catalogue lookups that changed.
7. **`lint_apple_restrictions_typo` memory (peak -17%).** The peak was already 13 KiB. Allocations (-98%) and bytes (-98%) fell instead.
8. **`lint_apple_restrictions_valid`.** A valid profile's cost is source parsing (`mttx-source`), which the lint changes do not touch.
9. **`parse_validate_hello_policy`, `checkin_plist_decode`, `query_parse`.** Android, Apple check-in and audit parsing were not changed; the deltas are noise (`query_parse` is +6% at 0.7 µs).
10. **`build_manifest_10_policies` time (-38%, just short).** Hashing moved to sha2. The rest is per-declaration encoding, which this stream did not change.
11. **`stored_bundle_json_decode_10_policies`: regression, +11%.** Base 3.7 µs twice; head 3.8 and 4.5 µs. Not investigated. Needs a rerun and a look before merge; the decode path is not in the optimisation list, so it may be shared typed-definition code.
12. **`mattrax serve` memory (idle and after load).** RSS is code, the embedded web UI and the runtime, none of which these changes touch, so RSS is flat. Peak footprint rose 10–11% on macOS, which is mimalloc on macOS (idle footprint 23 → 39 MiB in one run, as BASELINE.md records). The Linux containers show no difference (BASELINE.md, Linux allocator).
13. **Editor `definitions_read_and_load_yaml_dir` (-29% dev, -32% release).** The editor loads with `load(read_dir())` on both sides and does not use `load_dir`. Wiring `load_dir` into the editor is the follow-up that would bring it near the root's -81%.
14. **Editor `check_apple_restrictions_valid` (-11%) and `resolve_folder_config` (-10% / -16%).** Valid-profile checks are dominated by parsing; folder resolve is dominated by file reads and tag resolution, which this stream did not touch.
15. **Editor memory.** Not measured: editor allocations are not counted in the harness.

## Notes

- Not measured: the server under authenticated routes, MySQL depot and S3 storage, device sync end to end, and editor memory. Linux container numbers are in `BASELINE.md`.
- The `read_and_load_yaml_dir` before-row uses the serial load on the base tree, because `e00971b2` has no `load_dir`. It is the only row where the code under test differs by more than the optimisation under measurement.
- The web UI assets were copied from the head tree into the base tree. The web sources are unchanged between the two commits.
- `mttx` wall times come from `/usr/bin/time -l`, which reports 10 ms resolution, so 0.03 s and 0.11 s are approximate.
