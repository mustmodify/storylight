//! The Filter card's rule, in one place for the tools (#1091): which frames a filter shows, and the card's counts.
//!
//! The value is the string the page keeps (`ui/frame-flags.js` `FILTER_LETTERS`/`filterParts`): the flags to show as letters, `p` pick, `k` keep, `u` undecided,
//! `r` reject, then an optional `s` for Shortlisted, which narrows the flag choice (AND, never widens it). `all` = `pkur`, `picks` = `p`; no
//! flag letter shows nothing. A tool also takes the same filter as `{flags, shortlisted}`.
//!
//! The page has its own copy of the rule. Both are run against `crates/library/filter_cases.json` (this module's tests; tools/ui-smoke's checks.js), so
//! they cannot disagree unseen. A new filter kind goes into this type, `frame-flags.js` and that file in ONE change.

use serde_json::Value;

/// The fields a filter has. The case file's `fields` must name exactly these (a test), and so must the page's `filterParts` result.
pub const FIELDS: [&str; 2] = ["flags", "shortlisted"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub picks: bool,
    pub kept: bool,
    pub unflagged: bool,
    pub rejects: bool,
    pub shortlisted: bool,
}

/// The Filter card's counts over a whole collection (not what the filter shows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub picks: usize,
    pub kept: usize,
    pub unflagged: usize,
    pub rejects: usize,
    pub shortlisted: usize,
}

impl Filter {
    /// The filter for the page's string. An unknown letter is an Err (a mistyped filter must not show everything).
    pub fn parse(s: &str) -> Result<Filter, String> {
        let l = match s.trim() {
            "all" => "pkur",
            "picks" => "p",
            other => other,
        };
        let mut f = Filter { picks: false, kept: false, unflagged: false, rejects: false, shortlisted: false };
        for c in l.chars() {
            match c {
                'p' => f.picks = true,
                'k' => f.kept = true,
                'u' => f.unflagged = true,
                'r' => f.rejects = true,
                's' => f.shortlisted = true,
                _ => return Err(format!("filter is the letters p (picks), k (kept), u (undecided), r (rejects) and s (shortlisted), or all / picks, not '{s}'.")),
            }
        }
        Ok(f)
    }

    /// The filter from a tool argument: the page's string, or `{flags: "pu", shortlisted: true}`.
    pub fn from_value(v: &Value) -> Result<Filter, String> {
        match v {
            Value::String(s) => Filter::parse(s),
            Value::Object(m) => {
                let flags = m.get("flags").and_then(Value::as_str).unwrap_or("pkur");
                let mut f = Filter::parse(flags)?;
                if f.shortlisted {
                    return Err("filter.flags is the letters p, k, u, r; Shortlisted is filter.shortlisted: true.".into());
                }
                f.shortlisted = m.get("shortlisted").and_then(Value::as_bool).unwrap_or(false);
                Ok(f)
            }
            _ => Err("filter is a string like \"pk\" or {flags, shortlisted}.".into()),
        }
    }

    /// The flag letters, as the page's `filterParts(filter).flags`.
    pub fn flags(&self) -> String {
        [(self.picks, 'p'), (self.kept, 'k'), (self.unflagged, 'u'), (self.rejects, 'r')].iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect()
    }

    /// Does a frame with this flag (1 pick, 2 keep, -1 reject, 0 none) and shortlist state survive?
    pub fn matches(&self, flag: i8, shortlisted: bool) -> bool {
        if self.shortlisted && !shortlisted {
            return false;
        }
        match flag {
            1 => self.picks,
            2 => self.kept,
            -1 => self.rejects,
            _ => self.unflagged,
        }
    }
}

/// The card's counts over `(flag, shortlisted)` of every frame.
pub fn counts(frames: impl IntoIterator<Item = (i8, bool)>) -> Counts {
    let mut n = Counts::default();
    for (flag, s) in frames {
        match flag {
            1 => n.picks += 1,
            2 => n.kept += 1,
            -1 => n.rejects += 1,
            _ => n.unflagged += 1,
        }
        if s {
            n.shortlisted += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cases() -> Value {
        serde_json::from_str(include_str!("../filter_cases.json")).unwrap()
    }
    fn frames(c: &Value) -> Vec<(String, i8, bool)> {
        c["frames"].as_array().unwrap().iter().map(|f| (f["id"].as_str().unwrap().to_string(), f["flag"].as_i64().unwrap() as i8, f["shortlisted"].as_bool().unwrap())).collect()
    }

    /// The shared cases: parse, who passes, and the card's counts.
    #[test]
    fn the_shared_cases_hold_for_the_rust_filter() {
        let c = cases();
        let fr = frames(&c);
        for p in c["parse"].as_array().unwrap() {
            let f = Filter::parse(p["filter"].as_str().unwrap()).unwrap();
            assert_eq!(f.flags(), p["flags"].as_str().unwrap(), "{p}");
            assert_eq!(f.shortlisted, p["shortlisted"].as_bool().unwrap(), "{p}");
        }
        for p in c["passing"].as_array().unwrap() {
            let f = Filter::parse(p["filter"].as_str().unwrap()).unwrap();
            let got: String = fr.iter().filter(|(_, fl, s)| f.matches(*fl, *s)).map(|(id, ..)| id.as_str()).collect();
            assert_eq!(got, p["frames"].as_str().unwrap(), "{p}");
        }
        let n = counts(fr.iter().map(|(_, fl, s)| (*fl, *s)));
        let want = &c["counts"];
        assert_eq!(n.kept, want["kept"].as_u64().unwrap() as usize);
        assert_eq!((n.picks, n.unflagged, n.rejects, n.shortlisted), (want["picks"].as_u64().unwrap() as usize, want["unflagged"].as_u64().unwrap() as usize, want["rejects"].as_u64().unwrap() as usize, want["shortlisted"].as_u64().unwrap() as usize));
    }

    /// The cases name exactly the filter's fields and exercise every one of them: each flag letter and Shortlisted on and off, in parse, and a passing case
    /// that keeps and one that drops a frame for each flag and for the shortlist.
    #[test]
    fn the_cases_cover_every_field_and_the_fields_are_the_types() {
        let c = cases();
        let fields: Vec<&str> = c["fields"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(fields, FIELDS, "the case file's fields are the Rust filter's");
        let parses = c["parse"].as_array().unwrap();
        for letter in ['p', 'k', 'u', 'r'] {
            assert!(parses.iter().any(|p| p["flags"].as_str().unwrap().contains(letter)), "no parse case has flag {letter}");
            assert!(parses.iter().any(|p| !p["flags"].as_str().unwrap().contains(letter)), "no parse case lacks flag {letter}");
        }
        assert!(parses.iter().any(|p| p["shortlisted"] == json!(true)) && parses.iter().any(|p| p["shortlisted"] == json!(false)));
        let fr = frames(&c);
        for flag in [1i8, 2, 0, -1] {
            for s in [true, false] {
                assert!(fr.iter().any(|(_, f, sl)| *f == flag && *sl == s), "no frame with flag {flag}, shortlisted {s}");
            }
        }
        // a case where Shortlisted alone changes the answer: same flags, with and without s
        let passing = c["passing"].as_array().unwrap();
        assert!(passing.iter().any(|p| p["filter"] == json!("pkurs")) && passing.iter().any(|p| p["filter"] == json!("all")));
    }

    #[test]
    fn a_tool_takes_the_pages_string_or_the_object_and_refuses_a_mistyped_one() {
        assert_eq!(Filter::from_value(&json!("ps")).unwrap(), Filter::from_value(&json!({"flags": "p", "shortlisted": true})).unwrap());
        assert!(Filter::from_value(&json!("pick")).is_err(), "the word is not a letter set");
        assert!(Filter::from_value(&json!({"flags": "ps"})).is_err());
        assert!(Filter::from_value(&json!(3)).is_err());
    }
}
