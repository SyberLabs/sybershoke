# Sybershoke

Shock a system, then check what happened.

Sybershoke injects faults into a system, records what it did as a plain-text **history**, and
checks the history against **invariants**. This repository holds the harness and its first
target: the Jev/Kev decision path that RISE uses to turn a reader's request into a reading plan.

**Status: Research.** The first target is a model built from the project documents. The RISE
Worker adapter also runs the real Worker source against 39 recorded production Jev answers; it
found a keyword misfire that is fixed in [SyberLabs/RISE#306](https://github.com/SyberLabs/RISE/pull/306).
Nothing here has called Jev or Kev. See [Scope](#scope).

## Try it

```sh
cargo run --release -- bugs                       # the six seeded bugs
cargo run --release -- run --seed 1 --faults 0    # a clean run: PASS
cargo run --release -- run --seed 1 --faults 0 \
    --bug bare-keyword-override --out bug.hist                 # "drift off to sleep" gets 300 wpm
cargo run --release -- check bug.hist             # same verdict, from the file alone
cargo run --release -- sweep --bug retry-storm --mix http --shrink
cargo run --release -- sweep --profile kev-cold --require-floor
```

`scripts/report.sh` regenerates [REPORT.md](REPORT.md), the full campaign. `--check` fails when the
committed copy is stale. Same seed, same result, on every machine.

## What it checks

| Id | Invariant |
|----|-----------|
| I1 | Every plan admitted to the reader is on the menu. |
| I2 | Every request ends exactly once, after it arrived and within the deadline, and a failure keeps the reader's text. |
| I3 | Every cache hit equals the latest model answer for its key before it. Judged from the plans, never from a label. |
| I4 | Explicit words are honoured: "slow" is not fast, "silent" is not loud, "no visuals" is off. |
| I5 | No request makes more provider calls than the cap. |
| I7 | (policy, opt-in) Every request is answered with a plan even when the provider fails. |

I6 (nothing lost, nothing accepted twice) belongs to the Fanout target. See the
[roadmap](docs/DESIGN.md#phases).

## How it fits together

One crate, no dependencies (`src/`): the library and the `shoke` binary.

```
rng, history, shrink     seeded RNG, the history format, the shrinker
check                    the invariants I1-I7 as one enum, and the report
text, provider, faults   the menu and explicit-word rules, the model host, the fault proxy
workload, sim, campaign  traffic, the virtual-time Jev/Kev path, sweeps
report, main.rs          REPORT.md and the `shoke` command line
```

Running is separate from checking. A run writes a `shoke-history/v1` file; invariants read only
that file. So a real system can be checked without linking any Rust: write its events in the
format ([spec](docs/DESIGN.md#history-format)) and run `shoke check FILE`.

## Scope

- **The target is a model.** It reproduces structure stated in the project documents: an 8 second
  deadline, a Kev scale-to-zero cold start of about 35 seconds, a keyword override that forces the
  night-drive look, a decision cache, a menu that answers are validated against. It does not
  call a model, and it is not the RISE source.
- **Findings are about that structure.** Whether the real Worker has the same failure needs the
  phase 2 adapter, run against recorded fixtures.
- **The RISE Worker source differs from the model** in ways that decide some findings: one provider
  call per request (no retries), an 8 s limit on the provider call only, a cache keyed on the exact
  intent plus a variation cohort, and no fallback. See [the red-team report](docs/REDTEAM.md), R2.
- **Every count in the report is set by assumptions**, not measurements: the idle time before a
  scale-to-zero host goes cold (120 s), the traffic pattern, the fault windows and the provider
  latencies. One change moves a count by up to eight times (`redteam/sensitivity.sh`). Only
  "caught" versus "not caught" survives.
- **The RISE Worker adapter** (`adapters/rise-worker/`) runs the real Worker source against
  recorded Jev answers through the fault proxy. `adapters/rise-worker/check.sh /path/to/RISE` is the
  phase 2 exit test; [results](docs/ADAPTER-RISE.md). It needs a RISE checkout and Node 22, so CI
  does not run it.
- **Not built yet:** the static trace page, and a Kev adapter. Kev is deferred by the owner:
  recording Kev's answers needs a Modal GPU deployment (RISE's Deploy Kev workflow), not authorized
  yet.
- **Out of scope for now:** the Fanout target (I6), dropped by the owner.

## Relationship to the Week 0 scaffold

The Week 0 workspace (`shoke-core`, `shoke-sim`, `shoke`, the acceptance-key simulator) was built
in an earlier session and was not available when this code was written. This workspace has its
own small core and the `shoke-history/v1` format from the Week 1 plan.
Before merging, reconcile the two cores: the history format and the invariants are the parts that
must agree (this workspace keeps its core as modules of one crate; see SIMPLIFY.md). The Fanout
target and I6 stay in the Week 0 simulator. Until the Week 0 scaffold is supplied, **this
workspace is the base**.

## Red team

[docs/REDTEAM.md](docs/REDTEAM.md) records an adversarial review of these claims, the evidence for
each finding, and what was fixed. `redteam/` holds the probes, and `redteam/search.sh` and
`redteam/sensitivity.sh` reproduce its numbers.

## Open decisions

The repository lives at `SyberLabs/sybershoke`. The license is decided: **no license is granted**,
all rights reserved. Still open: **name clearance** (others already use "sybershoke") and the
disclosure window before any third-party score is published.
