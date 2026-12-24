//! The Filter card's rule, in one place for the tools (#1091): which frames a filter shows, and the card's counts.
//!
//! The value is the string the page keeps (`ui/frame-flags.js` `FILTER_LETTERS`/`filterParts`): the flags to show as letters, `p` pick, `k` keep, `u` undecided,
//! `r` reject, then an optional `s` for Shortlisted, which narrows the flag choice (AND, never widens it). `all` = `pkur`, `picks` = `p`; no
//! flag letter shows nothing. A tool also takes the same filter as `{flags, shortlisted, orientation}`.
//!
//! An optional `|` part narrows by the shape the photo shows (#1101): `p` portrait, `l` landscape, `o` other (square, or nearly). No `|` is every shape;
//! `pkur|` is none. A photo whose size is not stored yet passes under any choice, so a fresh import does not vanish until it is measured.
//!
//! The page has its own copy of the rule. Both are run against `crates/library/filter_cases.json` (this module's tests; tools/ui-smoke's checks.js), so
//! they cannot disagree unseen. A new filter kind goes into this type, `frame-flags.js` and that file in ONE change.

use serde_json::Value;

/// The fields a filter has. The case file's `fields` must name exactly these (a test), and so must the page's `filterParts` result.
pub const FIELDS: [&str; 3] = ["flags", "shortlisted", "orientation"];

/// The shape a photo shows: after the camera's rotation, the edit's quarter turns and its crop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
    /// Square, or within 5% of it.
    Other,
}

/// The one rule for the shape (the page's `orientationOf(shownAspect(path))`, and the cards' icons): `size` is the catalog's display-oriented width and
/// height, `crop` the edit's `[left, top, right, bottom, quarter_turns]` (`Catalog::crops_under`). `None` while no size is stored. Straighten does not
/// matter: it shrinks the crop evenly, so the shape stays.
pub fn orientation(size: Option<(u32, u32)>, crop: Option<[f32; 5]>) -> Option<Orientation> {
    let (w, h) = size?;
    let (mut w, mut h) = (f64::from(w), f64::from(h));
    if let Some([left, top, right, bottom, turns]) = crop {
        if (turns as i32) % 2 != 0 {
            std::mem::swap(&mut w, &mut h);
        }
        let (kw, kh) = (1.0 - f64::from(left) - f64::from(right), 1.0 - f64::from(top) - f64::from(bottom));
        if kw > 0.0 && kh > 0.0 {
            w *= kw;
            h *= kh;
        }
    }
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let ar = w / h;
    Some(if (ar - 1.0).abs() <= 0.05 { Orientation::Other } else if ar < 1.0 { Orientation::Portrait } else { Orientation::Landscape })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub picks: bool,
    pub kept: bool,
    pub unflagged: bool,
    pub rejects: bool,
    pub shortlisted: bool,
    /// The shapes shown, as `[portrait, landscape, other]`; `None` is every shape.
    pub orientation: Option<[bool; 3]>,
}

/// The Filter card's counts over a whole collection (not what the filter shows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub picks: usize,
    pub kept: usize,
    pub unflagged: usize,
    pub rejects: usize,
    pub shortlisted: usize,
    pub portrait: usize,
    pub landscape: usize,
    pub other: usize,
    /// No size stored yet.
    pub unmeasured: usize,
}

const SHAPES: [(char, &str); 3] = [('p', "portrait"), ('l', "landscape"), ('o', "other")];

/// `None` when all three are chosen: every shape.
fn shapes(chosen: [bool; 3]) -> Option<[bool; 3]> {
    (chosen != [true; 3]).then_some(chosen)
}

impl Filter {
    /// The filter for the page's string. An unknown letter is an Err (a mistyped filter must not show everything).
    pub fn parse(s: &str) -> Result<Filter, String> {
        let bad = || format!("filter is the letters p (picks), k (kept), u (undecided), r (rejects) and s (shortlisted), or all / picks, then optionally | and p (portrait), l (landscape), o (other), not '{s}'.");
        let (flags, shape) = match s.trim().split_once('|') {
            Some((a, b)) => (a, Some(b)),
            None => (s.trim(), None),
        };
        let l = match flags {
            "all" => "pkur",
            "picks" => "p",
            other => other,
        };
        let mut f = Filter { picks: false, kept: false, unflagged: false, rejects: false, shortlisted: false, orientation: None };
        for c in l.chars() {
            match c {
                'p' => f.picks = true,
                'k' => f.kept = true,
                'u' => f.unflagged = true,
                'r' => f.rejects = true,
                's' => f.shortlisted = true,
                _ => return Err(bad()),
            }
        }
        if let Some(shape) = shape {
            let mut chosen = [false; 3];
            for c in shape.chars() {
                chosen[SHAPES.iter().position(|(l, _)| *l == c).ok_or_else(bad)?] = true;
            }
            f.orientation = shapes(chosen);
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
                if flags.contains('|') {
                    return Err("filter.flags is the letters p, k, u, r; the shapes are filter.orientation: [\"portrait\", \"landscape\", \"other\"].".into());
                }
                if f.shortlisted {
                    return Err("filter.flags is the letters p, k, u, r; Shortlisted is filter.shortlisted: true.".into());
                }
                f.shortlisted = m.get("shortlisted").and_then(Value::as_bool).unwrap_or(false);
                if let Some(list) = m.get("orientation").filter(|v| !v.is_null()) {
                    let bad = || "filter.orientation is a list of \"portrait\", \"landscape\" and \"other\".".to_string();
                    let mut chosen = [false; 3];
                    for name in list.as_array().ok_or_else(bad)? {
                        chosen[SHAPES.iter().position(|(_, n)| name.as_str() == Some(n)).ok_or_else(bad)?] = true;
                    }
                    f.orientation = shapes(chosen);
                }
                Ok(f)
            }
            _ => Err("filter is a string like \"pk\" or {flags, shortlisted, orientation}.".into()),
        }
    }

    /// The flag letters, as the page's `filterParts(filter).flags`.
    pub fn flags(&self) -> String {
        [(self.picks, 'p'), (self.kept, 'k'), (self.unflagged, 'u'), (self.rejects, 'r')].iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect()
    }

    /// The chosen shapes' letters, `plo` when it does not narrow by shape.
    pub fn shape_letters(&self) -> String {
        let chosen = self.orientation.unwrap_or([true; 3]);
        SHAPES.iter().zip(chosen).filter(|(_, on)| *on).map(|((c, _), _)| *c).collect()
    }

    /// The filter as the page's string.
    pub fn text(&self) -> String {
        let mut s = self.flags();
        if self.shortlisted {
            s.push('s');
        }
        if self.orientation.is_some() {
            s.push('|');
            s.push_str(&self.shape_letters());
        }
        s
    }

    /// Does a frame with this flag (1 pick, 2 keep, -1 reject, 0 none), shortlist state and shape ([`orientation`]) survive?
    pub fn matches(&self, flag: i8, shortlisted: bool, shape: Option<Orientation>) -> bool {
        if self.shortlisted && !shortlisted {
            return false;
        }
        if let Some(chosen) = self.orientation {
            let shown = match shape {
                Some(o) => chosen[o as usize],
                None => chosen != [false; 3],
            };
            if !shown {
                return false;
            }
        }
        match flag {
            1 => self.picks,
            2 => self.kept,
            -1 => self.rejects,
            _ => self.unflagged,
        }
    }
}

/// The card's counts over `(flag, shortlisted, shape)` of every frame.
pub fn counts(frames: impl IntoIterator<Item = (i8, bool, Option<Orientation>)>) -> Counts {
    let mut n = Counts::default();
    for (flag, s, shape) in frames {
        match shape {
            Some(Orientation::Portrait) => n.portrait += 1,
            Some(Orientation::Landscape) => n.landscape += 1,
            Some(Orientation::Other) => n.other += 1,
            None => n.unmeasured += 1,
        }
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
    fn frames(c: &Value) -> Vec<(String, i8, bool, Option<Orientation>)> {
        c["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let n = |v: &Value, i: usize| v[i].as_f64().unwrap();
                let size = f.get("size").map(|v| (n(v, 0) as u32, n(v, 1) as u32));
                let crop = f.get("crop").map(|v| [0, 1, 2, 3, 4].map(|i| n(v, i) as f32));
                (f["id"].as_str().unwrap().to_string(), f["flag"].as_i64().unwrap() as i8, f["shortlisted"].as_bool().unwrap(), orientation(size, crop))
            })
            .collect()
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
            assert_eq!(f.shape_letters(), p["orientation"].as_str().unwrap_or("plo"), "{p}");
            assert_eq!(Filter::parse(&f.text()).unwrap(), f, "{p}");
        }
        for p in c["passing"].as_array().unwrap() {
            let f = Filter::parse(p["filter"].as_str().unwrap()).unwrap();
            let got: String = fr.iter().filter(|(_, fl, s, o)| f.matches(*fl, *s, *o)).map(|(id, ..)| id.as_str()).collect();
            assert_eq!(got, p["frames"].as_str().unwrap(), "{p}");
        }
        let n = counts(fr.iter().map(|(_, fl, s, o)| (*fl, *s, *o)));
        let want = |k: &str| c["counts"][k].as_u64().unwrap() as usize;
        assert_eq!((n.picks, n.kept, n.unflagged, n.rejects, n.shortlisted), (want("picks"), want("kept"), want("unflagged"), want("rejects"), want("shortlisted")));
        assert_eq!((n.portrait, n.landscape, n.other, n.unmeasured), (want("portrait"), want("landscape"), want("other"), want("unmeasured")));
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
                assert!(fr.iter().any(|(_, f, sl, _)| *f == flag && *sl == s), "no frame with flag {flag}, shortlisted {s}");
            }
        }
        for letter in ['p', 'l', 'o'] {
            let has = |p: &Value| p["orientation"].as_str().unwrap_or("plo").contains(letter);
            assert!(parses.iter().any(has) && parses.iter().any(|p| !has(p)), "parse cases with and without shape {letter}");
        }
        for o in [Some(Orientation::Portrait), Some(Orientation::Landscape), Some(Orientation::Other), None] {
            assert!(fr.iter().any(|(.., shape)| *shape == o), "no frame shaped {o:?}");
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
        assert_eq!(Filter::from_value(&json!("p|l")).unwrap(), Filter::from_value(&json!({"flags": "p", "orientation": ["landscape"]})).unwrap());
        assert!(Filter::from_value(&json!("p|x")).is_err());
        assert!(Filter::from_value(&json!({"flags": "p|l"})).is_err());
        assert!(Filter::from_value(&json!({"orientation": ["square"]})).is_err(), "square is under other");
    }
}
