//! Lightroom-compatible XMP sidecars (`IMG_1234.CR3` → `IMG_1234.xmp`).
//!
//! Written properties, all in attribute form on one `rdf:Description`:
//! - `xmpDM:pick` (1/0/-1) and `xmpDM:good` (True/False, absent when
//!   unflagged) — LR Classic ≥ 13.2 reads/writes pick flags this way.
//! - `xmp:Label` — the label NAME string; LR custom label sets match on it.
//! - `crs:*` interop mappings for the sliders whose units translate directly
//!   (Exposure2012 in stops; Contrast/Highlights/Shadows/Whites/Blacks2012,
//!   Vibrance, Saturation in −100..100). **Never** `crs:Temperature`/`Tint`:
//!   those are absolute Kelvin for raws and Storylight's temp/tint are
//!   relative — writing them would corrupt LR's white balance. Plus the crop
//!   (`HasCrop`, `CropTop/Left/Bottom/Right`, `CropAngle`), written only when
//!   there IS one, and converted both ways: Lightroom stores the kept
//!   rectangle's coordinates where we store insets.
//! - `storylight:Params` — the full develop-edit JSON, the authoritative
//!   round-trip payload (crs is interop-only); plus `storylight:Flag` and
//!   `storylight:ParamsVersion`.
//!
//! A foreign (LR-authored) sidecar is merged into, preserving everything we
//! don't own; an unparseable one is backed up as `.xmp.storylight-bak` and
//! replaced. Writes are atomic (temp + rename).

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};

const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
const NS_XMPDM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
const NS_CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const NS_STORYLIGHT: &str = "http://storylight.app/xmp/1.0/";
/// Dublin Core: `dc:description` carries a photo's caption, as Lightroom writes and reads it.
const NS_DC: &str = "http://purl.org/dc/elements/1.1/";

/// What a sidecar carries for one photo.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SidecarState {
    pub flag: i8,
    /// The label's NAME (the meaning, not the swatch color). Three states: None leaves the sidecar's `xmp:Label`
    /// as it is, `Some("")` removes it (the label was cleared here), `Some(name)` writes it.
    pub label: Option<String>,
    /// Full develop-edit JSON (UI units), verbatim.
    pub params_json: Option<String>,
    pub params_version: i64,
    /// The photo's caption (#529), written as `dc:description`. Three states: None leaves whatever
    /// description the sidecar has exactly as it is (Storylight has no say: a caption typed in
    /// Lightroom is never lost to a drain that never saw it), `Some("")` removes it (the caption was
    /// cleared here), `Some(text)` replaces it.
    pub caption: Option<String>,
}

pub fn sidecar_path(media: &Path) -> PathBuf {
    media.with_extension("xmp")
}

/// Does `media` own the sidecar at `sidecar_path(media)`?
///
/// The name is stem-based (Lightroom's convention), so a RAW+JPEG pair —
/// `IMG_0001.CR3` and `IMG_0001.JPG` — maps onto one `IMG_0001.xmp`. Left
/// alone, the last writer won and a rebuild seeded one file's flag and edit
/// onto both (CODE-REVIEW-FINDINGS.md #4, TODO #85).
///
/// **The raw wins** (JW, 2026-08-23): a raw always owns its sidecar; any other
/// file owns it only when no raw shares its stem. A non-owner neither reads nor
/// writes the sidecar — its flag and edits live in the catalog alone. Why: it
/// is the smallest change that keeps every file's state its own, and it is what
/// Lightroom does (it writes no sidecars for JPEGs). What would reverse it:
/// wanting a JPEG's state to survive a catalog rebuild, which needs its own
/// sidecar name (`IMG_0001.JPG.xmp`) — the option not taken.
///
/// Two non-raws sharing a stem (JPG + TIFF) still collide; nothing here picks
/// between them.
pub fn owns_sidecar(media: &Path) -> bool {
    let ext = media
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if storylight_ingest::RAW_EXTS.contains(&ext.as_str()) {
        return true;
    }
    // Both spellings, because on a case-sensitive filesystem `IMG_0001.CR3`
    // and `IMG_0001.cr3` are different names (on Windows the second check is
    // simply redundant).
    !storylight_ingest::RAW_EXTS.iter().any(|raw| {
        media.with_extension(raw).exists() || media.with_extension(raw.to_ascii_uppercase()).exists()
    })
}

/// The (namespace, local, value) properties we own, for the given state.
/// `None` values mean "remove the property" (e.g. xmpDM:good when unflagged).
fn our_props(s: &SidecarState) -> Vec<(&'static str, &'static str, Option<String>)> {
    let mut out: Vec<(&'static str, &'static str, Option<String>)> = Vec::new();
    out.push(("xmpDM", "pick", Some(s.flag.to_string())));
    out.push((
        "xmpDM",
        "good",
        match s.flag {
            1 => Some("True".into()),
            -1 => Some("False".into()),
            _ => None,
        },
    ));
    // Only claim xmp:Label when we actually have one to write. Unlike
    // xmpDM:pick (which we always own), a `None` here must NOT translate to
    // "remove" — we don't track whether an existing label was ours or a
    // foreign (e.g. Lightroom-authored) one, so leaving the property out of
    // `our_props` entirely means `merge_into_existing`'s `is_ours` check
    // never targets it, and a foreign label survives every sidecar write we
    // make for flags/edits instead of being destroyed on the first touch.
    // Three states, as the caption has: None claims nothing (a Lightroom label survives), `Some("")` is a label
    // cleared here (the property goes), `Some(name)` is one set here.
    match s.label.as_deref() {
        Some("") => out.push(("xmp", "Label", None)),
        Some(label) => out.push(("xmp", "Label", Some(label.to_string()))),
        None => {}
    }

    // crs interop, only when an edit exists.
    let v = s.params_json.as_deref().and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok());
    let num = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_f64());
    if let Some(v) = &v {
        // STOP-GAP: only claim a crs property whose value is non-zero.
        //
        // `DevelopEdit` serializes every field (no skip_serializing_if), so an
        // untouched slider reaches us as 0 rather than as absent. Claiming it
        // meant `merge_into_existing` treated all eight crs properties as ours
        // and overwrote them — so one slider nudge on a Lightroom-edited photo
        // blanked its Exposure, Contrast, Highlights, Shadows, Whites, Blacks,
        // Vibrance and Saturation, while leaving its ToneCurve, Sharpness and
        // HSL untouched because we never claim those. Incoherent, silent, and
        // the sidecar is the only copy of that work.
        //
        // Not claiming a property leaves any foreign value in place, which is
        // what we want. The cost is that a slider deliberately returned to 0
        // does not clear a previously-written crs value: acceptable, since
        // `storylight:Params` is the authoritative payload and is always
        // written in full; crs is interop only.
        //
        // Closing the gap takes both of these: our params start from Lightroom's
        // crs values before we write, and untouched is distinguishable from zero
        // (todo #463, XMP-24).
        let claim = |x: f64| x != 0.0;
        out.push(("crs", "ProcessVersion", Some("11.0".into())));
        if let Some(x) = num(v, "exposure").filter(|x| claim(*x)) {
            out.push(("crs", "Exposure2012", Some(format!("{}{:.2}", if x >= 0.0 { "+" } else { "" }, x))));
        }
        for (json_key, crs_name) in CRS_MAPPED {
            if let Some(x) = num(v, json_key).filter(|x| claim(*x)) {
                out.push(("crs", crs_name, Some(format!("{}{}", if x > 0.0 { "+" } else { "" }, x.round() as i64))));
            }
        }

        // The photo's own lens-correction choice (#688) is Lightroom's "Enable Profile Corrections". Claimed only
        // when the edit has one (a photo that follows the setting claims nothing and leaves Lightroom's alone).
        if let Some(on) = v.get("lens_correction").and_then(|x| x.as_bool()) {
            out.push(("crs", "LensProfileEnable", Some(if on { "1" } else { "0" }.into())));
        }

        // Crop and straighten. Lightroom stores the crop as *coordinates* of the
        // kept rectangle (0..1 of the oriented frame), where ours are insets
        // from each edge, so Right/Bottom are `1 - inset`.
        //
        // Written only when there IS a crop or an angle, which follows the same
        // rule as the sliders above: claiming a property makes
        // `merge_into_existing` treat it as ours and overwrite it, so an
        // uncropped photo must claim nothing and leave a Lightroom crop alone.
        // `storylight:Params` remains the authoritative copy either way — this
        // is what makes writing crs crop safe rather than binding: we never
        // read our own crop back from it (see `crs_params`, used only when
        // there is no `storylight:Params` at all).
        let (l, t) = (num(v, "crop_left").unwrap_or(0.0), num(v, "crop_top").unwrap_or(0.0));
        let (r, b) = (num(v, "crop_right").unwrap_or(0.0), num(v, "crop_bottom").unwrap_or(0.0));
        let angle = num(v, "straighten").unwrap_or(0.0);
        let cropped = l > 0.0 || t > 0.0 || r > 0.0 || b > 0.0;
        if cropped || angle != 0.0 {
            out.push(("crs", "HasCrop", Some("True".into())));
            out.push(("crs", "CropLeft", Some(format!("{l:.6}"))));
            out.push(("crs", "CropTop", Some(format!("{t:.6}"))));
            out.push(("crs", "CropRight", Some(format!("{:.6}", 1.0 - r))));
            out.push(("crs", "CropBottom", Some(format!("{:.6}", 1.0 - b))));
            // Written as it is: JW compared the two apps (2026-10-11, #738) and
            // Lightroom's Angle +5 turns the picture clockwise, which is what
            // `straighten` +5 does now. (Before then the pipeline turned it the
            // other way and this line negated; a sidecar from then holds
            // CropAngle = -straighten, which reads back as the same picture.)
            out.push(("crs", "CropAngle", Some(format!("{angle:.4}"))));
            out.push(("crs", "CropConstrainToWarp", Some("1".into())));
        }
    }

    out.push(("storylight", "Flag", Some(s.flag.to_string())));
    if let Some(json) = &s.params_json {
        out.push(("storylight", "ParamsVersion", Some(s.params_version.to_string())));
        out.push(("storylight", "Params", Some(json.clone())));
    }
    out
}

fn ns_uri(default_prefix: &str) -> &'static str {
    match default_prefix {
        "xmp" => NS_XMP,
        "xmpDM" => NS_XMPDM,
        "crs" => NS_CRS,
        "storylight" => NS_STORYLIGHT,
        _ => unreachable!("unknown xmp prefix"),
    }
}

/// The caption as XMP carries it: `<dc:description><rdf:Alt><rdf:li xml:lang="x-default">text</rdf:li>
/// </rdf:Alt></dc:description>`, with the prefixes the document uses for Dublin Core and RDF.
fn caption_events(dc: &str, rdf: &str, text: &str) -> Vec<Event<'static>> {
    let mut li = BytesStart::new(format!("{rdf}:li"));
    li.push_attribute(("xml:lang", "x-default"));
    vec![
        Event::Start(BytesStart::new(format!("{dc}:description"))),
        Event::Start(BytesStart::new(format!("{rdf}:Alt"))),
        Event::Start(li),
        Event::Text(quick_xml::events::BytesText::new(text).into_owned()),
        Event::End(quick_xml::events::BytesEnd::new(format!("{rdf}:li"))),
        Event::End(quick_xml::events::BytesEnd::new(format!("{rdf}:Alt"))),
        Event::End(quick_xml::events::BytesEnd::new(format!("{dc}:description"))),
    ]
}

/// A fresh Storylight sidecar from scratch.
fn fresh_sidecar(s: &SidecarState) -> String {
    let mut desc = BytesStart::new("rdf:Description");
    desc.push_attribute(("rdf:about", ""));
    for p in ["xmp", "xmpDM", "crs", "storylight"] {
        desc.push_attribute((format!("xmlns:{p}").as_str(), ns_uri(p)));
    }
    if s.caption.as_deref().is_some_and(|c| !c.is_empty()) {
        desc.push_attribute(("xmlns:dc", NS_DC));
    }
    for (prefix, local, value) in our_props(s) {
        if let Some(v) = value {
            desc.push_attribute((format!("{prefix}:{local}").as_str(), v.as_str()));
        }
    }
    let mut w = Writer::new_with_indent(Vec::new(), b' ', 1);
    let _ = w.write_event(Event::Start(BytesStart::from_content(
        r#"x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Storylight""#,
        9,
    )));
    let _ = w.write_event(Event::Start(BytesStart::from_content(
        format!(r#"rdf:RDF xmlns:rdf="{NS_RDF}""#),
        7,
    )));
    match s.caption.as_deref().filter(|c| !c.is_empty()) {
        Some(text) => {
            let _ = w.write_event(Event::Start(desc));
            for e in caption_events("dc", "rdf", text) {
                let _ = w.write_event(e);
            }
            let _ = w.write_event(Event::End(quick_xml::events::BytesEnd::new("rdf:Description")));
        }
        None => {
            let _ = w.write_event(Event::Empty(desc));
        }
    }
    let _ = w.write_event(Event::End(quick_xml::events::BytesEnd::new("rdf:RDF")));
    let _ = w.write_event(Event::End(quick_xml::events::BytesEnd::new("x:xmpmeta")));
    String::from_utf8(w.into_inner()).expect("xmp is utf8")
}

/// Merge our properties into an existing sidecar, preserving everything else.
/// Our properties are stripped from every `rdf:Description` (attribute and
/// element form) and re-added, current, to the first.
fn merge_into_existing(original: &str, s: &SidecarState) -> Result<String> {
    let mut props = our_props(s);
    // The sidecar's own ProcessVersion is Lightroom's (or the version it was written under): never replaced with
    // ours, which would make a raw edited at 15.4 say 11.0 after any Storylight write (#327). Ours is written only
    // where there is none.
    if original.contains("ProcessVersion") {
        props.retain(|(_, local, _)| *local != "ProcessVersion");
    }
    let is_ours = |uri: &str, local: &str| {
        (uri == NS_DC && local == "description" && s.caption.is_some())
            || (matches!(uri, NS_XMP | NS_XMPDM | NS_CRS | NS_STORYLIGHT)
                && props.iter().any(|(p, l, _)| *l == local && ns_uri(p) == uri))
    };

    let mut reader = Reader::from_str(original);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Vec::new());
    // prefix -> namespace uri, accumulated from every xmlns we pass (XMP files
    // declare them all on a handful of elements; last-wins is fine here).
    let mut prefixes: HashMap<String, String> = HashMap::new();
    let mut merged = false;
    // The caption's events, from the moment the first description is reached until it is written.
    let mut caption_at: Option<Vec<Event<'static>>> = None;
    // When >0 we are inside an element-form property of ours: swallow events.
    let mut skipping = 0usize;

    loop {
        let ev = reader.read_event().context("parse xmp")?;

        // Learn xmlns declarations from any start/empty tag before deciding.
        if let Event::Start(e) | Event::Empty(e) = &ev {
            for a in e.attributes().flatten() {
                let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                if let Some(p) = key.strip_prefix("xmlns:") {
                    prefixes.insert(p.to_string(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned());
                } else if key == "xmlns" {
                    prefixes.insert(String::new(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned());
                }
            }
        }
        let resolve = |qname: &[u8], prefixes: &HashMap<String, String>| -> (String, String) {
            let q = String::from_utf8_lossy(qname).into_owned();
            match q.split_once(':') {
                Some((p, l)) => (
                    prefixes.get(p).cloned().unwrap_or_default(),
                    l.to_string(),
                ),
                None => (prefixes.get("").cloned().unwrap_or_default(), q),
            }
        };

        match ev {
            Event::Eof => break,
            _ if skipping > 0 => match ev {
                Event::Start(_) => skipping += 1,
                Event::End(_) => skipping -= 1,
                _ => {}
            },
            Event::Start(ref e) | Event::Empty(ref e) => {
                let (uri, local) = resolve(e.name().as_ref(), &prefixes);
                let is_description = uri == NS_RDF && local == "Description";
                let empty = matches!(ev, Event::Empty(_));

                if is_description {
                    // Keep foreign attributes, drop our own.
                    let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    let mut out = BytesStart::new(tag);
                    let mut declared: HashMap<String, String> = HashMap::new(); // uri -> prefix
                    for (p, u) in &prefixes {
                        declared.insert(u.clone(), p.clone());
                    }
                    for a in e.attributes().flatten() {
                        let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                        if key.starts_with("xmlns") {
                            out.push_attribute(Attribute {
                                key: a.key,
                                value: a.value.clone(),
                            });
                            continue;
                        }
                        let (auri, alocal) = resolve(a.key.as_ref(), &prefixes);
                        if !is_ours(&auri, &alocal) {
                            out.push_attribute(Attribute { key: a.key, value: a.value.clone() });
                        }
                    }
                    if !merged {
                        // Choose a prefix per needed namespace first (reusing
                        // an existing declaration for the URI when there is
                        // one, never stealing a prefix bound to another URI),
                        // then emit declarations and properties.
                        let mut chosen: HashMap<&str, String> = HashMap::new();
                        let mut new_decls: Vec<(String, &'static str)> = Vec::new();
                        for (want, _, value) in &props {
                            if value.is_none() || chosen.contains_key(want) {
                                continue;
                            }
                            let uri = ns_uri(want);
                            let p = if let Some(p) = declared.get(uri) {
                                p.clone()
                            } else {
                                let mut p = want.to_string();
                                while prefixes.contains_key(&p) {
                                    p.push('x');
                                }
                                new_decls.push((p.clone(), uri));
                                declared.insert(uri.to_string(), p.clone());
                                p
                            };
                            chosen.insert(want, p);
                        }
                        for (p, uri) in &new_decls {
                            out.push_attribute((format!("xmlns:{p}").as_str(), *uri));
                        }
                        for (want, local, value) in &props {
                            if let Some(v) = value {
                                let p = &chosen[want];
                                out.push_attribute((format!("{p}:{local}").as_str(), v.as_str()));
                            }
                        }
                        // The caption goes in as an element inside this first description (its
                        // prefix for Dublin Core: the one the document has, else dc).
                        if let Some(text) = s.caption.as_deref().filter(|c| !c.is_empty()) {
                            let dc = match declared.get(NS_DC) {
                                Some(p) => p.clone(),
                                None => {
                                    let mut p = "dc".to_string();
                                    while prefixes.contains_key(&p) {
                                        p.push('x');
                                    }
                                    out.push_attribute((format!("xmlns:{p}").as_str(), NS_DC));
                                    p
                                }
                            };
                            let rdf = declared.get(NS_RDF).cloned().unwrap_or_else(|| "rdf".to_string());
                            caption_at = Some(caption_events(&dc, &rdf, text));
                        }
                        merged = true;
                    }
                    let tag_name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    if let Some(events) = caption_at.take() {
                        // An empty description becomes an open one to hold the caption.
                        writer.write_event(Event::Start(out))?;
                        for ev in events {
                            writer.write_event(ev)?;
                        }
                        if empty {
                            writer.write_event(Event::End(quick_xml::events::BytesEnd::new(tag_name)))?;
                        }
                    } else if empty {
                        writer.write_event(Event::Empty(out))?;
                    } else {
                        writer.write_event(Event::Start(out))?;
                    }
                } else if is_ours(&uri, &local) {
                    // Element-form copy of one of our properties: drop it.
                    if !empty {
                        skipping = 1;
                    }
                } else {
                    writer.write_event(ev.clone())?;
                }
            }
            other => writer.write_event(other)?,
        }
    }

    if !merged {
        anyhow::bail!("no rdf:Description found");
    }
    Ok(String::from_utf8(writer.into_inner()).context("xmp not utf8")?)
}

/// Copy a sidecar Storylight cannot merge into beside it as `.xmp.storylight-bak`, or
/// `.xmp.storylight-bak.2`, `.3`, … when an earlier backup is there: each unreadable sidecar
/// keeps its own copy.
fn back_up_foreign_sidecar(path: &Path) -> Result<()> {
    let mut bak = path.with_extension("xmp.storylight-bak");
    let mut n = 1;
    while bak.exists() {
        n += 1;
        bak = path.with_extension(format!("xmp.storylight-bak.{n}"));
    }
    std::fs::copy(path, &bak).with_context(|| format!("backing up {} before replacing it", path.display()))?;
    Ok(())
}

/// Write (or merge into) the sidecar for `media`. Atomic: temp + rename.
///
/// A no-op `Ok` when `media` does not own its sidecar (a JPEG beside its raw,
/// see `owns_sidecar`): there is nothing to write, so the caller may mark the
/// row clean.
pub fn write_sidecar(media: &Path, s: &SidecarState) -> Result<()> {
    if !owns_sidecar(media) {
        return Ok(());
    }
    let path = sidecar_path(media);
    let content = if path.exists() {
        let bytes = std::fs::read(&path)?;
        // A sidecar that is not UTF-8 is as foreign as one that does not parse.
        let merged = String::from_utf8(bytes)
            .map_err(anyhow::Error::from)
            .and_then(|original| merge_into_existing(&original, s));
        match merged {
            Ok(c) => c,
            Err(_) => {
                // Foreign sidecar we cannot merge into: keep the user's bytes, then
                // start fresh. A failed backup stops the write; the bytes are not ours to lose.
                back_up_foreign_sidecar(&path)?;
                fresh_sidecar(s)
            }
        }
    } else {
        fresh_sidecar(s)
    };
    storylight_ingest::write_atomic(&path, content.as_bytes())
        .with_context(|| format!("writing sidecar {}", path.display()))?;
    Ok(())
}

/// Develop fields that map onto Lightroom's `crs:` namespace, as
/// (our JSON key, the crs property name).
///
/// These are looked up in the stored params blob **by string**, so renaming a
/// slider would silently stop exporting it — the value would just quietly stop
/// reaching Lightroom (CODE-REVIEW-FINDINGS.md #35). `develop_edit_keys_exist`
/// in the app crate pins these names against the real struct so a rename
/// fails the build instead.
///
/// `exposure` is handled separately (stops, two decimals, explicit sign) and
/// Temperature/Tint are deliberately absent: crs stores absolute Kelvin, ours
/// are −100..100 relative, and writing one as the other corrupts LR's WB.
pub const CRS_MAPPED: &[(&str, &str)] = &[
    ("contrast", "Contrast2012"),
    ("highlights", "Highlights2012"),
    ("shadows", "Shadows2012"),
    ("whites", "Whites2012"),
    ("blacks", "Blacks2012"),
    ("vibrance", "Vibrance"),
    ("saturation", "Saturation"),
];

/// Lightroom's sharpening and noise reduction sliders, read from a sidecar but not written back
/// (#78): (our JSON key, the crs property name). Our sliders keep Lightroom's own units, so the
/// numbers come across as they are. `develop_edit_keys_exist` pins the keys like `CRS_MAPPED`'s.
pub const CRS_IMPORT_ONLY: &[(&str, &str)] = &[
    ("sharpen_amount", "Sharpness"),
    ("sharpen_radius", "SharpenRadius"),
    ("sharpen_masking", "SharpenEdgeMasking"),
    ("noise_luminance", "LuminanceSmoothing"),
    ("noise_color", "ColorNoiseReduction"),
];

/// What we can read back from a sidecar: `storylight:*` preferred, falling
/// back to the interop properties (`xmpDM:pick`, `xmp:Label`). Returns None
/// when there is no sidecar or it doesn't parse.
#[derive(Debug, Default, Clone)]
pub struct SidecarRead {
    pub flag: Option<i8>,
    pub label: Option<String>,
    pub params_json: Option<String>,
    pub params_version: Option<i64>,
    /// The caption: `dc:description` (Lightroom's "Caption" field), its default-language text.
    pub caption: Option<String>,
    /// True when the flag came from a foreign property, not storylight:Flag.
    pub foreign: bool,
    /// Develop settings recovered from Lightroom's `crs:*` properties, as our
    /// own params JSON. Only populated when there is no `storylight:Params` —
    /// ours always wins, because it is the authoritative payload and crs is a
    /// lossy projection of it.
    ///
    /// **Approximate by construction.** Lightroom's slider values were chosen
    /// against Adobe's rendering of the raw, not ours, so the same numbers do
    /// not produce the same picture. Kept separate from `params_json` so a
    /// caller can decide what to do about that rather than having imported
    /// values silently masquerade as ours.
    pub crs_params: Option<String>,
}

/// Lightroom's `crs:` property name to our develop-params key. The inverse of
/// `CRS_MAPPED` plus exposure, which is written separately because its
/// formatting differs.
fn crs_to_json_key(local: &str) -> Option<&'static str> {
    if local == "Exposure2012" {
        return Some("exposure");
    }
    // Crop: collected under our key names, then converted by `convert_crs_crop`
    // once the whole file has been read — Right/Bottom are coordinates in
    // Lightroom and insets here, so they are not values that can be passed straight through.
    if let Some(k) = match local {
        "CropLeft" => Some("crop_left"),
        "CropTop" => Some("crop_top"),
        "CropRight" => Some("crop_right"),
        "CropBottom" => Some("crop_bottom"),
        "CropAngle" => Some("straighten"),
        _ => None,
    } {
        return Some(k);
    }
    CRS_MAPPED.iter().chain(CRS_IMPORT_ONLY).find(|(_, crs)| *crs == local).map(|(json, _)| *json)
}

/// Turn the crop values collected from `crs:` into ours, in place.
///
/// `has_crop` is Lightroom's own switch: a sidecar can carry a stale crop
/// rectangle with `HasCrop="False"`, and honouring the numbers then would crop
/// a photo the user had un-cropped.
fn convert_crs_crop(crs: &mut std::collections::BTreeMap<&'static str, f64>, has_crop: Option<bool>) {
    const CROP_KEYS: [&str; 5] = ["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten"];
    if has_crop == Some(false) {
        for k in CROP_KEYS {
            crs.remove(k);
        }
        return;
    }
    // Coordinates -> insets.
    for k in ["crop_right", "crop_bottom"] {
        if let Some(v) = crs.get_mut(k) {
            *v = (1.0 - *v).clamp(0.0, 0.9);
        }
    }
    for k in ["crop_left", "crop_top"] {
        if let Some(v) = crs.get_mut(k) {
            *v = v.clamp(0.0, 0.9);
        }
    }
    // The angle has the same sign in both apps (see the note on the writer).
    if let Some(v) = crs.get_mut("straighten") {
        *v = v.clamp(-45.0, 45.0);
    }
}

/// Parse a crs value. They are written with an explicit sign ("+25", "-1.00"),
/// which `f64::from_str` handles for "-" but not for a leading "+".
fn parse_crs_number(raw: &str) -> Option<f64> {
    let t = raw.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    t.parse().ok().filter(|v: &f64| v.is_finite())
}

/// The caption of a sidecar's text: `dc:description`'s `x-default` item, else its first item, else the
/// attribute form. None when there is none or it is blank.
fn read_caption(text: &str) -> Option<String> {
    let mut reader = Reader::from_str(text);
    let mut prefixes: HashMap<String, String> = HashMap::new();
    let mut depth = 0usize; // inside dc:description: how deep
    let mut item: Option<bool> = None; // inside an rdf:li: is it the x-default one
    let mut buf = String::new();
    let (mut default, mut first): (Option<String>, Option<String>) = (None, None);
    let mut attr_form: Option<String> = None;
    loop {
        match reader.read_event().ok()? {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => {
                for a in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                    if let Some(p) = key.strip_prefix("xmlns:") {
                        prefixes.insert(p.to_string(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()?.into_owned());
                    }
                }
                let q = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let (uri, local) = match q.split_once(':') {
                    Some((p, l)) => (prefixes.get(p).cloned().unwrap_or_default(), l.to_string()),
                    None => (String::new(), q.clone()),
                };
                if depth > 0 {
                    depth += 1;
                    if uri == NS_RDF && local == "li" {
                        let lang = e.attributes().flatten().find(|a| a.key.as_ref() == b"xml:lang").and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()));
                        item = Some(lang.as_deref().map_or(true, |l| l == "x-default"));
                        buf.clear();
                    }
                } else if uri == NS_DC && local == "description" {
                    depth = 1;
                }
                // The attribute form: dc:description="text" on an rdf:Description.
                for a in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                    if let Some((p, l)) = key.split_once(':') {
                        if l == "description" && prefixes.get(p).map(String::as_str) == Some(NS_DC) {
                            attr_form = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned());
                        }
                    }
                }
            }
            Event::Text(t) if item.is_some() => buf.push_str(&t.xml10_content().ok()?),
            Event::GeneralRef(r) if item.is_some() => {
                let name = r.decode().ok()?;
                match name.as_ref() {
                    "amp" => buf.push('&'),
                    "lt" => buf.push('<'),
                    "gt" => buf.push('>'),
                    "quot" => buf.push('"'),
                    "apos" => buf.push('\''),
                    _ => {
                        if let Ok(Some(c)) = r.resolve_char_ref() {
                            buf.push(c);
                        }
                    }
                }
            }
            Event::End(e) => {
                if depth > 0 {
                    let q = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    if let Some(is_default) = item {
                        if q.ends_with(":li") || q == "li" {
                            let t = std::mem::take(&mut buf);
                            if is_default && default.is_none() {
                                default = Some(t);
                            } else if first.is_none() {
                                first = Some(t);
                            }
                            item = None;
                        }
                    }
                    depth -= 1;
                }
            }
            _ => {}
        }
    }
    default.or(first).or(attr_form).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// None also when `media` does not own its sidecar (`owns_sidecar`) — the
/// file at that name belongs to its raw sibling.
pub fn read_sidecar(media: &Path) -> Option<SidecarRead> {
    if !owns_sidecar(media) {
        return None;
    }
    let path = sidecar_path(media);
    let text = std::fs::read_to_string(&path).ok()?;
    let mut reader = Reader::from_str(&text);
    let mut prefixes: HashMap<String, String> = HashMap::new();
    let mut out = SidecarRead::default();
    let mut crs: std::collections::BTreeMap<&'static str, f64> = Default::default();
    let mut pick_fallback: Option<i8> = None;
    let mut has_crop: Option<bool> = None;

    loop {
        match reader.read_event().ok()? {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => {
                for a in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                    if let Some(p) = key.strip_prefix("xmlns:") {
                        prefixes.insert(p.to_string(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()?.into_owned());
                    }
                }
                for a in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                    let Some((p, local)) = key.split_once(':') else { continue };
                    let uri = prefixes.get(p).map(|s| s.as_str()).unwrap_or("");
                    let val = || a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(Cow::into_owned).ok();
                    match (uri, local) {
                        (NS_STORYLIGHT, "Flag") => out.flag = val().and_then(|v| v.parse().ok()),
                        (NS_STORYLIGHT, "Params") => out.params_json = val(),
                        (NS_STORYLIGHT, "ParamsVersion") => {
                            out.params_version = val().and_then(|v| v.parse().ok())
                        }
                        (NS_XMPDM, "pick") => pick_fallback = val().and_then(|v| v.parse().ok()),
                        (NS_XMP, "Label") => out.label = val(),
                        // Lightroom's develop settings. Collected here and
                        // resolved after the parse, since we only use them when
                        // storylight:Params turns out to be absent.
                        // Lightroom's own "is there a crop" switch. A sidecar
                        // can carry a stale rectangle with HasCrop="False", and
                        // honouring the numbers then would crop a photo the
                        // user had un-cropped.
                        (NS_CRS, "HasCrop") => {
                            has_crop = val().map(|v| v.eq_ignore_ascii_case("true") || v == "1");
                        }
                        // "Enable Profile Corrections": our photo's own lens choice (#688).
                        (NS_CRS, "LensProfileEnable") => {
                            let on = val().map(|v| v.eq_ignore_ascii_case("true") || v.trim() == "1");
                            if let Some(on) = on {
                                crs.insert("lens_correction", if on { 1.0 } else { 0.0 });
                            }
                        }
                        (NS_CRS, name) => {
                            if let Some(key) = crs_to_json_key(name) {
                                if let Some(v) = val().and_then(|v| parse_crs_number(&v)) {
                                    crs.insert(key, v);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    // We always write `storylight:Flag` and `xmpDM:pick` together. When they differ, something else set the
    // pick after our write and left our attribute alone (it does not know it), so the pick is the newer value
    // and the flag we would otherwise prefer is stale (#333).
    if let Some(p) = pick_fallback {
        let p = p.clamp(-1, 1);
        if out.flag != Some(p) {
            out.flag = Some(p);
            out.foreign = true;
        }
    }
    out.caption = read_caption(&text);
    convert_crs_crop(&mut crs, has_crop);
    // Lightroom's settings only matter when we have none of our own: ours are
    // authoritative and lossless, theirs are a lossy projection.
    if out.params_json.is_none() && !crs.is_empty() {
        let body = crs
            .iter()
            .map(|(k, v)| if *k == "lens_correction" { format!("\"{k}\":{}", *v != 0.0) } else { format!("\"{k}\":{v}") })
            .collect::<Vec<_>>()
            .join(",");
        out.crs_params = Some(format!("{{{body}}}"));
    }

    if out.flag.is_none()
        && out.label.is_none()
        && out.params_json.is_none()
        && out.crs_params.is_none()
        && out.caption.is_none()
    {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> SidecarState {
        SidecarState {
            flag: 1,
            label: Some("Good".into()),
            params_json: Some(r#"{"exposure":0.5,"contrast":12.0,"vibrance":-3.0}"#.into()),
            params_version: 1,
            caption: None,
        }
    }

    /// #529: the caption is `dc:description` in the language-alternative form Lightroom reads and
    /// writes, written into a fresh sidecar and into an existing one (replacing Lightroom's own,
    /// whatever its form), taken away again with None, and read back exactly, specials included.
    #[test]
    fn the_caption_is_dc_description_written_replaced_cleared_and_read_back() {
        let tricky = "Em & the cauldron <misty> \"morning\" - caf\u{e9}\nsecond line";
        let with = SidecarState { caption: Some(tricky.into()), ..state() };
        let fresh = fresh_sidecar(&with);
        assert!(fresh.contains("dc:description") && fresh.contains(r#"xml:lang="x-default""#), "{fresh}");
        let dir = std::env::temp_dir().join(format!("sl-xmp-caption-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("IMG_1.CR3");
        write_sidecar(&media, &with).unwrap();
        assert_eq!(read_sidecar(&media).unwrap().caption.as_deref(), Some(tricky));

        // Into a sidecar Lightroom made: its description (element form, two languages) is replaced,
        // everything else of its stays, and the XML is still well formed.
        let lr = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" photoshop:City="Asheville">
  <dc:description><rdf:Alt><rdf:li xml:lang="fr">brume</rdf:li><rdf:li xml:lang="x-default">from Lightroom</rdf:li></rdf:Alt></dc:description>
 </rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
        std::fs::write(sidecar_path(&media), lr).unwrap();
        assert_eq!(read_sidecar(&media).unwrap().caption.as_deref(), Some("from Lightroom"), "x-default wins over the first item");
        write_sidecar(&media, &SidecarState { caption: Some("ours".into()), ..state() }).unwrap();
        let merged = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        assert!(merged.contains(r#"photoshop:City="Asheville""#), "a foreign property stays: {merged}");
        assert!(!merged.contains("from Lightroom") && !merged.contains("brume"), "its description is replaced: {merged}");
        assert_eq!(merged.matches("dc:description>").count(), 2, "one description element, open and close: {merged}");
        assert_eq!(read_sidecar(&media).unwrap().caption.as_deref(), Some("ours"));

        // No say (None): the description stays exactly as it is, whatever else is written.
        write_sidecar(&media, &SidecarState { caption: None, flag: -1, ..state() }).unwrap();
        assert_eq!(read_sidecar(&media).unwrap().caption.as_deref(), Some("ours"), "None leaves the description alone");
        // Cleared here (Some("")): gone from the file.
        write_sidecar(&media, &SidecarState { caption: Some(String::new()), ..state() }).unwrap();
        let cleared = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        assert!(!cleared.contains("dc:description") && cleared.contains(r#"photoshop:City="Asheville""#), "{cleared}");
        assert_eq!(read_sidecar(&media).unwrap().caption, None);

        // The attribute form is read too, and an empty description is not a caption.
        let attr = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/" xmpDM:pick="1" dc:description="by attribute"/></rdf:RDF></x:xmpmeta>"#;
        std::fs::write(sidecar_path(&media), attr).unwrap();
        assert_eq!(read_sidecar(&media).unwrap().caption.as_deref(), Some("by attribute"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fresh_writes_expected_properties() {
        let x = fresh_sidecar(&state());
        for needle in [
            r#"xmpDM:pick="1""#,
            r#"xmpDM:good="True""#,
            r#"xmp:Label="Good""#,
            r#"crs:Exposure2012="+0.50""#,
            r#"crs:Contrast2012="+12""#,
            r#"crs:Vibrance="-3""#,
            r#"crs:ProcessVersion="11.0""#,
            "storylight:Params=",
        ] {
            assert!(x.contains(needle), "missing {needle} in:\n{x}");
        }
        assert!(!x.contains("crs:Temperature"), "must never write crs Temperature");
    }

    #[test]
    fn unflagged_removes_good() {
        let mut s = state();
        s.flag = 0;
        let x = fresh_sidecar(&s);
        assert!(x.contains(r#"xmpDM:pick="0""#));
        assert!(!x.contains("xmpDM:good"));
    }

    #[test]
    fn roundtrip_read() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0001.CR3");
        write_sidecar(&media, &state()).unwrap();
        let r = read_sidecar(&media).unwrap();
        assert_eq!(r.flag, Some(1));
        assert_eq!(r.label.as_deref(), Some("Good"));
        assert!(r.params_json.unwrap().contains("0.5"));
        assert_eq!(r.params_version, Some(1));
        assert!(!r.foreign);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A photo edited in Lightroom and never touched here must arrive with its
    /// develop settings, not just its flag and label: the `crs:` namespace is
    /// read, so none of that work is dropped on import.
    #[test]
    fn lightrooms_settings_are_recovered_on_read() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-crsread-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0004.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Exposure2012="-1.35"
    crs:Contrast2012="+25"
    crs:Shadows2012="+30"
    crs:Vibrance="+20"
    crs:Sharpness="40"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();

        let r = read_sidecar(&media).expect("a crs-only sidecar is worth reading");
        let got = r.crs_params.expect("crs settings should be recovered");
        // A leading "+" is not parseable by f64::from_str, so this also pins
        // that we strip it rather than dropping the value.
        assert!(got.contains(r#""exposure":-1.35"#), "{got}");
        assert!(got.contains(r#""contrast":25"#), "{got}");
        assert!(got.contains(r#""shadows":30"#), "{got}");
        assert!(got.contains(r#""vibrance":20"#), "{got}");
        // Lightroom's capture sharpening comes across in the same units as ours (#78).
        assert!(got.contains(r#""sharpen_amount":40"#), "{got}");
        // Kept apart from our own payload, because these values were chosen
        // against Adobe's rendering and are only approximate here.
        assert!(r.params_json.is_none(), "crs must not masquerade as ours");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ours is authoritative and lossless; Lightroom's is a lossy projection of
    /// it. When both are present, crs must be ignored entirely.
    #[test]
    fn our_own_params_win_over_lightrooms() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-crswin-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0005.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:storylight="http://storylight.app/xmp/1.0/"
    crs:Exposure2012="-1.35"
    storylight:Params="{&quot;exposure&quot;:0.25}"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();

        let r = read_sidecar(&media).expect("sidecar should read");
        assert!(r.params_json.unwrap().contains("0.25"), "ours should be recovered");
        assert!(r.crs_params.is_none(), "crs must be ignored when ours is present");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Lightroom-edited photo whose owner then nudges ONE slider here must
    /// keep the other seven Lightroom values.
    ///
    /// Before the stop-gap in `our_props`, it did not: `DevelopEdit`
    /// serializes every field, so untouched sliders arrived as 0, we claimed
    /// all eight crs properties, and the merge overwrote Lightroom's Contrast,
    /// Highlights, Shadows, Whites, Blacks, Vibrance and Saturation with zero
    /// — while leaving its Sharpness and ToneCurve alone, because those we
    /// never claim. Silent, and the sidecar is the only copy of that work.
    #[test]
    fn a_single_slider_does_not_blank_lightrooms_other_values() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-blank-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0003.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Exposure2012="-1.00"
    crs:Contrast2012="+25"
    crs:Highlights2012="-40"
    crs:Shadows2012="+30"
    crs:Whites2012="+10"
    crs:Blacks2012="-15"
    crs:Vibrance="+20"
    crs:Saturation="-5"
    crs:Sharpness="40"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();

        // The user touches exposure only. Every other slider is still at its
        // default, which serializes as 0: exactly the case that must not blank
        // Lightroom's work.
        let st = SidecarState {
            flag: 0,
            label: None,
            params_json: Some(
                r#"{"exposure":0.5,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0}"#
                    .into(),
            ),
            params_version: 1,
            caption: None,
        };
        write_sidecar(&media, &st).unwrap();
        let merged = std::fs::read_to_string(sidecar_path(&media)).unwrap();

        // Ours took effect.
        assert!(merged.contains(r#"crs:Exposure2012="+0.50""#), "{merged}");
        // Lightroom's untouched values survived.
        for kept in [
            r#"crs:Contrast2012="+25""#,
            r#"crs:Highlights2012="-40""#,
            r#"crs:Shadows2012="+30""#,
            r#"crs:Whites2012="+10""#,
            r#"crs:Blacks2012="-15""#,
            r#"crs:Vibrance="+20""#,
            r#"crs:Saturation="-5""#,
            r#"crs:Sharpness="40""#,
        ] {
            assert!(merged.contains(kept), "blanked {kept} in:
{merged}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lightroom's sharpening and noise reduction sliders are read from a sidecar in our own
    /// units (#78): the same numbers, since the develop edit keeps Lightroom's scales.
    #[test]
    fn lightroom_sharpening_and_noise_reduction_are_read_from_a_sidecar() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-nr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("IMG_1.CR3");
        std::fs::write(&media, b"x").unwrap();
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Sharpness="80"
    crs:SharpenRadius="+1.5"
    crs:SharpenEdgeMasking="30"
    crs:LuminanceSmoothing="45"
    crs:ColorNoiseReduction="0"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();
        let got = read_sidecar(&media).and_then(|r| r.crs_params).expect("the sliders are read");
        let v: serde_json::Value = serde_json::from_str(&got).unwrap();
        assert_eq!(
            (v["sharpen_amount"].as_f64(), v["sharpen_radius"].as_f64(), v["sharpen_masking"].as_f64()),
            (Some(80.0), Some(1.5), Some(30.0)),
            "{got}"
        );
        assert_eq!((v["noise_luminance"].as_f64(), v["noise_color"].as_f64()), (Some(45.0), Some(0.0)), "an explicit 0 is kept: {got}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lightroom's grain (`crs:GrainAmount`, `crs:GrainSize`) has no slider
    /// here, so reading a sidecar that carries it brings nothing of it into the
    /// edit, while the settings that do map still arrive.
    #[test]
    fn lightrooms_grain_is_not_imported_into_the_edit() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-grainread-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0006.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Contrast2012="+25"
    crs:GrainAmount="40"
    crs:GrainSize="30"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();

        let r = read_sidecar(&media).expect("a crs sidecar is worth reading");
        let got = r.crs_params.expect("the contrast should be recovered");
        assert!(got.contains(r#""contrast":25"#), "{got}");
        assert!(!got.to_lowercase().contains("grain"), "grain must not be imported: {got}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An edit that still carries grain keys (an older stored row) writes no
    /// `crs:Grain*`, and Lightroom's own grain already in the sidecar is left
    /// exactly as it was.
    #[test]
    fn an_edit_with_grain_keys_writes_no_crs_grain_and_lightrooms_is_kept() {
        let st = SidecarState {
            flag: 0,
            label: None,
            params_json: Some(r#"{"exposure":0.5,"grain_amount":40,"grain_size":60}"#.into()),
            params_version: 1,
            caption: None,
        };
        let fresh = fresh_sidecar(&st);
        assert!(fresh.contains(r#"crs:Exposure2012="+0.50""#), "{fresh}");
        assert!(!fresh.contains("crs:Grain"), "a new sidecar must not claim grain: {fresh}");

        let dir = std::env::temp_dir().join(format!("sl-xmp-grainwrite-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0007.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:GrainAmount="35"
    crs:GrainSize="20"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();
        write_sidecar(&media, &st).unwrap();
        let merged = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        assert!(merged.contains(r#"crs:GrainAmount="35""#), "{merged}");
        assert!(merged.contains(r#"crs:GrainSize="20""#), "{merged}");
        assert!(!merged.contains(r#"crs:GrainAmount="40""#), "{merged}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #327: a Storylight write never replaces the ProcessVersion a sidecar already has (Lightroom's 15.4 stays 15.4);
    /// a sidecar with none gets ours.
    #[test]
    fn an_existing_process_version_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-pv-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sidecar = |name: &str, pv: &str| {
            let media = dir.join(name);
            std::fs::write(
                sidecar_path(&media),
                format!(
                    r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" {pv} crs:Sharpness="40"/>
</rdf:RDF></x:xmpmeta>"#
                ),
            )
            .unwrap();
            write_sidecar(&media, &state()).unwrap();
            std::fs::read_to_string(sidecar_path(&media)).unwrap()
        };
        let kept = sidecar("IMG_0301.CR3", r#"crs:ProcessVersion="15.4""#);
        assert!(kept.contains(r#"crs:ProcessVersion="15.4""#) && !kept.contains("11.0"), "{kept}");
        assert_eq!(kept.matches("ProcessVersion").count(), 1, "{kept}");
        let none = sidecar("IMG_0302.CR3", "");
        assert!(none.contains(r#"crs:ProcessVersion="11.0""#), "a sidecar with none gets ours: {none}");
    }

    #[test]
    fn merges_foreign_sidecar_preserving_unknowns() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-merge-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0002.CR3");
        // An LR-ish sidecar: foreign crs props we don't own, an old pick, a
        // rating, and an element-form child.
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="3"
    xmpDM:pick="-1"
    crs:Sharpness="40"
    crs:Exposure2012="-1.00">
   <crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();

        write_sidecar(&media, &state()).unwrap();
        let merged = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        // Ours updated:
        assert!(merged.contains(r#"xmpDM:pick="1""#), "{merged}");
        assert!(merged.contains(r#"crs:Exposure2012="+0.50""#), "{merged}");
        assert!(merged.contains("storylight:Params"), "{merged}");
        // Foreign preserved:
        assert!(merged.contains(r#"xmp:Rating="3""#), "{merged}");
        assert!(merged.contains(r#"crs:Sharpness="40""#), "{merged}");
        assert!(merged.contains("ToneCurvePV2012"), "{merged}");
        // No duplicated pick:
        assert_eq!(merged.matches("xmpDM:pick").count(), 1, "{merged}");
        // No backup was needed:
        assert!(!sidecar_path(&media).with_extension("xmp.storylight-bak").exists());

        // Reading prefers storylight:*, still exposes the label-less state.
        let r = read_sidecar(&media).unwrap();
        assert_eq!(r.flag, Some(1));
        assert!(!r.foreign);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unparseable_sidecar_backed_up() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-bak-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0003.CR3");
        std::fs::write(sidecar_path(&media), "this is not xml <<<").unwrap();
        write_sidecar(&media, &state()).unwrap();
        assert!(sidecar_path(&media).with_extension("xmp.storylight-bak").exists());
        assert!(read_sidecar(&media).unwrap().flag == Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// XMP-13: a sidecar that is not UTF-8 is a foreign sidecar too: backed up byte for byte,
    /// then replaced, not an error on every later write.
    #[test]
    fn a_sidecar_that_is_not_utf8_is_backed_up_and_replaced() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-latin1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("IMG_0030.CR3");
        let bytes: &[u8] = &[0xff, 0xfe, b'<', b'x', 0xe9];
        std::fs::write(sidecar_path(&media), bytes).unwrap();
        write_sidecar(&media, &state()).unwrap();
        assert_eq!(std::fs::read(sidecar_path(&media).with_extension("xmp.storylight-bak")).unwrap(), bytes);
        assert_eq!(read_sidecar(&media).unwrap().flag, Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// XMP-13: a second unreadable sidecar does not overwrite the first one's backup.
    #[test]
    fn a_second_unreadable_sidecar_keeps_the_first_backup() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-bak2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("IMG_0031.CR3");
        let first = sidecar_path(&media).with_extension("xmp.storylight-bak");
        std::fs::write(sidecar_path(&media), "first garbage <<<").unwrap();
        write_sidecar(&media, &state()).unwrap();
        std::fs::write(sidecar_path(&media), "second garbage <<<").unwrap();
        write_sidecar(&media, &state()).unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "first garbage <<<");
        let second = sidecar_path(&media).with_extension("xmp.storylight-bak.2");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second garbage <<<");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn foreign_pick_fallback() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-foreign-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0004.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/" xmpDM:pick="1"/>
</rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();
        let r = read_sidecar(&media).unwrap();
        assert_eq!(r.flag, Some(1));
        assert!(r.foreign);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #333: Storylight writes `storylight:Flag` and `xmpDM:pick` together. When they disagree, someone else
    /// changed the pick after our write (and kept our namespace, which it does not know): the pick is the newer
    /// value, not the stale `storylight:Flag`.
    #[test]
    fn an_outside_pick_beats_our_stale_flag() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-outside-pick-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0033.CR3");
        write_sidecar(&media, &SidecarState { flag: 1, ..state() }).unwrap();
        let ours = read_sidecar(&media).unwrap();
        assert_eq!(ours.flag, Some(1));
        assert!(!ours.foreign, "what we wrote reads back as ours");
        // An outside tool rejects the photo: it sets the pick and leaves our attribute alone.
        let text = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        assert!(text.contains(r#"xmpDM:pick="1""#), "{text}");
        std::fs::write(sidecar_path(&media), text.replace(r#"xmpDM:pick="1""#, r#"xmpDM:pick="-1""#)).unwrap();
        let r = read_sidecar(&media).unwrap();
        assert_eq!(r.flag, Some(-1), "the pick changed outside Storylight is the newer one");
        assert!(r.foreign);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// RAW+JPEG: the raw owns `IMG_0005.xmp`. Rejecting the JPEG must not
    /// touch it, and the JPEG must not read the raw's pick back as its own
    /// (TODO #85). A JPEG with no raw beside it keeps its sidecar.
    #[test]
    fn raw_wins_the_shared_sidecar() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-pair-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let raw = dir.join("IMG_0005.CR3");
        let jpg = dir.join("IMG_0005.JPG");
        std::fs::write(&raw, b"raw").unwrap();
        std::fs::write(&jpg, b"jpg").unwrap();

        write_sidecar(&raw, &state()).unwrap(); // picked
        let reject = SidecarState { flag: -1, ..state() };
        write_sidecar(&jpg, &reject).unwrap(); // must be a no-op

        assert!(owns_sidecar(&raw));
        assert!(!owns_sidecar(&jpg));
        assert_eq!(read_sidecar(&raw).unwrap().flag, Some(1), "the JPEG overwrote the raw's pick");
        assert!(read_sidecar(&jpg).is_none(), "the JPEG read the raw's sidecar as its own");

        // Lone JPEG: no raw sibling, so it owns its sidecar as before.
        let lone = dir.join("IMG_0006.jpg");
        std::fs::write(&lone, b"jpg").unwrap();
        assert!(owns_sidecar(&lone));
        write_sidecar(&lone, &reject).unwrap();
        assert_eq!(read_sidecar(&lone).unwrap().flag, Some(-1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod crop_interop_tests {
    use super::*;

    fn cropped_state(json: &str) -> SidecarState {
        SidecarState { flag: 0, label: None, params_json: Some(json.into()), params_version: 1, caption: None }
    }

    /// An uncropped photo must claim no crop property at all: claiming one makes
    /// `merge_into_existing` treat it as ours and overwrite it, which would wipe
    /// a crop the user made in Lightroom.
    #[test]
    fn an_uncropped_photo_claims_no_crop_properties() {
        let x = fresh_sidecar(&cropped_state(r#"{"exposure":0.5,"crop_left":0.0,"straighten":0.0}"#));
        assert!(!x.contains("crs:HasCrop"), "{x}");
        assert!(!x.contains("crs:CropLeft"), "{x}");
        assert!(!x.contains("crs:CropAngle"), "{x}");
    }

    /// Our insets become Lightroom's coordinates: Right/Bottom are `1 - inset`.
    #[test]
    fn a_crop_is_written_as_lightroom_coordinates() {
        let x = fresh_sidecar(&cropped_state(
            r#"{"crop_left":0.1,"crop_top":0.2,"crop_right":0.25,"crop_bottom":0.05}"#,
        ));
        assert!(x.contains(r#"crs:HasCrop="True""#), "{x}");
        assert!(x.contains(r#"crs:CropLeft="0.100000""#), "{x}");
        assert!(x.contains(r#"crs:CropTop="0.200000""#), "{x}");
        assert!(x.contains(r#"crs:CropRight="0.750000""#), "{x}");
        assert!(x.contains(r#"crs:CropBottom="0.950000""#), "{x}");
    }

    /// A straighten alone is a crop as far as Lightroom is concerned, and the
    /// angle is written as it is: +N turns the picture clockwise in both apps (#738).
    #[test]
    fn a_straighten_alone_still_writes_the_crop_block() {
        let x = fresh_sidecar(&cropped_state(r#"{"straighten":2.5}"#));
        assert!(x.contains(r#"crs:HasCrop="True""#), "{x}");
        assert!(x.contains(r#"crs:CropAngle="2.5000""#), "{x}");
    }

    /// #738: a sidecar written before the sign was matched to Lightroom's holds CropAngle = -(old straighten), which
    /// under the new convention is exactly the straighten that gives the same picture.
    #[test]
    fn a_crop_angle_reads_back_as_the_same_straighten() {
        let mut crs: std::collections::BTreeMap<&'static str, f64> = Default::default();
        crs.insert("straighten", 5.0);
        convert_crs_crop(&mut crs, Some(true));
        assert!((crs["straighten"] - 5.0).abs() < 1e-9, "{crs:?}");
        let mut old: std::collections::BTreeMap<&'static str, f64> = Default::default();
        old.insert("straighten", -5.0); // the old code's file for an old +5
        convert_crs_crop(&mut old, Some(true));
        assert!((old["straighten"] + 5.0).abs() < 1e-9, "{old:?}");
    }

    /// Reading Lightroom's coordinates back gives our insets again — the pair
    /// of conversions has to be each other's inverse or a round trip through
    /// Lightroom would walk the crop inward every time.
    #[test]
    fn lightroom_coordinates_convert_back_to_our_insets() {
        let mut crs: std::collections::BTreeMap<&'static str, f64> = Default::default();
        crs.insert("crop_left", 0.1);
        crs.insert("crop_top", 0.2);
        crs.insert("crop_right", 0.75); // coordinate -> inset 0.25
        crs.insert("crop_bottom", 0.95); // coordinate -> inset 0.05
        crs.insert("straighten", 2.5);
        convert_crs_crop(&mut crs, Some(true));
        assert!((crs["crop_left"] - 0.1).abs() < 1e-9, "{crs:?}");
        assert!((crs["crop_right"] - 0.25).abs() < 1e-9, "{crs:?}");
        assert!((crs["crop_bottom"] - 0.05).abs() < 1e-9, "{crs:?}");
        assert!((crs["straighten"] - 2.5).abs() < 1e-9, "{crs:?}");
    }

    /// HasCrop="False" with a stale rectangle still present must not crop.
    #[test]
    fn has_crop_false_drops_the_rectangle() {
        let mut crs: std::collections::BTreeMap<&'static str, f64> = Default::default();
        crs.insert("crop_left", 0.1);
        crs.insert("straighten", 3.0);
        crs.insert("exposure", 0.5);
        convert_crs_crop(&mut crs, Some(false));
        assert!(!crs.contains_key("crop_left"), "{crs:?}");
        assert!(!crs.contains_key("straighten"), "{crs:?}");
        assert!(crs.contains_key("exposure"), "other settings must survive: {crs:?}");
    }

    /// #688: Lightroom's "Enable Profile Corrections" (`crs:LensProfileEnable`) is a photo's own lens choice. A
    /// sidecar that has it seeds `lens_correction` (so Lightroom's choice is kept), and our own choice is written back.
    #[test]
    fn the_lens_choice_goes_to_and_comes_from_crs_lens_profile_enable() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-lens-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0009.CR3");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Exposure2012="+0.50"
    crs:LensProfileEnable="0"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();
        let got = read_sidecar(&media).and_then(|r| r.crs_params).expect("crs settings");
        assert!(got.contains(r#""lens_correction":false"#), "{got}");

        let mut s = SidecarState { flag: 0, label: None, params_json: None, params_version: 1, caption: None };
        s.params_json = Some(r#"{"exposure":0.5,"lens_correction":true}"#.into());
        let out = fresh_sidecar(&s);
        assert!(out.contains(r#"crs:LensProfileEnable="1""#), "{out}");
        s.params_json = Some(r#"{"exposure":0.5,"lens_correction":false}"#.into());
        assert!(fresh_sidecar(&s).contains(r#"crs:LensProfileEnable="0""#));
        s.params_json = Some(r#"{"exposure":0.5,"lens_correction":null}"#.into());
        assert!(!fresh_sidecar(&s).contains("LensProfileEnable"), "a photo that follows the setting claims nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
