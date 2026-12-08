# Simplification pass (2026-12-06)

Goal from the owner: question every big abstraction, cut branches and lines 2-4x, strict types,
discriminated unions, agent lint rules. **Result: 1.13x on lines, not 2x.** The code was already
small and well tested; what is left is product (six CLI commands, seven invariants, the report's
prose, the RISE adapter, the red-team probes) and tests. The cuts that would reach 2x are product
choices, listed at the end with their size.

## Before / after

Code LOC = `git ls-files '*.rs' '*.mjs' '*.js' '*.sh' '*.go' '*.toml' '*.yml' '*.yaml' | grep -vE 'Cargo.lock|\.github/|clippy.toml' | xargs cat | wc -l`.
Decision points = sum of (CCN - 1) over `lizard -l rust -l javascript --csv .`.

| | Before (45956fe) | After |
|---|---:|---:|
| Code LOC | 5,257 | 4,645 (-612, 1.13x) |
| Files counted | 34 | 27 |
| Crates (Cargo.toml) | 5 (4 + redteam) | 1 |
| Functions | 302 | 290 |
| Decision points | 526 | 456 (-13%) |
| Functions over CC 10 (lizard) | 11 | 6 |
| Tests | 96 pass | 87 pass (merged duplicates; dead-code tests removed) |

## Abstractions questioned

- **Four crates** (`shoke-core`, `shoke-jev`, `shoke-cli`, `redteam`): **collapsed** into one crate,
  library plus `shoke` binary; the red-team probe is `examples/redteam.rs`. Nothing outside the
  repo depends on the crate names. The README's "reconcile two `shoke-core` crates" note now
  refers to modules.
- **`Invariant` trait + six unit structs + `Box<dyn>`**: **collapsed** into `enum Inv`, matched
  exhaustively. Report, sweep results, `Bug::target()` and the shrinker take `Inv`, not `"I4"`.
- **`Violation.invariant`**: **deleted** (never read).
- **`Rule { cause, expect }`**: **collapsed** into `Expect`; the cause is derived from the variant.
- **`menu.rs`**: **merged** into `text.rs`; `problems`/`problems_with`/`is_valid` became one method.
- **`model_answer` vs `preset_floor`**: **merged** into one function differing only in the book.
- **`Host` + six-argument `provider::call`**: **collapsed** into `Provider`, which owns profile
  and faults. Its "never called yet" state was unreachable in the simulator and is gone.
- **`Simplify` trait**: **kept**. It is what lets the shrinker be tested on its own.
- **Shrinker**: **kept**, split into its two passes behind a run budget (was CC 18, 73 lines).
- **History format (string kinds, key=value fields)**: **kept**. It is the public file format and
  must round-trip unknown kinds and fields that the RISE adapter writes.
- **Dead code deleted**: `Rng::range`, `Event::get_u64`, `History::meta_u64`, `History::new/push`,
  `Plan::is_valid`, `SweepResult.seeds`, `DeadlineScope::as_str`.

## Complexity hotspots (lizard CCN)

| Function | Before | After |
|---|---:|---:|
| `parse_opts` (CLI) | 31 | `Opts::set` 30 (flat flag table, one line per flag) |
| `simulate` | 25 | `Run::ask` 15, `Run::request` 8 |
| redteam `main` | 23 | 6 (one function per mode) |
| `expectations` | 22 | 9 (word lists are tables) |
| `AnswerOrVisibleError::check` | 20 | 10 + `request_end` 8 |
| `shrink` | 18 | 5 functions, each <= 6 |
| `History::from_text` | 16 | 7 + `parse_line` 7 |
| adapter `args` (run.mjs) | 18 | 13 |
| adapter `main` (run.mjs) | 26 | 26 (not touched, see below) |

## Lint rules added

- `Cargo.toml [lints]`: `clippy::pedantic` (warn), `cognitive_complexity`, `unwrap_used`,
  `wildcard_enum_match_arm`, `unsafe_code = forbid`. Allowed: `must_use_candidate` and
  `format_push_string` (noise, not safety).
- `clippy.toml`: cognitive complexity 10, function length 50, arguments 4, unwrap allowed in tests.
- Wired into the existing CI step `cargo clippy --workspace --all-targets -- -D warnings`.
- Two local allows: `needless_pass_by_value` on `Event::with` and `History::add_meta` (they take
  numbers and strings alike), and `unwrap_used` in the two integration test files.

## Verified

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (87 pass),
  `scripts/report.sh --check`: all pass.
- Output of the old and new binaries diffed byte for byte: `shoke check` on every golden and
  red-team history (plain, `--require-floor`, `--all`), 30 `run`/`sweep`/`shrink`/`bugs`/error
  invocations, four written `--out` histories, and every red-team probe mode (`texts`, `lying`,
  `shrink`, `tight`, `adv`). All identical.
- `redteam/sensitivity.sh` reproduces the R3 table in docs/REDTEAM.md exactly.
- REPORT.md changed only in its two `cargo run` lines (no `-p shoke-cli` any more).
- Adapter `args()`: parsed options and all 13 error messages identical before and after.
- **Not verified:** `adapters/rise-worker/check.sh` needs a RISE checkout with the Worker source
  and fixtures; none was available. Only its build line and `args()` changed.

## Remaining work and owner decisions

- **`Opts::set`** stays at lizard CC 30: one arm per flag is already the table form.
- The three product cuts listed here in round 1 were approved and made in round 2 (below).

## Round 2 (2026-12-07)

The owner approved every listed cut. Branch `claude/simplify-round2` from `main` @ `03acc05`.

| Cut | Code lines removed |
|---|---:|
| `shoke shrink` command, its `--invariant` flag and its CLI test (`sweep --shrink` still shrinks) | 31 |
| Phase 1 red-team probe `examples/redteam.rs` | 189 |
| RISE adapter `adapters/rise-worker/` (`run.mjs`, `check.sh`, `hooks.mjs`, stubs) | 405 |

- Archive tags on `03acc05`: `archive/rise-adapter-2026-12-07` and `archive/redteam-probe-2026-12-07`.
  This session's git proxy refused tag pushes (HTTP 403). Push them from a clone with
  `git tag -a <tag> 03acc05 -m "<what>" && git push origin <tag>`. Restore with
  `git checkout 03acc05 -- adapters examples/redteam.rs`.
- Kept as evidence and data: `docs/ADAPTER-RISE.md` (now marked archived), `docs/REDTEAM.md` (probe
  commands marked historical), `redteam/` histories, phrases, `worker-oracle.mjs`, `search.sh` and
  `sensitivity.sh`. The scripts run on `phrases.txt` or the `shoke` binary, not on the probe.
- The adapter was not moved into RISE. Another agent owns that repo. RISE `main` has no equivalent:
  it retired `/api/jev-recommend` (`worker/retired-inference.mjs`). `worker/jev-recommend.mjs`, the
  fixture `scripts/jev-eval-production-broad-baseline-2026-09-26.json` and
  `scripts/seed-rise-sounds.sql` are all gone. Only `scripts/jev-eval-cases.json` is left. So RISE
  would need nothing unless it brings that Worker route back.
- Code LOC (same command): 4,650 -> 4,025 this round (1.16x); 5,257 -> 4,025 vs. the original
  baseline (1.31x). Files counted 27 -> 21.
- Verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` (Rust 1.97 and
  1.100), `cargo test --workspace` (86 pass; 87 minus the removed shrink-command test) and
  `scripts/report.sh --check`.

## Round 3 (2026-12-08)

Goal: collapse structure, not features. **No code changed this round; nothing was found to collapse.**

- Duplicate scan (`jscpd --min-lines 5` over `src`, `tests`, `redteam`, `scripts`): 0 clones.
- Each module has one job and one caller path (history format, invariants, simulator, faults,
  provider, workload, campaign, shrink, report, CLI). No trait, registry or wrapper with a single
  implementation is left; the CLI tests already share `shoke()`/`golden()`/`code()` helpers.
- `Opts::set` (lizard CC 30) is still one match arm per flag, which is the table form.
- Code LOC (same command): 4,025 -> 4,025; 5,257 -> 4,025 vs. the original (**1.31x**).
- Verified: `cargo test --workspace` passes on `main` @ `b924ace` (86 tests).

**Still short of 2x (2,629 lines).** The rest is product. Candidates for the owner, with sizes:

| Candidate | Lines | Note |
| --- | ---: | --- |
| Campaigns and their report (`campaign.rs`, `report.rs`, `scripts/report.sh`, `REPORT.md` check) | 362 | `shoke sweep` and the published REPORT.md go. |
| Fault-list shrinking (`shrink.rs`, `sweep --shrink`) | 217 | Failing seeds are no longer minimised. |
| Red-team scripts (`redteam/*.sh`, `worker-oracle.mjs`) | 91 | Evidence scripts for `docs/REDTEAM.md`. |

All three reach 3,355 lines (1.57x). 2x would also need the simulator or the invariant set cut down.
