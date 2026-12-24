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
/// `tiff:Orientation`: the orientation the picture is shown with. Lightroom writes it into every sidecar and changes it
/// when the photo is rotated or flipped there; its crop rectangle is in the camera's own frame (see [`orient_forward`]).
const NS_TIFF: &str = "http://ns.adobe.com/tiff/1.0/";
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
    /// The file's own EXIF orientation (1..8). Lightroom's crop is in the camera's frame and its rotation is the sidecar's
    /// `tiff:Orientation`, so the display-space crop and the user's quarter-turns and flips can only be written once
    /// this is known. None (unknown, or the file is not there): no geometry is written, and the sidecar's is left alone.
    pub exif_orientation: Option<u32>,
}

// ---- orientation (#332) ---------------------------------------------------------------------------------------
//
// Lightroom's crop rectangle (`crs:CropLeft/Top/Right/Bottom`) is in the CAMERA's frame (the sensor's own, unrotated),
// and a rotation or flip made in Lightroom is a different `tiff:Orientation`, not a change to the crop. Checked on
// Lightroom's own sidecars (2026-10-11, an R5 portrait, Orientation 6, 8192 x 5464: the crop 0.2325 / 0 / 0.7649 / 0.7982
// is exactly square in the camera's frame, and an odd 0.53 x 0.80 in the upright one). Storylight keeps its crop in the
// picture the user sees (after the EXIF orientation, the user's quarter-turns and flips), so both directions go through
// the orientation maps below.

/// Where a point (x right, y down, each 0..1) of the camera's frame lands in the picture shown with EXIF orientation `o`
/// (1..8). The inverse of [`orient_inverse`].
pub fn orient_forward(o: u32, (x, y): (f64, f64)) -> (f64, f64) {
    match o {
        2 => (1.0 - x, y),
        3 => (1.0 - x, 1.0 - y),
        4 => (x, 1.0 - y),
        5 => (y, x),
        6 => (1.0 - y, x),
        7 => (1.0 - y, 1.0 - x),
        8 => (y, 1.0 - x),
        _ => (x, y),
    }
}

/// Where a point of the picture shown with orientation `o` is in the camera's frame (the pipeline's `oriented`).
pub fn orient_inverse(o: u32, (x, y): (f64, f64)) -> (f64, f64) {
    match o {
        2 => (1.0 - x, y),
        3 => (1.0 - x, 1.0 - y),
        4 => (x, 1.0 - y),
        5 => (y, x),
        6 => (y, 1.0 - x),
        7 => (1.0 - y, 1.0 - x),
        8 => (1.0 - y, x),
        _ => (x, y),
    }
}

/// The EXIF orientation of the picture the user sees: the file's `exif` orientation, then `quarters` clockwise
/// quarter-turns, then the flips (in the picture, as the pipeline does).
pub fn final_orientation(exif: u32, quarters: i32, flip_h: bool, flip_v: bool) -> u32 {
    const PROBE: [(f64, f64); 3] = [(0.2, 0.3), (0.7, 0.1), (0.4, 0.9)];
    let shown = |p: (f64, f64)| {
        let mut p = orient_forward(exif, p);
        for _ in 0..quarters.rem_euclid(4) {
            p = (1.0 - p.1, p.0);
        }
        if flip_h {
            p.0 = 1.0 - p.0;
        }
        if flip_v {
            p.1 = 1.0 - p.1;
        }
        p
    };
    (1..=8)
        .find(|o| PROBE.iter().all(|&p| {
            let (a, b) = (orient_forward(*o, p), shown(p));
            (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
        }))
        .unwrap_or(1)
}

/// The user's quarter-turns and flips that take the file's `exif` orientation to `shown`, with as few flips as
/// possible: `(quarters, flip_h, flip_v)`.
pub fn user_transform(exif: u32, shown: u32) -> (i32, bool, bool) {
    for (fh, fv) in [(false, false), (true, false), (false, true), (true, true)] {
        for q in 0..4 {
            if final_orientation(exif, q, fh, fv) == shown {
                return (q, fh, fv);
            }
        }
    }
    (0, false, false)
}

/// Our crop (insets in the picture the user sees) as Lightroom's rectangle in the camera's frame, as
/// `(left, top, right, bottom)` coordinates, for the orientation `shown`.
pub fn insets_to_camera_rect(shown: u32, (l, t, r, b): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let a = orient_inverse(shown, (l, t));
    let c = orient_inverse(shown, (1.0 - r, 1.0 - b));
    (a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1))
}

/// Lightroom's crop rectangle `(left, top, right, bottom)` in the camera's frame as our insets in the picture shown with
/// `shown`: `(left, top, right, bottom)` insets.
pub fn camera_rect_to_insets(shown: u32, (l, t, r, b): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let a = orient_forward(shown, (l, t));
    let c = orient_forward(shown, (r, b));
    let (x0, y0, x1, y1) = (a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1));
    (x0, y0, 1.0 - x1, 1.0 - y1)
}

/// Does the crop in a sidecar (`crs_geometry` and its `tiff:Orientation`) say what our own `params_json` project to for a file with EXIF
/// orientation `exif`? True when they agree, or when either cannot be judged. Used to tell Lightroom's later change from our own write (#333).
pub fn geometry_matches(params_json: &str, exif: u32, sidecar_orientation: Option<u32>, crs_geometry: &str) -> bool {
    use serde_json::Value;
    let (Ok(Value::Object(p)), Ok(Value::Object(g))) = (serde_json::from_str::<Value>(params_json), serde_json::from_str::<Value>(crs_geometry)) else {
        return true;
    };
    let n = |m: &serde_json::Map<String, Value>, k: &str| m.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
    let shown = final_orientation(exif, n(&p, "rotate_quarters") as i32, flag("flip_h"), flag("flip_v"));
    let ours = insets_to_camera_rect(shown, (n(&p, "crop_left"), n(&p, "crop_top"), n(&p, "crop_right"), n(&p, "crop_bottom")));
    let theirs = (n(&g, "crop_left"), n(&g, "crop_top"), 1.0 - n(&g, "crop_right"), 1.0 - n(&g, "crop_bottom"));
    let close = |a: f64, b: f64, tol: f64| (a - b).abs() < tol;
    close(ours.0, theirs.0, 1e-4)
        && close(ours.1, theirs.1, 1e-4)
        && close(ours.2, theirs.2, 1e-4)
        && close(ours.3, theirs.3, 1e-4)
        && close(n(&p, "straighten"), n(&g, "straighten"), 1e-3)
        && sidecar_orientation.map_or(true, |o| o == shown)
}

/// `params_json` with its geometry (crop, straighten, rotation, flips) replaced by `geometry` (what [`geometry_from_sidecar`] gave):
/// everything else of ours is kept.
pub fn replace_geometry(params_json: &str, geometry: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut m = match serde_json::from_str::<serde_json::Value>(params_json) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    for k in ["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten", "rotate_quarters", "flip_h", "flip_v"] {
        m.remove(k);
    }
    for (k, v) in geometry {
        m.insert(k.clone(), v.clone());
    }
    serde_json::Value::Object(m).to_string()
}

/// What identifies the sidecar of `media` as it is on disk: its modified time (ms) and size. Recorded when WE write it, so a different
/// stamp later means someone else wrote it since (#333). None when there is no sidecar.
pub fn sidecar_stamp(media: &Path) -> Option<String> {
    let md = std::fs::metadata(sidecar_path(media)).ok()?;
    let ms = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    Some(format!("{ms}:{}", md.len()))
}

/// A sidecar's geometry in the picture the user sees, for a file whose EXIF orientation is `exif`: the crop insets,
/// straighten, and the user's quarter-turns and flips, from what `read_sidecar` collected (`crs_params`, whose crop is
/// in the camera's frame) and the sidecar's `tiff:Orientation`. Returns a JSON object holding only the geometry keys that
/// the sidecar had.
pub fn geometry_from_sidecar(crs_params: &str, tiff_orientation: Option<u32>, exif: u32) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::{json, Value};
    let mut out = serde_json::Map::new();
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(crs_params) else { return out };
    let shown = tiff_orientation.filter(|o| (1..=8).contains(o)).unwrap_or(exif);
    let g = |k: &str| m.get(k).and_then(Value::as_f64);
    if let (Some(l), Some(t), Some(r), Some(b)) = (g("crop_left"), g("crop_top"), g("crop_right"), g("crop_bottom")) {
        // read_sidecar gives insets of the CAMERA's frame; the rectangle is what maps.
        let (cl, ct, cr, cb) = (l, t, 1.0 - r, 1.0 - b);
        let (il, it, ir, ib) = camera_rect_to_insets(shown, (cl, ct, cr, cb));
        for (k, v) in [("crop_left", il), ("crop_top", it), ("crop_right", ir), ("crop_bottom", ib)] {
            out.insert(k.into(), json!(v.clamp(0.0, 0.9)));
        }
    }
    if let Some(a) = g("straighten") {
        out.insert("straighten".into(), json!(a));
    }
    let (q, fh, fv) = user_transform(exif, shown);
    if q != 0 {
        out.insert("rotate_quarters".into(), json!(q));
    }
    if fh {
        out.insert("flip_h".into(), json!(true));
    }
    if fv {
        out.insert("flip_v".into(), json!(true));
    }
    out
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

/// The `xmpDM:pick` a flag is written as: 1 pick, -1 reject, 0 for anything else. A Keep (2) is 0 on purpose: Lightroom has no such flag and
/// sees the photo as unflagged (#1073); `storylight:Flag` carries the 2 beside it.
pub fn pick_of(flag: i8) -> i8 {
    match flag {
        1 => 1,
        -1 => -1,
        _ => 0,
    }
}

/// The (namespace, local, value) properties we own, for the given state.
/// `None` values mean "remove the property" (e.g. xmpDM:good when unflagged).
fn our_props(s: &SidecarState) -> Vec<(&'static str, &'static str, Option<String>)> {
    let mut out: Vec<(&'static str, &'static str, Option<String>)> = Vec::new();
    out.push(("xmpDM", "pick", Some(pick_of(s.flag).to_string())));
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
        let claim_key = |k: &str, x: f64| x != CRS_DEFAULTS.iter().find(|(d, _)| *d == k).map(|(_, v)| *v).unwrap_or(0.0);
        out.push(("crs", "ProcessVersion", Some("11.0".into())));
        if let Some(x) = num(v, "exposure").filter(|x| claim(*x)) {
            out.push(("crs", "Exposure2012", Some(format!("{}{:.2}", if x >= 0.0 { "+" } else { "" }, x))));
        }
        for (json_key, crs_name) in CRS_MAPPED {
            if let Some(x) = num(v, json_key).filter(|x| claim_key(json_key, *x)) {
                out.push(("crs", crs_name, Some(format!("{}{}", if x > 0.0 { "+" } else { "" }, x.round() as i64))));
            }
        }

        // The photo's own lens-correction choice (#688) is Lightroom's "Enable Profile Corrections". Claimed only
        // when the edit has one (a photo that follows the setting claims nothing and leaves Lightroom's alone).
        if let Some(on) = v.get("lens_correction").and_then(|x| x.as_bool()) {
            out.push(("crs", "LensProfileEnable", Some(if on { "1" } else { "0" }.into())));
        }

        // Crop and straighten. Lightroom stores the crop as *coordinates* of the
        // kept rectangle (0..1 of the CAMERA's frame, #332), where ours are insets
        // from each edge of the picture the user sees; `insets_to_camera_rect` maps one to the other
        // through the orientation, and the user's rotation and flips are written as `tiff:Orientation`.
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
        let quarters = num(v, "rotate_quarters").unwrap_or(0.0) as i32;
        let flip = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
        let (fh, fv) = (flip("flip_h"), flip("flip_v"));
        let turned = quarters.rem_euclid(4) != 0 || fh || fv;
        // The frame it is written in needs the file's own orientation (#332); without it nothing of the geometry is claimed.
        if let (true, Some(exif)) = (cropped || angle != 0.0 || turned, s.exif_orientation) {
            let shown = final_orientation(exif, quarters, fh, fv);
            let (cl, ct, cr, cb) = insets_to_camera_rect(shown, (l, t, r, b));
            out.push(("tiff", "Orientation", Some(shown.to_string())));
            out.push(("crs", "HasCrop", Some("True".into())));
            out.push(("crs", "CropLeft", Some(format!("{cl:.6}"))));
            out.push(("crs", "CropTop", Some(format!("{ct:.6}"))));
            out.push(("crs", "CropRight", Some(format!("{cr:.6}"))));
            out.push(("crs", "CropBottom", Some(format!("{cb:.6}"))));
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
        "tiff" => NS_TIFF,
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
    if our_props(s).iter().any(|(p, ..)| *p == "tiff") {
        desc.push_attribute(("xmlns:tiff", NS_TIFF));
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
            || (matches!(uri, NS_XMP | NS_XMPDM | NS_CRS | NS_STORYLIGHT | NS_TIFF)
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
    // HSL (the colour mixer) and colour grading (#79): Lightroom's own units, so the numbers go both ways as they are.
    ("hsl_hue_red", "HueAdjustmentRed"),
    ("hsl_hue_orange", "HueAdjustmentOrange"),
    ("hsl_hue_yellow", "HueAdjustmentYellow"),
    ("hsl_hue_green", "HueAdjustmentGreen"),
    ("hsl_hue_aqua", "HueAdjustmentAqua"),
    ("hsl_hue_blue", "HueAdjustmentBlue"),
    ("hsl_hue_purple", "HueAdjustmentPurple"),
    ("hsl_hue_magenta", "HueAdjustmentMagenta"),
    ("hsl_sat_red", "SaturationAdjustmentRed"),
    ("hsl_sat_orange", "SaturationAdjustmentOrange"),
    ("hsl_sat_yellow", "SaturationAdjustmentYellow"),
    ("hsl_sat_green", "SaturationAdjustmentGreen"),
    ("hsl_sat_aqua", "SaturationAdjustmentAqua"),
    ("hsl_sat_blue", "SaturationAdjustmentBlue"),
    ("hsl_sat_purple", "SaturationAdjustmentPurple"),
    ("hsl_sat_magenta", "SaturationAdjustmentMagenta"),
    ("hsl_lum_red", "LuminanceAdjustmentRed"),
    ("hsl_lum_orange", "LuminanceAdjustmentOrange"),
    ("hsl_lum_yellow", "LuminanceAdjustmentYellow"),
    ("hsl_lum_green", "LuminanceAdjustmentGreen"),
    ("hsl_lum_aqua", "LuminanceAdjustmentAqua"),
    ("hsl_lum_blue", "LuminanceAdjustmentBlue"),
    ("hsl_lum_purple", "LuminanceAdjustmentPurple"),
    ("hsl_lum_magenta", "LuminanceAdjustmentMagenta"),
    ("grading_shadows_hue", "ColorGradeShadowHue"),
    ("grading_shadows_sat", "ColorGradeShadowSat"),
    ("grading_shadows_lum", "ColorGradeShadowLum"),
    ("grading_midtones_hue", "ColorGradeMidtoneHue"),
    ("grading_midtones_sat", "ColorGradeMidtoneSat"),
    ("grading_midtones_lum", "ColorGradeMidtoneLum"),
    ("grading_highlights_hue", "ColorGradeHighlightHue"),
    ("grading_highlights_sat", "ColorGradeHighlightSat"),
    ("grading_highlights_lum", "ColorGradeHighlightLum"),
    ("grading_global_hue", "ColorGradeGlobalHue"),
    ("grading_global_sat", "ColorGradeGlobalSat"),
    ("grading_global_lum", "ColorGradeGlobalLum"),
    ("grading_blending", "ColorGradeBlending"),
    ("grading_balance", "ColorGradeBalance"),
];

/// The value of a mapped slider that means "untouched", where it is not zero: a sidecar write claims a `crs:` property only when its value differs from this
/// (the stop-gap rule in `our_props`), so Blending's default 50 does not claim `crs:ColorGradeBlending` on every photo with an edit.
const CRS_DEFAULTS: &[(&str, f64)] = &[("grading_blending", 50.0)];

/// Lightroom's older Split Toning properties (before Color Grading, 2020): read, never written. They mean the Shadows and Highlights wheels' hue and
/// saturation and the Balance. A sidecar that also has `crs:ColorGrade*` values uses those and ignores these.
const CRS_LEGACY_SPLIT: &[(&str, &str)] = &[
    ("SplitToningShadowHue", "grading_shadows_hue"),
    ("SplitToningShadowSaturation", "grading_shadows_sat"),
    ("SplitToningHighlightHue", "grading_highlights_hue"),
    ("SplitToningHighlightSaturation", "grading_highlights_sat"),
    ("SplitToningBalance", "grading_balance"),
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
    /// `tiff:Orientation`, the orientation the sidecar says the picture is shown with. Lightroom changes it when the photo
    /// is rotated or flipped there; the crop in `crs_params` is in the camera's frame ([`geometry_from_sidecar`]).
    pub orientation: Option<u32>,
    /// Lightroom's crop and straighten from `crs:`, as a JSON object (`crop_left` .. `crop_bottom` as insets of the CAMERA's frame,
    /// `straighten`), whether or not the sidecar also has our `storylight:Params` (#333): the seed needs it to see that someone else
    /// changed the geometry since our write.
    pub crs_geometry: Option<String>,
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
    let mut legacy_split: std::collections::BTreeMap<&'static str, f64> = Default::default();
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
                        (NS_STORYLIGHT, "Flag") => out.flag = val().and_then(|v| v.parse::<i8>().ok()).filter(|f| (-1..=2).contains(f)),
                        (NS_STORYLIGHT, "Params") => out.params_json = val(),
                        (NS_STORYLIGHT, "ParamsVersion") => {
                            out.params_version = val().and_then(|v| v.parse().ok())
                        }
                        (NS_XMPDM, "pick") => pick_fallback = val().and_then(|v| v.parse().ok()),
                        (NS_XMP, "Label") => out.label = val(),
                        (NS_TIFF, "Orientation") => out.orientation = val().and_then(|v| v.trim().parse().ok()),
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
                            } else if let Some((_, key)) = CRS_LEGACY_SPLIT.iter().find(|(n, _)| *n == name) {
                                if let Some(v) = val().and_then(|v| parse_crs_number(&v)) {
                                    legacy_split.insert(*key, v);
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
        // A Keep is written with pick 0, so Flag 2 beside pick 0 is ours and unchanged; any other difference is the outside tool's.
        if out.flag.map(pick_of) != Some(p) {
            out.flag = Some(p);
            out.foreign = true;
        }
    }
    out.caption = read_caption(&text);
    // The older Split Toning stands in for the grading wheels only when the sidecar has no Color Grading of its own (#79).
    if !crs.keys().any(|k| k.starts_with("grading_")) {
        crs.extend(legacy_split);
    }
    convert_crs_crop(&mut crs, has_crop);
    {
        let geom: serde_json::Map<String, serde_json::Value> = ["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten"]
            .iter()
            .filter_map(|k| crs.get(*k).map(|v| ((*k).to_string(), serde_json::json!(v))))
            .collect();
        if !geom.is_empty() {
            out.crs_geometry = Some(serde_json::Value::Object(geom).to_string());
        }
    }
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
            exif_orientation: None,
        }
    }

    /// #529: the caption is `dc:description` in the language-alternative form Lightroom reads and
    /// writes, written into a fresh sidecar and into an existing one (replacing Lightroom's own,
    /// whatever its form), taken away again with None, and read back exactly, specials included.
    #[test]
    fn the_caption_is_dc_description_written_replaced_cleared_and_read_back() {
        let tricky = "A witch & the cauldron <misty> \"morning\" - caf\u{e9}\nsecond line";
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

    /// A Keep (#1073) is written as pick 0 (Lightroom sees it as unflagged) with `storylight:Flag` 2, and reads back as a Keep that nobody
    /// else touched; a pick or reject set outside wins, and so does an outside tool clearing a pick.
    #[test]
    fn a_keep_is_written_as_pick_zero_and_reads_back_as_a_keep() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-keep-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("IMG_0040.CR3");
        write_sidecar(&media, &SidecarState { flag: 2, ..state() }).unwrap();
        let text = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        assert!(text.contains(r#"xmpDM:pick="0""#), "Lightroom reads a Keep as unflagged: {text}");
        assert!(!text.contains("xmpDM:good"), "a Keep is not a 'good' either: {text}");
        let r = read_sidecar(&media).unwrap();
        assert_eq!(r.flag, Some(2));
        assert!(!r.foreign, "what we wrote reads back as ours");
        // Lightroom picks it: the newer pick wins over our Keep.
        std::fs::write(sidecar_path(&media), text.replace(r#"xmpDM:pick="0""#, r#"xmpDM:pick="1""#)).unwrap();
        let r = read_sidecar(&media).unwrap();
        assert_eq!(r.flag, Some(1));
        assert!(r.foreign);
        // A pick that Lightroom un-flags reads as undecided, not as the stale pick.
        write_sidecar(&media, &SidecarState { flag: 1, ..state() }).unwrap();
        let text = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        std::fs::write(sidecar_path(&media), text.replace(r#"xmpDM:pick="1""#, r#"xmpDM:pick="0""#)).unwrap();
        assert_eq!(read_sidecar(&media).unwrap().flag, Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unflagged_removes_good() {
        let mut s = state();
        s.flag = 0;
        let x = fresh_sidecar(&s);
        assert!(x.contains(r#"xmpDM:pick="0""#));
        assert!(!x.contains("xmpDM:good"));
    }

    // ---- HSL and colour grading (#79) ----

    fn temp_media(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("sl-xmp-hsl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (dir.clone(), dir.join("IMG_0100.CR3"))
    }

    fn state_with(params: &str) -> SidecarState {
        SidecarState { flag: 0, label: None, params_json: Some(params.to_string()), params_version: 1, caption: None, exif_orientation: None }
    }

    /// What we write for the colour mixer and colour grading is Lightroom's own property in its own units, claimed only when it was moved: an untouched
    /// slider (0, and Blending at its default 50) claims nothing, so a Lightroom value beside it survives.
    #[test]
    fn hsl_and_grading_are_written_as_lightrooms_properties_and_only_when_moved() {
        let (dir, media) = temp_media("write");
        write_sidecar(
            &media,
            &state_with(r#"{"hsl_hue_green":34,"hsl_sat_green":60,"hsl_lum_blue":-100,"hsl_sat_red":0,"grading_midtones_hue":351,"grading_midtones_sat":9,"grading_shadows_lum":-20,"grading_blending":50,"grading_balance":0}"#),
        )
        .unwrap();
        let text = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        for want in [r#"crs:HueAdjustmentGreen="+34""#, r#"crs:SaturationAdjustmentGreen="+60""#, r#"crs:LuminanceAdjustmentBlue="-100""#, r#"crs:ColorGradeMidtoneHue="+351""#, r#"crs:ColorGradeMidtoneSat="+9""#, r#"crs:ColorGradeShadowLum="-20""#] {
            assert!(text.contains(want), "{want} is not in {text}");
        }
        for not in ["SaturationAdjustmentRed", "ColorGradeBlending", "ColorGradeBalance"] {
            assert!(!text.contains(not), "{not} (untouched) was claimed: {text}");
        }
        // Blending moved off its default is claimed.
        write_sidecar(&media, &state_with(r#"{"grading_blending":70}"#)).unwrap();
        assert!(std::fs::read_to_string(sidecar_path(&media)).unwrap().contains(r#"crs:ColorGradeBlending="+70""#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sidecar with only Lightroom's values reads as our keys, in the same units (the other direction of the round trip).
    #[test]
    fn lightrooms_hsl_and_color_grading_are_read_as_our_keys() {
        let (dir, media) = temp_media("read");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:HueAdjustmentRed="-22"
    crs:SaturationAdjustmentOrange="+12"
    crs:LuminanceAdjustmentMagenta="-3"
    crs:ColorGradeShadowHue="200"
    crs:ColorGradeShadowSat="35"
    crs:ColorGradeGlobalLum="-40"
    crs:ColorGradeBlending="60"
    crs:ColorGradeBalance="-10"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();
        let got: serde_json::Value = serde_json::from_str(&read_sidecar(&media).unwrap().crs_params.expect("crs values")).unwrap();
        let n = |k: &str| got.get(k).and_then(|v| v.as_f64());
        assert_eq!((n("hsl_hue_red"), n("hsl_sat_orange"), n("hsl_lum_magenta")), (Some(-22.0), Some(12.0), Some(-3.0)));
        assert_eq!((n("grading_shadows_hue"), n("grading_shadows_sat"), n("grading_global_lum")), (Some(200.0), Some(35.0), Some(-40.0)));
        assert_eq!((n("grading_blending"), n("grading_balance")), (Some(60.0), Some(-10.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The older Split Toning means the Shadows and Highlights wheels and Balance, when the sidecar has no Color Grading; with both, the Color Grading wins.
    #[test]
    fn the_older_split_toning_reads_as_the_wheels_and_color_grading_wins_over_it() {
        let (dir, media) = temp_media("split");
        let body = |extra: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:SplitToningShadowHue="101" crs:SplitToningShadowSaturation="12" crs:SplitToningHighlightHue="192" crs:SplitToningHighlightSaturation="4" crs:SplitToningBalance="-20" {extra}/></rdf:RDF></x:xmpmeta>"#
            )
        };
        std::fs::write(sidecar_path(&media), body("")).unwrap();
        let got: serde_json::Value = serde_json::from_str(&read_sidecar(&media).unwrap().crs_params.unwrap()).unwrap();
        let n = |k: &str| got.get(k).and_then(|v| v.as_f64());
        assert_eq!((n("grading_shadows_hue"), n("grading_shadows_sat"), n("grading_highlights_hue"), n("grading_highlights_sat"), n("grading_balance")), (Some(101.0), Some(12.0), Some(192.0), Some(4.0), Some(-20.0)));
        std::fs::write(sidecar_path(&media), body(r#"crs:ColorGradeMidtoneHue="351" crs:ColorGradeMidtoneSat="9""#)).unwrap();
        let got: serde_json::Value = serde_json::from_str(&read_sidecar(&media).unwrap().crs_params.unwrap()).unwrap();
        assert!(got.get("grading_shadows_sat").is_none() && got.get("grading_balance").is_none(), "the older properties are ignored beside Color Grading: {got}");
        assert_eq!(got.get("grading_midtones_hue").and_then(|v| v.as_f64()), Some(351.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Lightroom HSL value we do not claim survives our write, and one we do claim is replaced.
    #[test]
    fn a_foreign_hsl_value_survives_a_write_that_does_not_claim_it() {
        let (dir, media) = temp_media("foreign");
        std::fs::write(
            sidecar_path(&media),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:HueAdjustmentRed="+20" crs:SaturationAdjustmentGreen="-30" crs:ColorGradeBlending="70"/></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();
        write_sidecar(&media, &state_with(r#"{"hsl_sat_green":-45,"contrast":10}"#)).unwrap();
        let text = std::fs::read_to_string(sidecar_path(&media)).unwrap();
        assert!(text.contains(r#"crs:HueAdjustmentRed="+20""#) && text.contains(r#"crs:ColorGradeBlending="70""#), "Lightroom's own values are kept: {text}");
        assert!(text.contains(r#"crs:SaturationAdjustmentGreen="-45""#) && !text.contains(r#"SaturationAdjustmentGreen="-30""#), "ours replaces the one we claim: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #933: Trained denoise is not a Lightroom setting. It rides in our own `storylight:Params` blob (so a sidecar read brings it back and never
    /// clears it) and no `crs:` key is written for it, which Lightroom would not know.
    #[test]
    fn the_trained_denoise_switch_round_trips_in_the_params_and_has_no_crs_key() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-trained-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for on in [true, false] {
            let media = dir.join(format!("IMG_{on}.CR3"));
            let s = SidecarState { params_json: Some(format!(r#"{{"exposure":0.5,"trained_denoise":{on}}}"#)), ..state() };
            write_sidecar(&media, &s).unwrap();
            let text = std::fs::read_to_string(sidecar_path(&media)).unwrap();
            assert!(!text.to_lowercase().contains("crs:trained") && !text.contains("TrainedDenoise"), "no Lightroom key for it: {text}");
            let got: serde_json::Value = serde_json::from_str(&read_sidecar(&media).unwrap().params_json.unwrap()).unwrap();
            assert_eq!(got["trained_denoise"].as_bool(), Some(on), "the switch comes back as it was: {got}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1144: an art filter is ours alone: it rides in `storylight:Params` and comes back from a sidecar read.
    #[test]
    fn an_art_filter_round_trips_in_the_params() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-artfilter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("IMG.CR3");
        let s = SidecarState { params_json: Some(r#"{"exposure":0.5,"art_filter":{"id":"honey","strength":60.0}}"#.into()), ..state() };
        write_sidecar(&media, &s).unwrap();
        let got: serde_json::Value = serde_json::from_str(&read_sidecar(&media).unwrap().params_json.unwrap()).unwrap();
        assert_eq!(got["art_filter"], serde_json::json!({ "id": "honey", "strength": 60.0 }));
        let _ = std::fs::remove_dir_all(&dir);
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
            exif_orientation: None,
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
            exif_orientation: None,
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
        SidecarState { flag: 0, label: None, params_json: Some(json.into()), params_version: 1, caption: None, exif_orientation: Some(1) }
    }

    fn state_for(exif: u32, json: &str) -> SidecarState {
        SidecarState { params_json: Some(json.into()), exif_orientation: Some(exif), ..Default::default() }
    }

    /// The numbers are Lightroom's own: a sidecar it wrote for an R5 portrait (8192 x 5464, `tiff:Orientation="6"`) holds the crop
    /// 0.232453 / 0 / 0.764855 / 0.798214, which is exactly square in the camera's frame (4361 x 4361) and an odd 0.53 x 0.80 of the upright
    /// picture. So Lightroom's crop is in the camera's frame, and ours (in the picture the user sees) has to be mapped (#332).
    const LR_PORTRAIT: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
   tiff:Orientation="6" crs:HasCrop="True" crs:CropTop="0" crs:CropLeft="0.232453" crs:CropBottom="0.798214" crs:CropRight="0.764855" crs:CropAngle="0"/>
</rdf:RDF></x:xmpmeta>"#;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-5
    }

    /// Our crop on a portrait raw is written in the camera's frame, with the orientation Lightroom shows it with.
    #[test]
    fn a_portrait_raws_crop_is_written_in_the_cameras_frame() {
        // The upright picture's crop that Lightroom's rectangle above is: left 0.2018, top 0.2325, right 0, bottom 0.2351.
        let x = fresh_sidecar(&state_for(6, r#"{"crop_left":0.201786,"crop_top":0.232453,"crop_right":0.0,"crop_bottom":0.235145}"#));
        assert!(x.contains(r#"tiff:Orientation="6""#), "{x}");
        assert!(x.contains(r#"crs:CropLeft="0.232453""#), "{x}");
        assert!(x.contains(r#"crs:CropTop="0.000000""#), "{x}");
        assert!(x.contains(r#"crs:CropRight="0.764855""#), "{x}");
        assert!(x.contains(r#"crs:CropBottom="0.798214""#), "{x}");
    }

    /// Lightroom's own sidecar reads back as the crop the user sees.
    #[test]
    fn lightrooms_portrait_crop_reads_as_the_picture_the_user_sees() {
        let dir = std::env::temp_dir().join(format!("sl-xmp-lrportrait-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("BH1A2818.CR3");
        std::fs::write(sidecar_path(&media), LR_PORTRAIT).unwrap();
        let r = read_sidecar(&media).expect("a Lightroom sidecar");
        assert_eq!(r.orientation, Some(6));
        let g = geometry_from_sidecar(&r.crs_params.expect("crs"), r.orientation, 6);
        let get = |k: &str| g.get(k).and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
        assert!(near(get("crop_left"), 0.201786) && near(get("crop_top"), 0.232453), "{g:?}");
        assert!(near(get("crop_right"), 0.0) && near(get("crop_bottom"), 0.235145), "{g:?}");
        assert!(!g.contains_key("rotate_quarters") && !g.contains_key("flip_h"), "no user rotation: the orientation is the camera's: {g:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A quarter-turn the user made is `tiff:Orientation`, and the crop follows it. Written and read back, it is the same crop and the
    /// same turn (the pair of mappings is each other's inverse, or a round trip would walk the crop).
    #[test]
    fn a_rotation_and_flips_round_trip_through_the_sidecar() {
        for exif in 1..=8u32 {
            for (q, fh, fv) in [(0, false, false), (1, false, false), (2, false, false), (3, false, false), (0, true, false), (1, true, false), (0, false, true), (3, true, false)] {
                let json = format!(
                    r#"{{"crop_left":0.1,"crop_top":0.2,"crop_right":0.3,"crop_bottom":0.05,"rotate_quarters":{q},"flip_h":{fh},"flip_v":{fv}}}"#
                );
                let x = fresh_sidecar(&state_for(exif, &json));
                let shown = final_orientation(exif, q, fh, fv);
                assert!(x.contains(&format!(r#"tiff:Orientation="{shown}""#)), "exif {exif} q{q} {fh} {fv}: {x}");
                // read it back the way the seed does
                let dir = std::env::temp_dir().join(format!("sl-xmp-rot-{}-{exif}-{q}-{fh}-{fv}", std::process::id()));
                let _ = std::fs::create_dir_all(&dir);
                let media = dir.join("IMG_1.CR3");
                // Without our own params, which would win: the crs half is what Lightroom would see.
                let cut = x.find(" storylight:Params=\"").map(|i| {
                    let end = x[i + 21..].find('"').unwrap() + i + 21 + 1;
                    format!("{}{}", &x[..i], &x[end..])
                });
                std::fs::write(sidecar_path(&media), cut.as_deref().unwrap_or(&x)).unwrap();
                let r = read_sidecar(&media).expect("our sidecar");
                // our own params would win, so read the crs half alone
                let g = geometry_from_sidecar(&r.crs_params.clone().expect("crs"), r.orientation, exif);
                let get = |k: &str| g.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                assert!(near(get("crop_left"), 0.1) && near(get("crop_top"), 0.2) && near(get("crop_right"), 0.3) && near(get("crop_bottom"), 0.05), "exif {exif} q{q} {fh} {fv}: {g:?}");
                let (gq, gfh, gfv) = (get("rotate_quarters") as i32, g.get("flip_h").is_some(), g.get("flip_v").is_some());
                assert_eq!(final_orientation(exif, gq, gfh, gfv), shown, "exif {exif} q{q} {fh} {fv}: read back as {gq} {gfh} {gfv}");
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    /// XMP-8 by hand, one case per quarter-turn and per flip, for a landscape raw (EXIF 1) cropped 0.10 left, 0.20 top, 0.30 right, 0.05 bottom of
    /// the picture the user sees. The expected numbers are worked out on paper from the rule Lightroom's own portrait sidecar proved (above): the
    /// kept rectangle's corners (0.10, 0.20) and (0.70, 0.95) of the picture shown go back to the camera's frame through the inverse of the
    /// orientation shown, and `tiff:Orientation` is that orientation. A quarter-turn clockwise of EXIF 1 is 6, a half-turn 3, three quarters 8;
    /// a left-right flip is 2, a top-bottom flip 4.
    #[test]
    fn each_quarter_turn_and_flip_writes_the_orientation_and_the_crop_worked_out_by_hand() {
        // (user transform, tiff:Orientation, CropLeft, CropTop, CropRight, CropBottom)
        let cases: [(&str, u32, [&str; 4]); 6] = [
            (r#""rotate_quarters":1"#, 6, ["0.200000", "0.300000", "0.950000", "0.900000"]),
            (r#""rotate_quarters":2"#, 3, ["0.300000", "0.050000", "0.900000", "0.800000"]),
            (r#""rotate_quarters":3"#, 8, ["0.050000", "0.100000", "0.800000", "0.700000"]),
            (r#""flip_h":true"#, 2, ["0.300000", "0.200000", "0.900000", "0.950000"]),
            (r#""flip_v":true"#, 4, ["0.100000", "0.050000", "0.700000", "0.800000"]),
            (r#""rotate_quarters":0"#, 1, ["0.100000", "0.200000", "0.700000", "0.950000"]),
        ];
        for (turn, shown, [l, t, r, b]) in cases {
            let json = format!(r#"{{"crop_left":0.1,"crop_top":0.2,"crop_right":0.3,"crop_bottom":0.05,{turn}}}"#);
            let x = fresh_sidecar(&state_for(1, &json));
            assert!(x.contains(&format!(r#"tiff:Orientation="{shown}""#)), "{turn}: {x}");
            for (name, want) in [("CropLeft", l), ("CropTop", t), ("CropRight", r), ("CropBottom", b)] {
                assert!(x.contains(&format!(r#"crs:{name}="{want}""#)), "{turn}: crs:{name} should be {want}: {x}");
            }
        }
    }

    /// The straighten angle is written as it is and read back as it is under every orientation the photo can be shown with, together with a
    /// crop: 8 file orientations x the user's turns and flips x a crop x a straighten (#92 XMP-8). Whether Lightroom measures the angle in the
    /// turned picture or in the camera's frame is for JW's Lightroom check (a rotated and a straightened sidecar); the writer and the reader
    /// agree with each other here, which is what the round trip can prove.
    #[test]
    fn a_straighten_survives_every_orientation_with_a_crop() {
        for exif in 1..=8u32 {
            for (q, fh, fv) in [(0, false, false), (1, false, false), (2, false, false), (3, false, false), (0, true, false), (0, false, true), (1, true, false), (3, false, true)] {
                for angle in [-7.25f64, 0.5, 12.0] {
                    let json = format!(
                        r#"{{"crop_left":0.1,"crop_top":0.2,"crop_right":0.3,"crop_bottom":0.05,"straighten":{angle},"rotate_quarters":{q},"flip_h":{fh},"flip_v":{fv}}}"#
                    );
                    let x = fresh_sidecar(&state_for(exif, &json));
                    assert!(x.contains(&format!(r#"crs:CropAngle="{angle:.4}""#)), "exif {exif} q{q} {fh} {fv} angle {angle}: {x}");
                    let dir = std::env::temp_dir().join(format!("sl-xmp-ang-{}-{exif}-{q}-{fh}-{fv}-{}", std::process::id(), (angle * 100.0) as i64));
                    let _ = std::fs::create_dir_all(&dir);
                    let media = dir.join("IMG_1.CR3");
                    let cut = x.find(" storylight:Params=\"").map(|i| {
                        let end = x[i + 21..].find('"').unwrap() + i + 21 + 1;
                        format!("{}{}", &x[..i], &x[end..])
                    });
                    std::fs::write(sidecar_path(&media), cut.as_deref().unwrap_or(&x)).unwrap();
                    let r = read_sidecar(&media).expect("our sidecar");
                    let g = geometry_from_sidecar(&r.crs_params.clone().expect("crs"), r.orientation, exif);
                    let got = g.get("straighten").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    assert!((got - angle).abs() < 1e-3, "exif {exif} q{q} {fh} {fv}: wrote {angle}, read {got}: {g:?}");
                    let get = |k: &str| g.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    assert!(near(get("crop_left"), 0.1) && near(get("crop_top"), 0.2) && near(get("crop_right"), 0.3) && near(get("crop_bottom"), 0.05), "{g:?}");
                    let _ = std::fs::remove_dir_all(&dir);
                }
            }
        }
    }

    /// The composition agrees with the pipeline's `compose_quarter_turns` (1 -> 6 -> 3 -> 8, 2 -> 7 -> 4 -> 5 under a clockwise turn).
    #[test]
    fn a_clockwise_quarter_turn_walks_the_exif_cycles_the_pipeline_uses() {
        for (from, to) in [(1, 6), (6, 3), (3, 8), (8, 1), (2, 7), (7, 4), (4, 5), (5, 2)] {
            assert_eq!(final_orientation(from, 1, false, false), to, "{from} turned once");
        }
        assert_eq!(final_orientation(6, 0, false, false), 6);
        assert_eq!(user_transform(6, 6), (0, false, false));
        assert_eq!(user_transform(1, 3), (2, false, false), "a half turn, no flip");
    }

    /// Without the file's orientation nothing of the geometry is claimed: a wrong frame is worse than none.
    #[test]
    fn an_unknown_exif_orientation_writes_no_geometry() {
        let st = SidecarState { params_json: Some(r#"{"crop_left":0.1,"straighten":2.0}"#.into()), exif_orientation: None, ..Default::default() };
        let x = fresh_sidecar(&st);
        assert!(!x.contains("crs:HasCrop") && !x.contains("crs:CropLeft") && !x.contains("tiff:Orientation"), "{x}");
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

        let mut s = SidecarState { flag: 0, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None };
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
