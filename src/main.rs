//! `shoke`: shock a system, then check what happened.

use std::process::ExitCode;
use sybershoke::campaign::{minimal, sweep, SweepOpts};
use sybershoke::check::{check, deadline_scope, default_set, limits, Inv, SHOWN};
use sybershoke::faults::{JevFault, Mix};
use sybershoke::history::History;
use sybershoke::provider::Profile;
use sybershoke::sim::{simulate, Bug, Config, Scenario};

const USAGE: &str = "\
shoke: shock a system, then check what happened

USAGE
  shoke run     [options]     simulate one seeded scenario, check it, exit 1 on a violation
  shoke sweep   [options]     many seeds: how often is each invariant broken
  shoke shrink  [options]     reduce the faults of one failing seed to a minimal set
  shoke check   FILE [--require-floor] [--all]
                              check a shoke-history/v1 file written by anything
  shoke report  [--seeds N]   the full campaign as markdown (see scripts/report.sh)
  shoke bugs                  list the seeded bugs

OPTIONS
  --seed N          scenario seed (run, shrink) or first seed (sweep)      [0]
  --seeds N         number of seeds (sweep, report)                        [200]
  --requests N      requests per scenario                                  [60]
  --faults N        injected faults per scenario                           [2]
  --mix CLASS       fault class: all|http|slow|cold|truncate|menu          [all]
  --profile P       jev | kev-warm | kev-cold                              [jev]
  --floor           the system under test has a preset floor
  --require-floor   also check I7: every request is answered with a plan
  --bug NAME        enable a seeded bug (repeatable; see `shoke bugs`)
  --out FILE        write the history to FILE (run)
  --invariant ID    the invariant to shrink for (shrink)                   [first failing]
  --shrink          in sweep: also shrink the first failing seed of each invariant
  --max-runs N      shrinker budget                                        [500]
  --all             in check: print every violation, not the first five

EXIT CODES
  0 no violation   1 violation found   2 usage or input error
";

struct Opts {
    seed: u64,
    seeds: u64,
    requests: usize,
    faults: usize,
    mix: Mix,
    max_runs: u32,
    require_floor: bool,
    shrink: bool,
    all: bool,
    out: Option<String>,
    invariant: Option<Inv>,
    cfg: Config,
    positional: Vec<String>,
}

fn num<T: std::str::FromStr>(flag: &str, v: &str) -> Result<T, String> {
    v.parse()
        .map_err(|_| format!("{flag}: `{v}` is not a valid number"))
}

fn named<T>(what: &str, v: &str, parse: fn(&str) -> Option<T>) -> Result<T, String> {
    parse(v).ok_or_else(|| format!("unknown {what} `{v}`"))
}

impl Opts {
    fn parse(args: &[String]) -> Result<Opts, String> {
        let mut o = Opts {
            seed: 0,
            seeds: 200,
            requests: 60,
            faults: 2,
            mix: Mix::All,
            max_runs: 500,
            require_floor: false,
            shrink: false,
            all: false,
            out: None,
            invariant: None,
            cfg: Config::new(Profile::Jev),
            positional: Vec::new(),
        };
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--floor" => o.cfg.floor = true,
                "--require-floor" => o.require_floor = true,
                "--shrink" => o.shrink = true,
                "--all" => o.all = true,
                flag if flag.starts_with("--") => o.set(flag, it.next().map(String::as_str))?,
                _ => o.positional.push(arg.clone()),
            }
        }
        Ok(o)
    }

    fn set(&mut self, flag: &str, value: Option<&str>) -> Result<(), String> {
        let v = || value.ok_or_else(|| format!("{flag} needs a value"));
        match flag {
            "--seed" => self.seed = num(flag, v()?)?,
            "--seeds" => self.seeds = num(flag, v()?)?,
            "--requests" => self.requests = num(flag, v()?)?,
            "--faults" => self.faults = num(flag, v()?)?,
            "--max-runs" => self.max_runs = num(flag, v()?)?,
            "--mix" => self.mix = named("fault class", v()?, Mix::parse)?,
            "--profile" => self.cfg.profile = named("profile", v()?, Profile::parse)?,
            "--bug" => {
                let name = v()?;
                let bug = Bug::parse(name)
                    .ok_or_else(|| format!("unknown bug `{name}` (try `shoke bugs`)"))?;
                self.cfg.bugs.insert(bug);
            }
            "--invariant" => self.invariant = Some(named("invariant", v()?, Inv::parse)?),
            "--out" => self.out = Some(v()?.to_string()),
            _ => return Err(format!("unknown option `{flag}`")),
        }
        Ok(())
    }

    /// Inputs that would otherwise report a PASS for work that was never done.
    fn generated(&self) -> Result<Scenario, String> {
        if let Some(extra) = self.positional.first() {
            return Err(format!("unexpected argument `{extra}`"));
        }
        if self.requests == 0 {
            return Err("--requests must be at least 1".into());
        }
        Ok(Scenario::generate(
            self.seed,
            self.requests,
            self.faults,
            self.mix,
        ))
    }

    fn seed_range(&self) -> Result<(), String> {
        match self.seeds.checked_sub(1).map(|n| self.seed.checked_add(n)) {
            None => Err("--seeds must be at least 1".into()),
            Some(None) => Err(format!(
                "seeds {} + {} run past the largest seed",
                self.seed, self.seeds
            )),
            Some(Some(_)) => Ok(()),
        }
    }

    fn describe(&self) -> String {
        let floor = if self.cfg.floor { "on" } else { "off" };
        let (profile, bugs, mix) = (
            self.cfg.profile.name(),
            self.cfg.bug_names(),
            self.mix.name(),
        );
        format!(
            "profile={profile} floor={floor} bugs={bugs} mix={mix} faults={} requests={}",
            self.faults, self.requests
        )
    }
}

fn verdict(passed: bool) -> ExitCode {
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn fault_lines(faults: &[JevFault]) -> String {
    if faults.is_empty() {
        return "  (no faults)\n".into();
    }
    faults
        .iter()
        .fold(String::new(), |out, f| out + &format!("  {f}\n"))
}

fn cmd_run(o: &Opts) -> Result<ExitCode, String> {
    let sc = o.generated()?;
    let history = simulate(&o.cfg, &sc);
    if let Some(path) = &o.out {
        std::fs::write(path, history.to_text()).map_err(|e| format!("cannot write {path}: {e}"))?;
    }
    let report = check(&default_set(o.require_floor), &history);
    println!("run  seed={} {}", o.seed, o.describe());
    print!(
        "faults:\n{}{}",
        fault_lines(&sc.faults),
        report.render(SHOWN)
    );
    if let Some(path) = &o.out {
        println!("history written to {path}");
    }
    Ok(verdict(report.passed()))
}

fn print_minimal(o: &Opts, sc: &Scenario, inv: Inv) {
    let out = minimal(&o.cfg, sc, inv, o.max_runs);
    let (id, seed, before) = (inv.id(), sc.seed, sc.faults.len());
    println!(
        "  {id} seed {seed}: {before} fault(s) -> {} after {} runs",
        out.faults.len(),
        out.runs
    );
    print!("{}", fault_lines(&out.faults));
}

fn cmd_sweep(o: &Opts) -> Result<ExitCode, String> {
    o.generated()?;
    o.seed_range()?;
    let invs = default_set(o.require_floor);
    let opts = SweepOpts {
        start: o.seed,
        seeds: o.seeds,
        requests: o.requests,
        faults: o.faults,
        mix: o.mix,
    };
    let result = sweep(&o.cfg, &opts, &invs);
    println!("sweep {} seeds={} (from {})", o.describe(), o.seeds, o.seed);
    for inv in invs {
        let first = result
            .first_seed(inv)
            .map(|s| format!("  first failing seed {s}"))
            .unwrap_or_default();
        println!(
            "{:<4}{:<28}{:>5}/{}{first}",
            inv.id(),
            inv.name(),
            result.count(inv),
            o.seeds
        );
    }
    if o.shrink && !result.0.is_empty() {
        println!("shrunk:");
        for (inv, (_, seed)) in &result.0 {
            print_minimal(
                o,
                &Scenario::generate(*seed, o.requests, o.faults, o.mix),
                *inv,
            );
        }
    }
    Ok(verdict(result.0.is_empty()))
}

fn cmd_shrink(o: &Opts) -> Result<ExitCode, String> {
    let sc = o.generated()?;
    let failing = check(&default_set(o.require_floor), &simulate(&o.cfg, &sc)).failing();
    let inv = match o.invariant.or(failing.first().copied()) {
        None => return Err("this seed does not fail any invariant; nothing to shrink".into()),
        Some(inv) if !failing.contains(&inv) => {
            return Err(format!(
                "seed {} does not fail {}; it fails {failing:?}",
                o.seed,
                inv.id()
            ))
        }
        Some(inv) => inv,
    };
    println!("shrink {}", o.describe());
    print_minimal(o, &sc, inv);
    Ok(ExitCode::SUCCESS)
}

fn cmd_check(o: &Opts) -> Result<ExitCode, String> {
    let path = match o.positional.as_slice() {
        [path] => path,
        [] => return Err("check needs a FILE".into()),
        [_, extra, ..] => return Err(format!("unexpected argument `{extra}`")),
    };
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let history = History::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
    let (deadline, cap) = limits(&history).map_err(|e| format!("{path}: {e}"))?;
    let scope = format!(
        "{:?}",
        deadline_scope(&history).map_err(|e| format!("{path}: {e}"))?
    )
    .to_lowercase();
    if history.of_kind("req").next().is_none() {
        return Err(format!("{path}: no requests, so nothing to check"));
    }
    let report = check(&default_set(o.require_floor), &history);
    // The file sets its own bar, so say which bar was applied.
    let (events, meta) = (history.events.len(), history.meta.len());
    println!("check {path}  ({events} events, {meta} meta)  deadline_ms={deadline} max_calls={cap} deadline_scope={scope}");
    print!("{}", report.render(if o.all { usize::MAX } else { SHOWN }));
    Ok(verdict(report.passed()))
}

fn cmd_report(o: &Opts) -> Result<ExitCode, String> {
    o.generated()?;
    o.seed_range()?;
    print!(
        "{}",
        sybershoke::report::render(o.seeds, o.requests, o.faults, o.max_runs)
    );
    Ok(ExitCode::SUCCESS)
}

fn cmd_bugs() -> ExitCode {
    for b in Bug::ALL {
        println!("{:<24} {}  {}", b.name(), b.target().id(), b.describe());
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        print!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = Opts::parse(&args[1..]).and_then(|o| match cmd.as_str() {
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        "run" => cmd_run(&o),
        "sweep" => cmd_sweep(&o),
        "shrink" => cmd_shrink(&o),
        "check" => cmd_check(&o),
        "report" => cmd_report(&o),
        "bugs" => Ok(cmd_bugs()),
        other => Err(format!("unknown command `{other}` (try `shoke help`)")),
    });
    result.unwrap_or_else(|msg| {
        eprintln!("shoke: {msg}");
        ExitCode::from(2)
    })
}
