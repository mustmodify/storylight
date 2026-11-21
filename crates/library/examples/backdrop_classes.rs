//! #908 calibration (research, not shipped): for each photo named on the command line, which ADE20K classes cover what is NOT the subject?
//! Prints one TSV row a photo: name, the share of the frame outside the subject (and its margin), the share of that area that wall + floor cover (the
//! current BACKDROP_CLASSES), and the top classes of that area. Read-only: it decodes the photos' embedded previews and writes nothing.
//! Usage: cargo run -p storylight-library --example backdrop_classes -- <photo> <photo> ...

use storylight_library::ai_mask;
use storylight_vision::ade20k::CLASSES;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `@list.txt`: the photos, one a line
    if let Some(list) = args.first().and_then(|a| a.strip_prefix('@')).map(str::to_string) {
        args = std::fs::read_to_string(&list).expect("the list").lines().map(|l| l.trim().trim_start_matches('\u{feff}').to_string()).filter(|l| !l.is_empty()).collect();
    }
    println!("photo\toutside_share\twall_floor_of_outside\ttop_classes_outside(class:share of outside)");
    for path in &args {
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let row = (|| -> Result<String, String> {
            let picture = ai_mask::picture(path)?;
            // a small copy to look at, outside the repo
            if let Ok(dir) = std::env::var("VIZ_DIR") {
                let small = image::imageops::resize(&picture, 480, 480 * picture.height() / picture.width().max(1), image::imageops::FilterType::Triangle);
                let _ = std::fs::create_dir_all(&dir);
                let _ = small.save(std::path::Path::new(&dir).join(format!("{}.jpg", name.trim_end_matches(".CR3"))));
            }
            let (labels, lw, lh) = ai_mask::class_labels_of(&picture)?;
            let subject = ai_mask::make(path, "subject")?;
            // the subject grown the way the backdrop mask grows it (via the same function on an all-region mask), so "outside" is what the mask could take
            let region = vec![255u8; (subject.w * subject.h) as usize];
            let (outside_alpha, _) = ai_mask::backdrop_alpha(&region, &subject.alpha, subject.w as usize, subject.h as usize);
            let (w, h) = (subject.w as usize, subject.h as usize);
            let mut counts = vec![0f64; CLASSES.len()];
            let mut total = 0f64;
            for y in 0..h {
                for x in 0..w {
                    let a = outside_alpha[y * w + x] as f64 / 255.0;
                    if a <= 0.0 {
                        continue;
                    }
                    let c = labels[(y * lh / h).min(lh - 1) * lw + (x * lw / w).min(lw - 1)] as usize;
                    counts[c.min(CLASSES.len() - 1)] += a;
                    total += a;
                }
            }
            if let Ok(dir) = std::env::var("VIZ_DIR") {
                // the labels over the picture: wall blue, floor green, bed red, table yellow, ceiling cyan, other classes grey, the subject and its margin black
                let small = image::imageops::resize(&picture, w as u32, h as u32, image::imageops::FilterType::Triangle);
                let mut out = image::RgbImage::new(w as u32, h as u32);
                for y in 0..h {
                    for x in 0..w {
                        let c = labels[(y * lh / h).min(lh - 1) * lw + (x * lw / w).min(lw - 1)] as usize;
                        let tint = match CLASSES[c.min(CLASSES.len() - 1)] {
                            "wall" => [0u8, 80, 255],
                            "floor" => [0, 220, 60],
                            "bed" => [255, 40, 40],
                            "table" => [255, 220, 0],
                            "ceiling" => [0, 220, 220],
                            _ => [150, 150, 150],
                        };
                        let p = small.get_pixel(x as u32, y as u32).0;
                        let a = outside_alpha[y * w + x] as f32 / 255.0;
                        let mix = |t: u8, p: u8| (0.5 * t as f32 + 0.5 * p as f32) * a;
                        out.put_pixel(x as u32, y as u32, image::Rgb([mix(tint[0], p[0]) as u8, mix(tint[1], p[1]) as u8, mix(tint[2], p[2]) as u8]));
                    }
                }
                let small = image::imageops::resize(&out, 480, 480 * h as u32 / (w as u32).max(1), image::imageops::FilterType::Triangle);
                let _ = small.save(std::path::Path::new(&dir).join(format!("{}_lab.jpg", name.trim_end_matches(".CR3"))));
            }
            // the share of the whole frame the backdrop classes cover (what the 2 % rule reads), before the subject is taken out
            let region_share = labels.iter().filter(|&&c| ai_mask::BACKDROP_CLASSES.contains(&(c as usize))).count() as f64 / labels.len().max(1) as f64;
            let frame = (w * h) as f64;
            let wf = ai_mask::BACKDROP_CLASSES.iter().map(|&c| counts[c]).sum::<f64>() / total.max(1.0);
            let mut order: Vec<usize> = (0..CLASSES.len()).filter(|&c| counts[c] > 0.0).collect();
            order.sort_by(|&a, &b| counts[b].total_cmp(&counts[a]));
            let top: Vec<String> = order.iter().take(6).map(|&c| format!("{}:{:.2}", CLASSES[c], counts[c] / total.max(1.0))).collect();
            Ok(format!("{name}\t{:.2}\t{:.3}\tregion={:.3} mask={:.3}\t{}", total / frame, wf, region_share, total / frame * wf, top.join(" ")))
        })();
        match row {
            Ok(r) => println!("{r}"),
            Err(e) => println!("{name}\tERROR\t\t{e}"),
        }
    }
}
