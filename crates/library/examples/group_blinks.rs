//! Blinks in group shots (TODO #174, JW 2026-09-12: "if there are four faces, any
//! blink is bad. As we grow from that, we have to subtract less per blink because
//! large crowds often have blinking."). A measurement tool, no product code: every
//! folder is read, never written (stored analysis records, signature cache, thumbnails).
//!
//! Today the rank looks at the largest face only (`rubric::face::judged`), so a
//! blink on any other face costs nothing. The plan: count the faces that count
//! (confident, big enough, and at least half the height of the largest), call b the
//! ones whose `eyes_call` has a penalty, w = min(1, 4b/n), and cap the sharpness
//! sub-score at 1 - w * (1 - the worst penalty). This tool applies that plan on the
//! stored records, beside the rank as it is, so the numbers can be read before any
//! code changes:
//!
//! ```text
//! group_blinks --survey FOLDER...                 faces per frame, per collection
//! group_blinks --stacks OUTDIR FOLDER...          stacks of 2-4 faces and crowds: n, b, w,
//!                                                 old and new rank, the winner, contact sheets
//! ```
//!
//! The ranks are recomputed here from the same public pieces (`rank_stack` for the
//! rank as it is; the weights below are `RANK_W_*` in lib.rs, checked by the old rank
//! coming out equal). Each frame is judged in its burst as today, and the frame's
//! burst (decided by its largest face) is used for every face: a limit of the plan
//! as written, counted in the output (`b` of faces held across the burst is not
//! tracked per face).

use std::path::{Path, PathBuf};

use storylight_library::rubric::face::{self, EyesCall, MIN_FACE_SCORE};
use storylight_library::rubric::{sharpness::SharpnessRamp, Rubric};
use storylight_library::subjects::{Face, Subjects};
use storylight_library::{rank_stack, stack_stats_probe, stored_record_probe};

const W_SHARP: f32 = 0.60;
const W_EXPOSURE: f32 = 0.20;
const W_CONTRAST: f32 = 0.12;
const W_COLOR: f32 = 0.08;

/// The faces that count in a frame, and the ones that would count without the
/// "at least half the largest" rule.
fn counting(s: &Subjects) -> (Vec<&Face>, usize) {
    let min = face::min_height(s);
    let ok: Vec<&Face> = s.faces.iter().filter(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= min).collect();
    let tallest = ok.iter().map(|f| f.rect.height()).fold(0.0f32, f32::max);
    let without = ok.len();
    (ok.into_iter().filter(|f| f.rect.height() >= tallest * 0.5).collect(), without)
}

/// One frame's numbers.
#[derive(Clone, Debug, Default)]
struct Row {
    name: String,
    path: String,
    n: usize,
    n_all: usize,
    b: usize,
    w: f32,
    readings: usize,
    old_rank: f32,
    new_rank: f32,
    /// The library's own rank (`rank_stack`), which must equal `new_rank`.
    lib_rank: f32,
    /// (penalised, held or looking down, open) among the faces that count
    calls: (usize, usize, usize),
    boxes: Vec<(f32, f32, f32, f32, char)>,
}

fn epoch_of(p: &str) -> Option<i64> {
    storylight_ingest::capture::capture_time(Path::new(p)).or_else(|| storylight_ingest::capture::mtime_of(Path::new(p)))
}

/// The rows of one stack's frames, in capture order, judged in their bursts.
fn rows_of(paths: &[String]) -> Vec<Row> {
    let mut frames: Vec<(String, Option<i64>)> = paths.iter().map(|p| (p.clone(), epoch_of(p))).collect();
    frames.sort_by_key(|f| f.1);
    let old = rank_stack(&frames);
    // The burst of each frame, as `bursts_of` makes it (largest face's lids).
    let lids: Vec<Option<bool>> = frames
        .iter()
        .map(|(p, _)| stored_record_probe(p).and_then(|r| r.0).as_ref().and_then(face::judged).and_then(face::lids_lowered))
        .collect();
    let seq: Vec<(Option<i64>, Option<bool>)> = frames.iter().zip(&lids).map(|((_, t), l)| (*t, *l)).collect();
    let mut out = vec![];
    for (i, (p, _)) in frames.iter().enumerate() {
        let burst = face::burst_at(&seq, i);
        let rec = stored_record_probe(p);
        let mut row = Row { name: Path::new(p).file_name().unwrap().to_string_lossy().into_owned(), path: p.clone(), ..Row::default() };
        // `rank_stack` is the library's rank, which now weighs the group (#174): its
        // exposure, contrast and colour are used here, and its rank checks this tool's.
        let (exposure, contrast, color, lib_rank) = (old[i].0 .1, old[i].0 .2, old[i].0 .3, old[i].0 .4);
        // The sharpness before any eyes cap, as rank_parts_in makes it.
        let mut sharp = old[i].0 .0;
        let mut old_sharp = old[i].0 .0;
        if let Some((Some(s), sh, ..)) = &rec {
            let (faces, all) = counting(s);
            row.n = faces.len();
            row.n_all = all;
            let judged = face::judged(s);
            let uncapped = judged
                .and_then(|f| f.sharp)
                .map(|v| face::FaceSharpnessRank.judge(v).unit_interval())
                .or_else(|| sh.map(|x| SharpnessRamp.judge(x.best_region).unit_interval()))
                .unwrap_or(0.5);
            sharp = uncapped;
            let mut worst: Option<f32> = None;
            for f in &faces {
                let call = face::eyes_call(f, burst);
                if call.is_some() {
                    row.readings += 1;
                }
                let kind = match call {
                    Some(EyesCall::Closed(sc)) => {
                        row.b += 1;
                        worst = Some(worst.map_or(sc.unit_interval(), |w: f32| w.min(sc.unit_interval())));
                        row.calls.0 += 1;
                        'x'
                    }
                    Some(EyesCall::Held) | Some(EyesCall::LookingDown) => {
                        row.calls.1 += 1;
                        'h'
                    }
                    Some(EyesCall::Open) => {
                        row.calls.2 += 1;
                        'o'
                    }
                    None => '?',
                };
                row.boxes.push((f.rect.x1, f.rect.y1, f.rect.x2, f.rect.y2, kind));
            }
            // The faces counted are the ones whose eyes could be read (the Code
            // Reviewer's call on the plan's point 1).
            row.w = if row.readings == 0 { 0.0 } else { (4.0 * row.b as f32 / row.readings as f32).min(1.0) };
            if let Some(p) = worst {
                sharp = uncapped.min(1.0 - row.w * (1.0 - p));
            }
            // The rank as it was: only the largest face's call counted.
            old_sharp = judged.and_then(|f| face::eyes_call(f, burst)).and_then(EyesCall::penalty).map_or(uncapped, |s| uncapped.min(s.unit_interval()));
        }
        let rank_of = |sharp: f32| ((W_SHARP * sharp + W_EXPOSURE * exposure + W_CONTRAST * contrast + W_COLOR * color) * 4.0).clamp(0.0, 4.0);
        row.old_rank = rank_of(old_sharp);
        row.new_rank = rank_of(sharp);
        row.lib_rank = lib_rank;
        out.push(row);
    }
    out
}

fn media_in(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = walkdir::WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && storylight_ingest::is_media_path(e.path()))
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn survey(folders: &[String]) {
    println!("{:<46} {:>6} {:>7} {:>6} {:>6} {:>6} {:>6} {:>8}", "collection", "files", "records", ">=1", ">=3", ">=8", ">=10", "eye rdgs");
    for dir in folders {
        let name = Path::new(dir).file_name().unwrap().to_string_lossy().into_owned();
        let files = media_in(dir);
        let (mut rec, mut c1, mut c3, mut c8, mut c10, mut eyes) = (0, 0, 0, 0, 0, 0);
        for p in &files {
            let Some((Some(s), ..)) = stored_record_probe(p) else { continue };
            rec += 1;
            let (faces, _) = counting(&s);
            let n = faces.len();
            c1 += (n >= 1) as usize;
            c3 += (n >= 3) as usize;
            c8 += (n >= 8) as usize;
            c10 += (n >= 10) as usize;
            eyes += faces.iter().filter(|f| face::eyes_score(f).is_some()).count();
        }
        if rec > 0 {
            println!("{:<46} {:>6} {:>7} {:>6} {:>6} {:>6} {:>6} {:>8}", name.chars().take(46).collect::<String>(), files.len(), rec, c1, c3, c8, c10, eyes);
        }
    }
}

fn sheet(path: &Path, title: &str, rows: &[Row], winner: (usize, usize)) -> anyhow::Result<()> {
    use ab_glyph::{FontVec, PxScale};
    use image::{imageops, Rgb, RgbImage};
    use imageproc::drawing::{draw_hollow_rect_mut, draw_text_mut};
    use imageproc::rect::Rect;
    let font = ["C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\arial.ttf"]
        .iter()
        .find_map(|p| std::fs::read(p).ok().and_then(|b| FontVec::try_from_vec(b).ok()))
        .ok_or_else(|| anyhow::anyhow!("no font"))?;
    const TW: u32 = 480;
    const TH: u32 = 320;
    let per = rows.len().min(4) as u32;
    let lines = (rows.len() as u32).div_ceil(4);
    let mut img = RgbImage::from_pixel(per * (TW + 8), 54 + lines * (TH + 84), Rgb([24, 24, 24]));
    draw_text_mut(&mut img, Rgb([230, 230, 230]), 8, 8, PxScale::from(30.0), &font, title);
    for (i, r) in rows.iter().enumerate() {
        let (x0, y0) = ((i as u32 % 4) * (TW + 8), 54 + (i as u32 / 4) * (TH + 84));
        if let Ok(j) = storylight_ingest::thumbnail_cached(&r.path, 640) {
            if let Ok(t) = image::load_from_memory(&j) {
                let t = imageops::resize(&t.to_rgb8(), TW, TH, imageops::FilterType::Triangle);
                imageops::overlay(&mut img, &t, x0 as i64, y0 as i64);
                for &(a, b, c, d, k) in &r.boxes {
                    let col = match k {
                        'x' => Rgb([255, 70, 70]),
                        'h' => Rgb([255, 200, 60]),
                        'o' => Rgb([90, 220, 120]),
                        _ => Rgb([150, 150, 150]),
                    };
                    let (rx, ry) = ((a * TW as f32) as i32, (b * TH as f32) as i32);
                    let (rw, rh) = ((((c - a) * TW as f32) as u32).max(2), (((d - b) * TH as f32) as u32).max(2));
                    draw_hollow_rect_mut(&mut img, Rect::at(x0 as i32 + rx, y0 as i32 + ry).of_size(rw, rh), col);
                }
            }
        }
        let crown = if i == winner.0 && i == winner.1 {
            "  winner (both)"
        } else if i == winner.0 {
            "  winner today"
        } else if i == winner.1 {
            "  winner with the plan"
        } else {
            ""
        };
        draw_text_mut(&mut img, Rgb([230, 230, 230]), x0 as i32 + 4, (y0 + TH + 4) as i32, PxScale::from(24.0), &font, &format!("{}{crown}", r.name));
        draw_text_mut(
            &mut img,
            Rgb([190, 190, 190]),
            x0 as i32 + 4,
            (y0 + TH + 34) as i32,
            PxScale::from(22.0),
            &font,
            &format!("faces {}  blinks {}  weight {:.2}   rank {:.2} -> {:.2}", r.n, r.b, r.w, r.old_rank, r.new_rank),
        );
    }
    img.save(path)?;
    Ok(())
}

fn stacks(out: &Path, folders: &[String]) -> anyhow::Result<()> {
    std::fs::create_dir_all(out)?;
    // (score for choosing, collection, rows)
    let mut small: Vec<(f32, String, Vec<Row>)> = vec![];
    let mut crowds: Vec<(f32, String, Vec<Row>)> = vec![];
    let mut half_rule: (usize, usize, usize) = (0, 0, 0); // frames, where the half rule dropped a face, faces dropped
    // frames with a counting face, counting faces, with a trusted eye reading, blinks, held or looking down, frames with a blink
    let mut totals: (usize, usize, usize, usize, usize, usize) = (0, 0, 0, 0, 0, 0);
    let mut by_n = [(0usize, 0usize); 13]; // by faces that count: frames, frames with a blink
    let (mut checked, mut mismatched) = (0usize, Vec::<String>::new());
    for dir in folders {
        let name = Path::new(dir).file_name().unwrap().to_string_lossy().into_owned();
        for (_, _, pics) in stack_stats_probe(dir, 12, None) {
            if pics.len() < 2 {
                continue;
            }
            let paths: Vec<String> = pics.iter().map(|p| p.0.clone()).collect();
            let rows = rows_of(&paths);
            for r in &rows {
                checked += 1;
                if (r.lib_rank - r.new_rank).abs() > 1e-4 {
                    mismatched.push(format!("{} {:.4} against {:.4}", r.name, r.lib_rank, r.new_rank));
                }
                if r.n >= 1 {
                    totals.0 += 1;
                    totals.1 += r.n;
                    totals.2 += r.readings;
                    totals.3 += r.b;
                    totals.4 += r.calls.1;
                    if r.b > 0 {
                        totals.5 += 1;
                    }
                    if r.n >= 3 {
                        by_n[r.n.min(12)].0 += 1;
                        by_n[r.n.min(12)].1 += (r.b > 0) as usize;
                    }
                }
            }
            let ns: Vec<usize> = rows.iter().map(|r| r.n).collect();
            let top = *ns.iter().max().unwrap_or(&0);
            if top < 2 || rows.iter().filter(|r| r.readings > 0).count() < 2 {
                continue;
            }
            for r in &rows {
                half_rule.0 += (r.n_all > 0) as usize;
                half_rule.1 += (r.n_all > r.n) as usize;
                half_rule.2 += r.n_all - r.n;
            }
            let blinky = rows.iter().filter(|r| r.b > 0).count();
            if blinky == 0 || blinky == rows.len() {
                continue;
            }
            // Informative: the ranking changes, or the frames differ in blinks.
            let flips = (rows.iter().map(|r| r.old_rank).fold(f32::MIN, f32::max) - rows.iter().map(|r| r.new_rank).fold(f32::MIN, f32::max)).abs();
            let score = flips + blinky as f32 * 0.01 + rows.len() as f32 * 0.001;
            let median = {
                let mut v = ns.clone();
                v.sort();
                v[v.len() / 2]
            };
            if (2..=4).contains(&median) {
                small.push((score, name.clone(), rows));
            } else if median >= 8 {
                crowds.push((score, name.clone(), rows));
            }
        }
    }
    println!(
        "half-height rule on the stacks seen: {} frames with faces, {} of them lose at least one face to it, {} faces dropped in all",
        half_rule.0, half_rule.1, half_rule.2
    );
    println!(
        "check: this tool's new rank equals the library's (rank_stack) on {} of {} frames{}",
        checked - mismatched.len(),
        checked,
        if mismatched.is_empty() { String::new() } else { format!("; differs: {}", mismatched.iter().take(5).cloned().collect::<Vec<_>>().join(", ")) }
    );
    println!(
        "frames in stacks of 2+ with a counting face: {}; counting faces {}; of those with a trusted eye reading {} ({:.0}%); called blinks {} ({:.1}% of the read faces; {} frames have one); held or looking down {}",
        totals.0,
        totals.1,
        totals.2,
        100.0 * totals.2 as f64 / totals.1.max(1) as f64,
        totals.3,
        100.0 * totals.3 as f64 / totals.2.max(1) as f64,
        totals.5,
        totals.4
    );
    println!("frames with a blink among the frames that have n counting faces (3+): {}", (3..=12).filter(|k| by_n[*k].0 > 0).map(|k| format!("{}{}: {}/{}", k, if k == 12 { "+" } else { "" }, by_n[k].1, by_n[k].0)).collect::<Vec<_>>().join("  "));
    small.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    crowds.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("candidates: {} stacks of 2-4 faces with some blinks, {} crowds of 8+", small.len(), crowds.len());
    // GROUP_BLINKS_PIN: file names, comma separated; the stacks that hold them are
    // shown instead, to compare the same stacks across runs.
    let pins: Vec<String> = std::env::var("GROUP_BLINKS_PIN").map(|v| v.split(',').map(|s| s.trim().to_string()).collect()).unwrap_or_default();
    let chosen: Vec<(&str, &(f32, String, Vec<Row>))> = if pins.is_empty() {
        small.iter().take(3).map(|s| ("stack", s)).chain(crowds.iter().take(2).map(|s| ("crowd", s))).collect()
    } else {
        small
            .iter()
            .map(|s| ("stack", s))
            .chain(crowds.iter().map(|s| ("crowd", s)))
            .filter(|(_, s)| s.2.iter().any(|r| pins.iter().any(|p| *p == r.name)))
            .collect()
    };
    for (k, (kind, (_, name, rows))) in chosen.iter().enumerate() {
        let best = |f: fn(&Row) -> f32| rows.iter().enumerate().max_by(|a, b| f(a.1).partial_cmp(&f(b.1)).unwrap()).unwrap().0;
        let (wo, wn) = (best(|r| r.old_rank), best(|r| r.new_rank));
        println!("\n{kind} {} from {name}: {} frames; the winner today is {}, with the plan {}{}", k + 1, rows.len(), rows[wo].name, rows[wn].name, if wo == wn { " (the same)" } else { " (it changes)" });
        println!("  {:<16} {:>3} {:>5} {:>3} {:>5} {:>8} {:>9}   calls (blink / held / open)", "frame", "n", "n+<half", "b", "w", "old rank", "new rank");
        for r in rows.iter() {
            println!(
                "  {:<16} {:>3} {:>7} {:>3} {:>5.2} {:>8.2} {:>9.2}   {} / {} / {}",
                r.name, r.n, r.n_all, r.b, r.w, r.old_rank, r.new_rank, r.calls.0, r.calls.1, r.calls.2
            );
        }
        let file = out.join(format!("{kind}-{}-{}.jpg", k + 1, name.chars().filter(|c| c.is_ascii_alphanumeric()).take(24).collect::<String>()));
        sheet(&file, &format!("{name}: {kind}; red box = a blink counted, amber = held or looking down, green = open, grey = no eye reading; a frame's faces are the ones that count"), rows, (wo, wn))?;
        println!("  sheet: {}", file.display());
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut folders: Vec<String> = vec![];
    let mut out: Option<PathBuf> = None;
    let mut survey_only = false;
    let mut analyse = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--survey" => survey_only = true,
            // The app's own analysis pass (people and faces, eyes, sharpness, tone)
            // on each folder, which stores its records in the analysis cache as the
            // app does; needs STORYLIGHT_MODELS (the repo's models folder).
            "--analyse" => analyse = true,
            "--stacks" => out = Some(args.next().expect("an output folder").into()),
            _ => folders.push(a),
        }
    }
    if analyse {
        for dir in &folders {
            let t = std::time::Instant::now();
            let n = storylight_library::analyse_folder(dir);
            println!("{dir}: {n} frames looked at in {:.0} s", t.elapsed().as_secs_f64());
        }
        return Ok(());
    }
    if survey_only {
        survey(&folders);
        return Ok(());
    }
    stacks(&out.expect("--stacks <out> or --survey"), &folders)
}
