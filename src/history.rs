//! `shoke-history/v1`: one event per line, plain text. A line is `meta key=value` or
//! `<time_ms> <kind> key=value ...`. Kinds and keys are tokens (`A-Za-z0-9_.-`). Values are
//! percent-encoded: every byte except letters, digits and `- . _ ~ : , /` becomes `%XX`, so a
//! value never holds a space, `=` or a newline. Blank lines and `#` comments are ignored.

use std::fmt;

pub const FORMAT: &str = "shoke-history/v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub t: u64,
    pub kind: String,
    pub fields: Vec<(String, String)>,
}

impl Event {
    pub fn new(t: u64, kind: &str) -> Self {
        debug_assert!(is_token(kind), "bad event kind {kind:?}");
        Event {
            t,
            kind: kind.to_string(),
            fields: Vec::new(),
        }
    }

    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // numbers and strings alike
    pub fn with(mut self, key: &str, value: impl ToString) -> Self {
        debug_assert!(is_token(key), "bad field key {key:?}");
        self.fields.push((key.to_string(), value.to_string()));
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        lookup(&self.fields, key)
    }
}

fn lookup<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    /// Keys may repeat, for example one `fault` line per fault.
    pub meta: Vec<(String, String)>,
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based; 0 when the input has no lines at all.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            0 => write!(f, "{}", self.message),
            n => write!(f, "line {n}: {}", self.message),
        }
    }
}

impl std::error::Error for ParseError {}

impl History {
    #[allow(clippy::needless_pass_by_value)] // numbers and strings alike
    pub fn add_meta(&mut self, key: &str, value: impl ToString) {
        debug_assert!(is_token(key), "bad meta key {key:?}");
        self.meta.push((key.to_string(), value.to_string()));
    }

    pub fn meta(&self, key: &str) -> Option<&str> {
        lookup(&self.meta, key)
    }

    /// Order events by time. Stable: same-instant events keep the order they were recorded in.
    pub fn sort(&mut self) {
        self.events.sort_by_key(|e| e.t);
    }

    pub fn of_kind<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Event> + 'a {
        self.events.iter().filter(move |e| e.kind == kind)
    }

    pub fn to_text(&self) -> String {
        let mut out = format!("{FORMAT}\n");
        for (k, v) in &self.meta {
            out += &format!("meta {k}={}\n", encode(v));
        }
        for e in &self.events {
            out += &format!("{} {}", e.t, e.kind);
            for (k, v) in &e.fields {
                out += &format!(" {k}={}", encode(v));
            }
            out.push('\n');
        }
        out
    }

    /// # Errors
    /// The first malformed line, with its number.
    pub fn from_text(text: &str) -> Result<History, ParseError> {
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.trim()))
            .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'));
        let bad_header = match lines.next() {
            Some((_, FORMAT)) => None,
            Some((line, found)) => {
                Some((line, format!("expected header `{FORMAT}`, found `{found}`")))
            }
            None => Some((0, format!("empty input: expected header `{FORMAT}`"))),
        };
        if let Some((line, message)) = bad_header {
            return Err(ParseError { line, message });
        }
        let mut h = History::default();
        for (line, text) in lines {
            parse_line(&mut h, text).map_err(|message| ParseError { line, message })?;
        }
        Ok(h)
    }
}

fn parse_line(h: &mut History, line: &str) -> Result<(), String> {
    let mut parts = line.split_whitespace();
    let first = parts.next().unwrap_or_default();
    if first == "meta" {
        let pairs: Vec<&str> = parts.collect();
        let [pair] = pairs[..] else {
            return Err("meta line takes exactly one key=value".into());
        };
        h.meta.push(parse_pair(pair)?);
        return Ok(());
    }
    let t = first
        .parse()
        .map_err(|_| format!("expected a time in ms, found `{first}`"))?;
    let kind = parts
        .next()
        .filter(|k| is_token(k))
        .ok_or_else(|| format!("bad or missing event kind in `{line}`"))?;
    let fields = parts.map(parse_pair).collect::<Result<_, _>>()?;
    h.events.push(Event {
        t,
        kind: kind.to_string(),
        fields,
    });
    Ok(())
}

fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn parse_pair(pair: &str) -> Result<(String, String), String> {
    let (k, v) = pair
        .split_once('=')
        .ok_or_else(|| format!("expected key=value, found `{pair}`"))?;
    if !is_token(k) {
        return Err(format!("bad key `{k}`"));
    }
    Ok((k.to_string(), decode(v)?))
}

fn encode(v: &str) -> String {
    let keep = |b: u8| b.is_ascii_alphanumeric() || b"-._~:,/".contains(&b);
    v.bytes()
        .map(|b| {
            if keep(b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn decode(v: &str) -> Result<String, String> {
    let bytes = v.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let hex = v
            .get(i + 1..i + 3)
            .ok_or_else(|| format!("truncated escape in `{v}`"))?;
        out.push(u8::from_str_radix(hex, 16).map_err(|_| format!("bad escape `%{hex}` in `{v}`"))?);
        i += 3;
    }
    String::from_utf8(out).map_err(|_| format!("value `{v}` is not valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> History {
        let mut h = History::default();
        h.add_meta("seed", 42);
        h.add_meta("note", "a b=c\n100%");
        let text = "tokyo drift, é ünï = 100%\nnext line";
        h.events
            .push(Event::new(500, "req").with("id", "r1").with("text", text));
        h.events
            .push(Event::new(503, "call").with("req", "r1").with("n", 1));
        h.events.push(Event::new(900, "empty").with("v", ""));
        h
    }

    #[test]
    fn round_trips_hostile_values_one_event_per_line() {
        let text = sample().to_text();
        assert!(text.starts_with("shoke-history/v1\n"));
        assert_eq!(text.lines().count(), 1 + 2 + 3);
        let back = History::from_text(&text).expect("parse");
        assert_eq!(sample(), back);
        assert_eq!(text, back.to_text());
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let text = "# leading comment\n\nshoke-history/v1\n# c\nmeta a=1\n\n5 x k=v\n";
        let h = History::from_text(text).unwrap();
        assert_eq!(h.meta("a"), Some("1"));
        assert_eq!(h.events.len(), 1);
        assert_eq!(h.events[0].get("k"), Some("v"));
    }

    #[test]
    fn rejects_bad_input_with_line_numbers() {
        assert!(History::from_text("").is_err());
        assert!(History::from_text("nope\n").is_err());
        for bad in [
            "abc x",
            "5 x k",
            "5 x k=%ZZ",
            "5 x k=%4",
            "meta a=1 b=2",
            "5 b@d",
            "meta",
        ] {
            let e = History::from_text(&format!("shoke-history/v1\n{bad}\n")).unwrap_err();
            assert_eq!(e.line, 2, "{bad}");
        }
    }

    #[test]
    fn sort_is_stable() {
        let events = vec![Event::new(5, "b"), Event::new(1, "a"), Event::new(5, "c")];
        let mut h = History {
            events,
            ..History::default()
        };
        h.sort();
        let kinds: Vec<_> = h.events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["a", "b", "c"]);
    }

    #[test]
    fn repeated_meta_keys_are_kept() {
        let mut h = History::default();
        h.add_meta("fault", "a");
        h.add_meta("fault", "b");
        let back = History::from_text(&h.to_text()).unwrap();
        assert_eq!(back.meta.len(), 2);
        assert_eq!(back.meta("fault"), Some("a"));
    }
}
