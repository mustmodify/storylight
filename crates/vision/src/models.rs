//! The models Storylight can run, and how a fresh install gets them (#151 E1): what each is, how big, where it
//! comes from and the sha256 it must have, and a download that checks it.
//!
//! None of the files are in git or in the installer; `fetch-models.ps1` fills a development checkout, and this
//! fills a user's own models folder. The sizes and hashes are the ones MODELS.md lists: a file is only kept
//! when its size and its sha256 are exactly those, so a half-finished or swapped download never runs.
//!
//! A model whose files have no `url` is not downloaded: the segmentation model ("regions") is bundled with the app
//! (app/src-tauri/build.rs copies it next to the exe after checking the hashes below), because it is small, its licence
//! allows it, and the Sky and plants masks should not wait on a download. It is listed so the models list can say it is
//! there, and so a missing one is reported.

use std::io::{Read, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};

/// One file of a model.
#[derive(Debug, Clone, Copy)]
pub struct File {
    pub name: &'static str,
    /// Where it is fetched from; `None` until a published copy exists.
    pub url: Option<&'static str>,
    pub bytes: u64,
    pub sha256: &'static str,
}

/// A file made on this machine from a downloaded one, after the download (#913: LaMa, rewritten for DirectML). Its size and
/// sha256 are pinned as well, so a rewrite that came out differently is never kept; the source is only ever Carve's own file.
#[derive(Debug, Clone, Copy)]
pub struct Derived {
    pub name: &'static str,
    /// The name of the downloaded file it is made from.
    pub from: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub make: fn(&Path, &Path) -> Result<()>,
}

/// A model, as the user knows it: what it is for, and the files it takes.
#[derive(Debug, Clone, Copy)]
pub struct Model {
    pub id: &'static str,
    pub what: &'static str,
    pub files: &'static [File],
    /// Files made from `files` once they are in place; empty for every model but one.
    pub derived: &'static [Derived],
}

impl Model {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    /// Can every file be fetched?
    pub fn downloadable(&self) -> bool {
        self.files.iter().all(|f| f.url.is_some())
    }

    /// Are all the files in `dir`, each with the exact size? (The hash is checked when it is fetched; hashing
    /// a gigabyte on every look would make the list slow.)
    pub fn present(&self, dir: &Path) -> bool {
        self.files.iter().all(|f| file_present(dir, f)) && self.derived.iter().all(|d| derived_present(dir, d))
    }

    /// The disk the model needs when installed: the download and what is made from it.
    pub fn disk_bytes(&self) -> u64 {
        self.total_bytes() + self.derived.iter().map(|d| d.bytes).sum::<u64>()
    }
}

fn derived_present(dir: &Path, d: &Derived) -> bool {
    std::fs::metadata(dir.join(d.name)).is_ok_and(|m| m.is_file() && m.len() == d.bytes)
}

fn file_present(dir: &Path, f: &File) -> bool {
    std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.is_file() && m.len() == f.bytes)
}

/// Every model the app knows.
pub const MODELS: &[Model] = &[
    Model {
        id: "face",
        what: "Faces: finds faces in a photo (culling, the eyes-open check).",
        files: &[File {
            name: "face_detection_yunet_2023mar.onnx",
            url: Some("https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx"),
            bytes: 232_589,
            sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
        }],
        derived: &[],
    },
    Model {
        id: "person",
        what: "People and objects: finds people and everyday objects in a photo (subject tags).",
        files: &[
            File {
                name: "rtdetr_v2_r18vd.onnx",
                url: Some("https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/onnx/model.onnx"),
                bytes: 81_057_510,
                sha256: "583a236ac21c95a7fd94f284fc21485e42355bfef82c27011ba78fbc09ee87e2",
            },
            File {
                name: "rtdetr_v2_r18vd.preprocessor_config.json",
                url: Some("https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/preprocessor_config.json"),
                bytes: 444,
                sha256: "cd38cd59999e7a95d68e487fbe5132df3d4e5c32a0836add57e6126ba0c4eaf1",
            },
            File {
                name: "rtdetr_v2_r18vd.config.json",
                url: Some("https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/config.json"),
                bytes: 5_731,
                sha256: "2146837ddc24e4ab5e7c39d96ffe986d1d9048fdd4d02b37a0af5b59b17821c1",
            },
        ],
        derived: &[],
    },
    Model {
        id: "regions",
        what: "Sky, plants, water, ground, buildings and people: the AI masks that select by what is in the photo.",
        files: &[
            File {
                name: "efficientvit_seg_b1_ade20k_512x768.onnx",
                url: None,
                bytes: 19_312_501,
                sha256: "55e80a37036985a8573e6909a6f25c04028934fba8b764134a3d8ebd7e838030",
            },
            File {
                name: "efficientvit_seg_b1_ade20k_768x512.onnx",
                url: None,
                bytes: 19_312_501,
                sha256: "f55ad3f8de6ab359111448fca0cb669147f60cac44c1ade28f1064003f81bb9d",
            },
        ],
        derived: &[],
    },
    Model {
        id: "subject",
        what: "Subject: the AI mask of the main thing in the photo (the slower, finer model).",
        files: &[File {
            name: "birefnet_lite.onnx",
            url: Some("https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/main/onnx/model.onnx"),
            bytes: 224_005_088,
            sha256: "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333",
        }],
        derived: &[],
    },
    // CLIP ViT-B/32, int8 (#790; MODELS.md "Describe the photo"): the image side makes each photo's stored embedding (the scene tags),
    // the text side and the tokenizer turn any words into the same space (the editable tag words and the search by words).
    Model {
        id: "describe",
        what: "Words: tags like waterfall, sunset, outdoor and studio, and search by any words.",
        files: &[
            File {
                name: "clip_b32_vision_int8.onnx",
                url: Some("https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/onnx/vision_model_int8.onnx"),
                bytes: 88_648_877,
                sha256: "0ab0c1b3ace708e539633af1744d5a95247fe4e14d3e08ff197ef82a6cb9bd93",
            },
            File {
                name: "clip_b32_text_int8.onnx",
                url: Some("https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/onnx/text_model_int8.onnx"),
                bytes: 64_070_791,
                sha256: "18845f2ccc35223bb7fec403383a131154b11ac0918df25cf51986df5efd3a21",
            },
            File {
                name: "clip_b32_tokenizer.json",
                url: Some("https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/tokenizer.json"),
                bytes: 2_224_119,
                sha256: "f7f3b7af117d467b58374797691a6438d3e6b9e9cef800dfd5dced7f697a90cd",
            },
        ],
        derived: &[],
    },
    // LaMa big-lama, the removal model (#913; MODELS.md "Remove"). Carve's file is downloaded as it is, then rewritten here
    // for DirectML (onnx_rewrite.rs); both files' sizes and sha256 are pinned, and we never host a modified copy.
    Model {
        id: "remove",
        what: "Remove: paints out a spot, a wire or a stray mark, filling it from what is round it.",
        files: &[File {
            name: "lama_fp32.onnx",
            url: Some("https://huggingface.co/Carve/LaMa-ONNX/resolve/main/lama_fp32.onnx"),
            bytes: 208_044_816,
            sha256: "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6",
        }],
        derived: &[Derived { name: "lama_dml.onnx", from: "lama_fp32.onnx", bytes: 208_192_368,
            sha256: "a8c2dacd7002f29fba85bd03940d2d33edb699d9c431a96f47ec26af9c10805b",
            make: make_lama_dml }],
    },
    // SCUNet, Trained denoise (#933; MODELS.md "Trained denoise"). Made by us from the authors' Apache-2.0 weights (our own ONNX export, then
    // the DirectML fixes) and hosted as a release file of our own public repo (JW's yes, questions 217 and 257): the URL is live and
    // the file there is checked against the sha256 below.
    Model {
        id: "denoise",
        what: "Trained denoise: cleans the noise of a raw photo with a trained model (SCUNet, Kai Zhang et al.).",
        files: &[File {
            name: "scunet_dml_fp16.onnx",
            url: Some("https://github.com/mustmodify/storylight-models/releases/download/models-v1/scunet_dml_fp16.onnx"),
            bytes: 59_267_855,
            sha256: "dc7553bb49965ac8918ff1b1950619633e386122c645d39105f375363ce7f687",
        }],
        derived: &[],
    },
];

/// The two eye models are exported locally (`export-face-mesh.py`), so they are not downloads and not in
/// [`MODELS`]; their hashes are the ones in MODELS.md.
const LOCAL_EXPORTS: &[(&str, &str)] = &[
    ("facemesh_v2.onnx", "8588aa2d432edbc171e8fcdb53d89282bdb63289ce915a2f4d2ed49f97a4b15f"),
    ("blendshapes_v2.onnx", "bdd004c0a947fe7a868def3f0c64149fe04a899c75da880624e84293c6581078"),
];

/// The sha256 the model file called `name` must have wherever it is found (#371), or `None` for a file the app
/// does not know. MODELS.md lists the same values.
pub fn known_sha256(name: &str) -> Option<&'static str> {
    MODELS
        .iter()
        .flat_map(|m| m.files)
        .find(|f| f.name == name)
        .map(|f| f.sha256)
        .or_else(|| LOCAL_EXPORTS.iter().find(|(n, _)| *n == name).map(|(_, h)| *h))
}

pub fn find(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

/// A download the caller stopped (its progress callback answered `false`).
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Fetch every file of `m` that `dir` does not already hold, checking each one's size and sha256 before it
/// is put in place. `progress(done, total)` is told the bytes of the whole model so far; answering `false`
/// stops the download ([`Cancelled`]). A file already there with the right size is left alone.
pub fn download(m: &Model, dir: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<()> {
    if let Some(f) = m.files.iter().find(|f| f.url.is_none()) {
        bail!("{} is bundled with the app, not downloaded ({} comes with the program; see crates/vision/MODELS.md)", m.id, f.name);
    }
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let total = m.total_bytes();
    let mut before = 0u64;
    for f in m.files {
        if file_present(dir, f) {
            before += f.bytes;
            if !progress(before, total) {
                return Err(Cancelled.into());
            }
            continue;
        }
        let url = f.url.expect("checked above");
        fetch_to(url, &dir.join(f.name), f.bytes, f.sha256, &mut |got| progress(before + got, total))?;
        before += f.bytes;
    }
    make_derived(m, dir)
}

fn make_lama_dml(from: &Path, to: &Path) -> Result<()> {
    crate::onnx_rewrite::rewrite_lama_for_directml(from, to).map(|_| ())
}

/// Make each derived file of `m` that `dir` does not hold, from the downloaded file it names, and keep it only when its size and
/// sha256 are the pinned ones. Nothing is left behind on a failure.
pub fn make_derived(m: &Model, dir: &Path) -> Result<()> {
    for d in m.derived {
        if derived_present(dir, d) {
            continue;
        }
        let dest = dir.join(d.name);
        (d.make)(&dir.join(d.from), &dest).with_context(|| format!("making {} from {}", d.name, d.from))?;
        let ok = (|| -> Result<()> {
            let mut f = std::fs::File::open(&dest)?;
            let mut hash = Sha256::new();
            let n = std::io::copy(&mut f, &mut hash)?;
            let sum = hex(&hash.finalize());
            if n != d.bytes || sum != d.sha256 {
                bail!("{} came out {n} bytes with sha256 {sum}, expected {} bytes and {}; it was not kept", d.name, d.bytes, d.sha256);
            }
            Ok(())
        })();
        if let Err(e) = ok {
            let _ = std::fs::remove_file(&dest);
            return Err(e);
        }
    }
    Ok(())
}

/// GET `url` into `dest`: written beside it as `<dest>.part`, hashed on the way, and renamed into place only when it
/// is exactly `bytes` long with sha256 `sha256`. Nothing is left behind on any failure.
pub fn fetch_to(url: &str, dest: &Path, bytes: u64, sha256: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let done = fetch_part(url, &part, bytes, sha256, progress).and_then(|()| std::fs::rename(&part, dest).with_context(|| format!("putting {} in place", dest.display())));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// The HTTP agent. ureq 3 does not take its TLS provider from the features built in: a default config says Rustls whatever was
/// compiled, and with only `native-tls` built the first https request PANICKED ("provider is Rustls but feature is not enabled"),
/// so every model download failed within milliseconds (#760). The provider this crate builds with (native-tls: Windows' own
/// certificate store) is named.
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::new_with_config(ureq::config::Config::builder().tls_config(tls).build())
}

fn fetch_part(url: &str, part: &Path, bytes: u64, sha256: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let mut resp = agent().get(url).call().map_err(|e| anyhow!("{url}: {e}"))?;
    let mut body = resp.body_mut().as_reader();
    let mut out = std::fs::File::create(part).with_context(|| format!("creating {}", part.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    loop {
        let n = body.read(&mut buf).map_err(|e| anyhow!("{url}: {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > bytes {
            bail!("{url}: more than the {bytes} bytes expected");
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        if !progress(got) {
            return Err(Cancelled.into());
        }
    }
    out.flush()?;
    drop(out);
    if got != bytes {
        bail!("{url}: {got} bytes arrived, {bytes} expected");
    }
    let sum = hex(&hash.finalize());
    if sum != sha256 {
        bail!("{url}: sha256 {sum}, expected {sha256}; the file was not kept");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::TcpListener;

    /// Serve `body` once on a local port, as a plain HTTP/1.1 reply; returns the URL.
    fn serve(body: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut req = [0u8; 2048];
                let _ = s.read(&mut req);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{port}/m.onnx")
    }

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sl-models-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sum(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[test]
    fn a_file_is_kept_only_with_its_size_and_sha256() {
        let d = dir("ok");
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let dest = d.join("m.onnx");
        let mut seen = Vec::new();
        fetch_to(&serve(body.clone()), &dest, body.len() as u64, &sum(&body), &mut |got| {
            seen.push(got);
            true
        })
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(*seen.last().unwrap(), body.len() as u64, "progress ends at the whole file");
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "and only goes up");
        assert!(!d.join("m.onnx.part").exists(), "no part file is left");

        // the wrong hash: refused, nothing left, and an existing file is not touched
        let other = d.join("n.onnx");
        let e = fetch_to(&serve(body.clone()), &other, body.len() as u64, &sum(b"something else"), &mut |_| true).unwrap_err();
        assert!(e.to_string().contains("sha256"), "{e}");
        assert!(!other.exists() && !d.join("n.onnx.part").exists());

        // the wrong size, either way
        let e = fetch_to(&serve(body.clone()), &other, body.len() as u64 + 1, &sum(&body), &mut |_| true).unwrap_err();
        assert!(e.to_string().contains("expected"), "{e}");
        let e = fetch_to(&serve(body.clone()), &other, 10, &sum(&body), &mut |_| true).unwrap_err();
        assert!(e.to_string().contains("more than"), "{e}");
        assert!(!other.exists() && !d.join("n.onnx.part").exists());
    }

    /// #760: every model URL is https, and ureq 3 takes its TLS provider from the config, not from the features built in: with
    /// only native-tls compiled the first https request PANICKED ("provider is Rustls but feature is not enabled"), so every
    /// download failed within milliseconds. The peer here accepts and closes, so the handshake cannot succeed: an error, never
    /// a panic. (The other tests serve plain http on 127.0.0.1 and never reached the check.)
    #[test]
    fn an_https_fetch_fails_with_an_error_not_a_panic() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((s, _)) = l.accept() {
                drop(s);
            }
        });
        let d = dir("https");
        let url = format!("https://127.0.0.1:{port}/m.onnx");
        let dest = d.join("m.onnx");
        let tried = std::panic::catch_unwind(|| fetch_to(&url, &dest, 10, "x", &mut |_| true));
        let outcome = tried.expect("an https request must not panic");
        assert!(outcome.is_err(), "no TLS server answered: an error");
        assert!(!dest.exists() && !d.join("m.onnx.part").exists());
    }

    #[test]
    fn a_download_can_be_stopped_and_leaves_nothing() {
        let d = dir("cancel");
        let body = vec![7u8; 1_000_000];
        let dest = d.join("m.onnx");
        let e = fetch_to(&serve(body.clone()), &dest, body.len() as u64, &sum(&body), &mut |got| got < 300_000).unwrap_err();
        assert!(e.is::<Cancelled>(), "{e}");
        assert!(!dest.exists() && !d.join("m.onnx.part").exists());
    }

    #[test]
    fn a_model_is_present_by_size_and_one_without_a_source_is_refused() {
        let d = dir("present");
        let seg = find("regions").unwrap();
        assert!(!seg.present(&d) && !seg.downloadable());
        let e = download(seg, &d, &mut |_, _| true).unwrap_err();
        assert!(e.to_string().contains("bundled"), "{e}");
        for f in seg.files {
            std::fs::write(d.join(f.name), vec![0u8; f.bytes as usize]).unwrap();
        }
        assert!(seg.present(&d), "by size: the hash is checked when it is fetched");
        std::fs::write(d.join(seg.files[0].name), b"short").unwrap();
        assert!(!seg.present(&d), "a file of the wrong size is not there");
        for m in MODELS {
            assert!(m.total_bytes() > 0 && m.files.iter().all(|f| f.sha256.len() == 64), "{}", m.id);
        }
    }

    /// #933: the Trained denoise model is one download whose size and sha256 are pinned, under the name the app looks for; a copy with
    /// any other fingerprint is refused and leaves nothing behind.
    #[test]
    fn the_trained_denoise_model_is_pinned_and_a_wrong_fingerprint_is_refused() {
        let m = find("denoise").expect("the denoise model");
        assert!(m.downloadable() && m.derived.is_empty());
        assert_eq!(m.files.len(), 1);
        let f = &m.files[0];
        assert_eq!(f.name, crate::scunet::FILE, "the name the app opens is the name the list downloads");
        assert_eq!((f.bytes, f.sha256), (59_267_855, "dc7553bb49965ac8918ff1b1950619633e386122c645d39105f375363ce7f687"));
        assert_eq!(known_sha256(f.name), Some(f.sha256), "wherever it is found, it must have this fingerprint");
        assert!(f.url.is_some_and(|u| u.starts_with("https://github.com/") && u.ends_with("/scunet_dml_fp16.onnx")));
        // the right size with a different fingerprint: refused, no file and no part file
        let d = dir("denoise_pin");
        let body = vec![7u8; 4096];
        let dest = d.join(f.name);
        let e = fetch_to(&serve(body.clone()), &dest, body.len() as u64, f.sha256, &mut |_| true).unwrap_err();
        assert!(e.to_string().contains("sha256"), "{e}");
        assert!(!dest.exists() && !d.join(format!("{}.part", f.name)).exists());
    }

    /// #790: the Words model is one downloadable model of three files (both towers and the tokenizer) with the sizes and hashes
    /// MODELS.md lists, under names the code looks for; its id is not another model's, and every file name is unique across models.
    #[test]
    fn the_words_model_is_one_download_of_both_towers_and_the_tokenizer() {
        let m = find("describe").expect("the describe model");
        assert!(m.downloadable());
        assert_eq!(m.total_bytes(), 88_648_877 + 64_070_791 + 2_224_119);
        let names: Vec<&str> = m.files.iter().map(|f| f.name).collect();
        assert_eq!(names, ["clip_b32_vision_int8.onnx", "clip_b32_text_int8.onnx", "clip_b32_tokenizer.json"]);
        assert_eq!(known_sha256("clip_b32_text_int8.onnx"), Some("18845f2ccc35223bb7fec403383a131154b11ac0918df25cf51986df5efd3a21"));
        assert!(m.files.iter().all(|f| f.url.is_some_and(|u| u.starts_with("https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main/"))));
        let mut all: Vec<&str> = MODELS.iter().flat_map(|m| m.files).map(|f| f.name).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n, "no file name is in two models");
        let mut ids: Vec<&str> = MODELS.iter().map(|m| m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), MODELS.len());
        // the names are the ones the image and text sides open
        assert_eq!(crate::clip::IMAGE_FILE, names[0]);
        assert_eq!(crate::clip_text::TEXT_FILE, names[1]);
        assert_eq!(crate::clip_text::TOKENIZER_FILE, names[2]);
    }

    #[test]
    fn download_skips_files_already_there_and_counts_them() {
        let d = dir("skip");
        // a one-file model whose file is already in place: no network is touched (the url is dead)
        const FILES: &[File] = &[File { name: "a.bin", url: Some("http://127.0.0.1:9/never"), bytes: 4, sha256: "x" }];
        let m = Model { id: "t", what: "t", files: FILES, derived: &[] };
        std::fs::write(d.join("a.bin"), b"abcd").unwrap();
        let mut last = (0, 0);
        download(&m, &d, &mut |done, total| {
            last = (done, total);
            true
        })
        .unwrap();
        assert_eq!(last, (4, 4));
    }
}
