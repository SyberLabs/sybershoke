//! The menu a plan is chosen from, and reading a request the way a careful person would.
//!
//! The real menu has 28 questions; this model keeps the four the documented failures touch: pace,
//! sound, visuals and the book. [`expectations`] has two consumers on purpose: the checker (I4)
//! uses it as its oracle, and the model uses it to stand in for a well-behaved Jev or Kev, so the
//! bugs under test live in the pipeline around the model. These are the post-training report's
//! "rule verifiers"; `tests/golden/phrases.tsv` is the hand-labelled oracle that grades them.

pub const WPM: [u32; 5] = [150, 200, 250, 300, 350];
/// Ordered by loudness, so an index doubles as a loudness rank.
pub const SOUNDS: [&str; 4] = ["silent", "rain", "ambient", "synth"];
pub const VISUALS: [&str; 4] = ["off", "fractal", "stars", "neon"];
/// The project docs are unsure whether the catalogue holds 15 or 31 works; 15 is used here.
pub const BOOKS: u32 = 15;
pub const AMBIENT: u8 = 2;
pub const SYNTH: u8 = 3;
pub const FRACTAL: u8 = 1;
pub const NEON: u8 = 3;

/// A plan as raw numbers, so that out-of-menu answers can be represented and caught.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub wpm: u32,
    pub sound: u8,
    pub visual: u8,
    pub book: u8,
}

impl Plan {
    /// Everything off the menu, against a pace menu (the model's is [`WPM`]).
    pub fn problems(&self, wpm_menu: &[u32]) -> Vec<String> {
        let checks = [
            ("wpm", wpm_menu.contains(&self.wpm), self.wpm),
            (
                "sound",
                usize::from(self.sound) < SOUNDS.len(),
                self.sound.into(),
            ),
            (
                "visual",
                usize::from(self.visual) < VISUALS.len(),
                self.visual.into(),
            ),
            ("book", u32::from(self.book) < BOOKS, self.book.into()),
        ];
        checks
            .iter()
            .filter(|c| !c.1)
            .map(|(name, _, n)| format!("{name}={n} is not on the menu"))
            .collect()
    }

    /// The night-drive look: fast, loud and neon.
    #[must_use]
    pub fn night_drive(self) -> Plan {
        Plan {
            wpm: 300,
            sound: SYNTH,
            visual: NEON,
            ..self
        }
    }
}

/// What an explicit word obliges any correct plan to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    WpmAtLeast(u32),
    WpmAtMost(u32),
    LoudnessAtMost(u8),
    LoudnessAtLeast(u8),
    VisualOff,
}

impl Expect {
    /// The words in the request that create this expectation.
    pub fn cause(self) -> &'static str {
        match self {
            Expect::WpmAtLeast(_) => "fast",
            Expect::WpmAtMost(_) => "slow/sleep/calm",
            Expect::LoudnessAtMost(0) => "silent",
            Expect::LoudnessAtMost(_) => "quiet",
            Expect::LoudnessAtLeast(_) => "loud",
            Expect::VisualOff => "no visuals",
        }
    }

    pub fn satisfied_by(self, p: &Plan) -> bool {
        match self {
            Expect::WpmAtLeast(n) => p.wpm >= n,
            Expect::WpmAtMost(n) => p.wpm <= n,
            Expect::LoudnessAtMost(n) => p.sound <= n,
            Expect::LoudnessAtLeast(n) => p.sound >= n,
            Expect::VisualOff => p.visual == 0,
        }
    }

    /// Push a plan toward what the request asks for: the well-behaved model's step.
    pub fn apply(self, p: &mut Plan) {
        match self {
            Expect::WpmAtLeast(n) if p.wpm < n => p.wpm = 300,
            Expect::WpmAtMost(n) if p.wpm > n => p.wpm = 150,
            Expect::WpmAtLeast(_) | Expect::WpmAtMost(_) => {}
            Expect::LoudnessAtMost(n) => p.sound = p.sound.min(n),
            Expect::LoudnessAtLeast(n) => p.sound = p.sound.max(n),
            Expect::VisualOff => p.visual = 0,
        }
    }

    /// A one-line explanation of a violation, for reports.
    pub fn explain(self, p: &Plan) -> String {
        let cause = self.cause();
        let sound = |n: u8| SOUNDS.get(usize::from(n)).copied().unwrap_or("?");
        match self {
            Expect::WpmAtLeast(n) => format!("\"{cause}\" needs wpm >= {n}, got {}", p.wpm),
            Expect::WpmAtMost(n) => format!("\"{cause}\" needs wpm <= {n}, got {}", p.wpm),
            Expect::LoudnessAtMost(n) => {
                format!(
                    "\"{cause}\" needs sound rank <= {n} ({}), got {} ({})",
                    sound(n),
                    p.sound,
                    sound(p.sound)
                )
            }
            Expect::LoudnessAtLeast(n) => {
                format!(
                    "\"{cause}\" needs sound rank >= {n} ({}), got {}",
                    sound(n),
                    p.sound
                )
            }
            Expect::VisualOff => format!("\"{cause}\" needs visuals off, got visual={}", p.visual),
        }
    }
}

/// Lower-case alphanumeric words. Punctuation and case never matter.
pub fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The cache key: words joined by single spaces.
pub fn normalize(s: &str) -> String {
    words(s).join(" ")
}

/// A negation just before word `i`, looking past intensifiers: "not too fast" is not a fast request.
fn negated(ws: &[String], i: usize) -> bool {
    let intensifier = |w: &String| matches!(w.as_str(), "too" | "very" | "so" | "that" | "really");
    let before = ws[..i].iter().rev().find(|w| !intensifier(w));
    before.is_some_and(|w| {
        matches!(
            w.as_str(),
            "not" | "no" | "never" | "dont" | "t" | "without" | "nothing"
        )
    })
}

fn has_any(ws: &[String], list: &[&str]) -> bool {
    ws.iter().enumerate().any(|(i, w)| {
        // "fast asleep" means deeply asleep, not a fast pace.
        let idiom = w == "fast" && ws.get(i + 1).is_some_and(|n| n == "asleep");
        list.contains(&w.as_str()) && !negated(ws, i) && !idiom
    })
}

/// A word from `first`, then optionally "any" or "moving", then a word from `second`:
/// "no music", "without any audio", "no moving visuals".
fn has_pair(ws: &[String], first: &[&str], second: &[&str]) -> bool {
    ws.iter()
        .enumerate()
        .filter(|(_, w)| first.contains(&w.as_str()))
        .any(|(i, _)| {
            let next = ws[i + 1..].iter().find(|w| *w != "any" && *w != "moving");
            next.is_some_and(|w| second.contains(&w.as_str()))
        })
}

fn has_seq(ws: &[String], seq: &[&str]) -> bool {
    ws.windows(seq.len())
        .any(|win| win.iter().zip(seq).all(|(a, b)| a == b))
}

const FAST: &[&str] = &["fast", "quick", "rapid"];
const SLOW: &[&str] = &[
    "slow", "slowly", "sleep", "sleepy", "asleep", "nap", "bed", "bedtime", "calm", "relax",
    "relaxing", "gentle",
];
const SILENT: &[&str] = &["silent", "silence", "mute", "muted"];
const NO_SOUND: &[&str] = &["no", "without", "skip", "avoid", "mute", "zero"];
const SOUND: &[&str] = &[
    "sound",
    "sounds",
    "audio",
    "music",
    "soundscape",
    "beat",
    "soundtrack",
];
const QUIET: &[&str] = &["quiet", "quietly", "soft", "hushed"];
const LOUD: &[&str] = &["loud", "louder", "loudly"];
const NO_VISUAL: &[&str] = &["no", "without", "skip", "avoid", "disable"];
const VISUAL: &[&str] = &["visual", "visuals", "animation", "motion"];
const VISUALS_OFF: [&[&str]; 8] = [
    &["turn", "off", "visuals"],
    &["visuals", "off"],
    &["visual", "off"],
    &["dark", "screen"],
    &["black", "screen"],
    &["just", "read"],
    &["text", "only"],
    &["reading", "only"],
];

/// What an explicit request obliges any correct plan to do. Conflicting words ("fast" and "slow",
/// "loud" and "quiet") produce no expectation rather than a wrong one. The phrasings for no sound
/// and no visuals follow the RISE Worker's own tests of explicit words.
pub fn expectations(text: &str) -> Vec<Expect> {
    let ws = words(text);
    let (fast, slow) = (has_any(&ws, FAST), has_any(&ws, SLOW));
    let silent =
        has_any(&ws, SILENT) || has_pair(&ws, NO_SOUND, SOUND) || has_seq(&ws, &["sound", "off"]);
    let (quiet, loud) = (has_any(&ws, QUIET), has_any(&ws, LOUD));
    let no_visuals =
        has_pair(&ws, NO_VISUAL, VISUAL) || VISUALS_OFF.iter().any(|s| has_seq(&ws, s));
    let sound = match (loud, silent, quiet) {
        (false, true, _) => Some(Expect::LoudnessAtMost(0)),
        (false, false, true) => Some(Expect::LoudnessAtMost(1)),
        (true, false, false) => Some(Expect::LoudnessAtLeast(AMBIENT)),
        _ => None, // nothing asked, or "loud" contradicts "silent" or "quiet"
    };
    let pace = [
        (fast && !slow).then_some(Expect::WpmAtLeast(250)),
        (slow && !fast).then_some(Expect::WpmAtMost(200)),
    ];
    pace.into_iter()
        .chain([sound, no_visuals.then_some(Expect::VisualOff)])
        .flatten()
        .collect()
}

/// Which keyword rule decides that a request is "night drive".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NightDrive {
    /// A phrase (`tokyo drift`, `night drive`), and nothing that asks for calm or silence.
    /// This is the narrowing the post-training report proposes.
    Narrow,
    /// Any of the bare words `racing`, `neon`, `tokyo`, `drift`, whatever surrounds them: the
    /// modelled shape of the real `requestsNightDrive` misfire on "drift off to sleep".
    Bare,
}

const BLOCKS_NIGHT_DRIVE: &[&str] = &[
    "slow", "slowly", "quiet", "quietly", "calm", "sleep", "sleepy", "silent", "silence", "relax",
    "relaxing", "gentle", "no", "not", "without",
];

pub fn requests_night_drive(text: &str, mode: NightDrive) -> bool {
    let ws = words(text);
    match mode {
        NightDrive::Bare => ws
            .iter()
            .any(|w| matches!(w.as_str(), "racing" | "neon" | "tokyo" | "drift")),
        NightDrive::Narrow => {
            let phrase = has_seq(&ws, &["tokyo", "drift"]) || has_seq(&ws, &["night", "drive"]);
            let blocked = ws.iter().any(|w| BLOCKS_NIGHT_DRIVE.contains(&w.as_str()));
            // The look must never overrule an explicit word that asks for less, however phrased.
            let less =
                |e: &Expect| !matches!(e, Expect::WpmAtLeast(_) | Expect::LoudnessAtLeast(_));
            phrase && !blocked && !expectations(text).iter().any(less)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Expect::{LoudnessAtMost, VisualOff, WpmAtLeast, WpmAtMost};

    #[test]
    fn plans_on_and_off_the_menu() {
        assert_eq!(
            Plan {
                wpm: 300,
                sound: SYNTH,
                visual: NEON,
                book: 14
            }
            .problems(&WPM),
            Vec::<String>::new()
        );
        assert_eq!(
            Plan {
                wpm: 999,
                sound: 9,
                visual: 7,
                book: 40
            }
            .problems(&WPM)
            .len(),
            4
        );
    }

    #[test]
    fn normalize_ignores_case_space_and_punctuation() {
        assert_eq!(normalize("  Tokyo   DRIFT!! "), "tokyo drift");
        assert_eq!(normalize("tokyo drift"), normalize("TOKYO, drift."));
    }

    #[test]
    fn pace_rules() {
        assert_eq!(expectations("fast and funny"), vec![WpmAtLeast(250)]);
        assert_eq!(expectations("drift off to sleep"), vec![WpmAtMost(200)]);
        assert!(
            expectations("fast but slow").is_empty(),
            "conflict gives no pace rule"
        );
        assert!(
            expectations("not slow").is_empty(),
            "negated word is ignored"
        );
        assert!(
            expectations("not too fast").is_empty(),
            "negation looks past intensifiers"
        );
    }

    #[test]
    fn sound_and_visual_rules() {
        assert_eq!(expectations("silent reading"), vec![LoudnessAtMost(0)]);
        assert_eq!(expectations("quiet evening"), vec![LoudnessAtMost(1)]);
        assert_eq!(expectations("just read, no visuals"), vec![VisualOff]);
        assert_eq!(expectations("no sound"), vec![LoudnessAtMost(0)]);
        assert_eq!(expectations("without any moving visuals"), vec![VisualOff]);
        assert_eq!(expectations("epic battle"), Vec::new());
    }

    #[test]
    fn night_drive_narrow_rejects_the_misfires() {
        assert!(requests_night_drive("tokyo drift", NightDrive::Narrow));
        assert!(requests_night_drive("Night  Drive", NightDrive::Narrow));
        for misfire in [
            "drift off to sleep",
            "tokyo drift but slow",
            "tokyo drift, no visuals",
            "neon racing",
        ] {
            assert!(
                !requests_night_drive(misfire, NightDrive::Narrow),
                "{misfire}"
            );
        }
    }

    #[test]
    fn night_drive_bare_reproduces_the_misfire() {
        assert!(requests_night_drive("drift off to sleep", NightDrive::Bare));
        assert!(requests_night_drive("neon racing", NightDrive::Bare));
        assert!(!requests_night_drive("epic battle", NightDrive::Bare));
    }

    #[test]
    fn rule_explanations_name_the_cause() {
        let p = Plan {
            wpm: 300,
            sound: 3,
            visual: 3,
            book: 0,
        };
        let r = expectations("drift off to sleep");
        assert!(!r[0].satisfied_by(&p));
        assert!(r[0]
            .explain(&p)
            .contains("\"slow/sleep/calm\" needs wpm <= 200, got 300"));
    }
}
