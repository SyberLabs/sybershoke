//! Week 1 exit test: every hand-written history gives the expected verdict, and names the
//! offending request. The files are the specification of what each invariant means.

#![allow(clippy::unwrap_used)] // tests may panic

use std::path::PathBuf;
use sybershoke::check::{check, default_set, Inv, SHOWN};
use sybershoke::history::History;

struct Case {
    name: String,
    history: History,
    expect: Vec<Inv>,
    require_floor: bool,
}

/// Each `.hist` file names its verdict in a `# expect: I2 I4` (or `none`) line, and may ask for
/// I7 with `# flags: require-floor`.
fn cases() -> Vec<Case> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut out: Vec<Case> = std::fs::read_dir(dir)
        .expect("golden dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "hist"))
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).unwrap();
            let expect = text
                .lines()
                .find_map(|l| l.strip_prefix("# expect:"))
                .unwrap_or_else(|| panic!("{name}: no `# expect:`"));
            let expect = expect
                .split_whitespace()
                .filter(|v| *v != "none")
                .map(|v| Inv::parse(v).unwrap())
                .collect();
            let require_floor = text.lines().any(|l| l.trim() == "# flags: require-floor");
            let history = History::from_text(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            Case {
                name,
                history,
                expect,
                require_floor,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[test]
fn every_golden_history_gives_its_expected_verdict_and_names_the_request() {
    let cases = cases();
    assert!(
        cases.len() >= 8,
        "golden set shrank to {} files",
        cases.len()
    );
    for c in &cases {
        let report = check(&default_set(c.require_floor), &c.history);
        assert_eq!(
            report.failing(),
            c.expect,
            "{}:\n{}",
            c.name,
            report.render(SHOWN)
        );
        for inv in &c.expect {
            let vs = report.violations_of(*inv);
            assert!(
                vs.iter().all(|v| v.subject.starts_with('r')),
                "{}: subject should be a request id: {vs:?}",
                c.name
            );
        }
    }
}

#[test]
fn golden_files_survive_a_round_trip() {
    for c in cases() {
        assert_eq!(
            c.history,
            History::from_text(&c.history.to_text()).unwrap(),
            "{}",
            c.name
        );
    }
}

#[test]
fn i7_is_silent_without_the_flag() {
    let case = cases()
        .into_iter()
        .find(|c| c.name == "i7_no_plan.hist")
        .unwrap();
    assert!(check(&default_set(false), &case.history).passed());
}
