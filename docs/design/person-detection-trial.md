# Person detection: the trial

**Status:** a trial, run 2026-08-29 by the persontrial session. **JW adopted
its recommendation the same day**: RT-DETRv2 + YuNet on the CPU now run inside
the analysis decode (@crates/library/src/subjects.rs, rubrics in
`crates/library/src/rubric/{subject,face}.rs`; numbers, costs and the
thresholds chosen in @docs/old/decisions-2026-10.md, "2026-08-29 - people and
faces in analysis"). The sections below are the trial as it was run. JW wants person detection (more than a dappled-light
measure, TODO #80 / #135); before building on it, this checks whether
off-the-shelf models find his subject in his real photos, and how fast they
run on this machine (RTX 2060, 6 cores / 12 threads, Windows 11).

The **recommendation at the end is an AI recommendation for JW to rule on**
(also in @docs/old/decisions-2026-10.md).

## What was built

- `crates/vision` (new; at the time of the trial not a dependency of the app
  and outside `default-members`; it is now a dependency of `storylight-library`
  and in the default build).
  - `provider.rs`: every model is opened through ONNX Runtime (the `ort`
    crate, 2.0.0-rc.13, ONNX Runtime 1.28 prebuilt by pyke, statically
    linked). The execution provider is chosen when the session is created:
    DirectML if it registers and the model builds for it, else the CPU, with
    the reason kept. Nothing else in the crate names a GPU API, so another
    vendor, a new card, or Windows ML later changes this file only.
    `STORYLIGHT_VISION_PROVIDER=cpu` forces the CPU. Options: pin a DirectML
    adapter, fix a model's dynamic dimensions, and `strict_gpu` (refuse a GPU
    session that would put any node on the CPU).
  - `yunet.rs`, `rtdetr.rs`, `yolo.rs`: each detector's preprocessing
    (letterbox / stretch, channel order, scaling) and output decoding (YuNet's
    per-stride grids, RT-DETR's sigmoid queries, YOLO's channel-major
    anchors), NMS where the model needs it (`geom.rs`). YuNet also has a tiled
    mode (below).
- `crates/vision/examples/person_trial.rs`: decodes each listed frame's
  embedded preview once, through `storylight_ingest::preview_rgba8` (the
  decode the Develop view uses; it carries the `looks_like_raw` + `catch_unwind`
  poison-file guards, and returns the preview upright, capped at 2048 px), runs
  every detector on DirectML and on the CPU, and writes annotated frames,
  contact sheets, `results.csv`, `detections.csv` and `summary.txt`.
  The frame list is `crates/vision/examples/person_trial.list`.
- Models: `crates/vision/MODELS.md` (URL, size, sha256, licence) and
  `crates/vision/fetch-models.ps1` (downloads into the gitignored `models/`,
  checking each hash). No model file is in git. The output folder
  `trial-out/` is gitignored too.

## The models

| Detector | File | Size | Licence | Source |
|---|---|---|---|---|
| YuNet (faces + 5 landmarks) | `face_detection_yunet_2023mar.onnx` | 232,589 B | MIT | huggingface.co/opencv/face_detection_yunet (OpenCV zoo) |
| RT-DETRv2 r18vd (COCO, `person` used) | `onnx/model.onnx`, saved as `rtdetr_v2_r18vd.onnx` | 81,057,510 B | Apache-2.0 | huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX (conversion of the authors' weights; the authors publish `.pth` only) |
| YOLO11n (COCO, `person` used) | `yolo11n.onnx` | 10,930,182 B | AGPL-3.0 | github.com/ultralytics/assets release v8.3.0 (official asset, not a local export) |

sha256 and full URLs: `crates/vision/MODELS.md`. Inputs as the files define
them: YuNet is **fixed at 640 x 640**; RT-DETR and YOLO have dynamic
batch/height/width (run at 640 x 640, fixed with dimension overrides).

Thresholds used: YuNet 0.6, RT-DETR 0.4, YOLO 0.25 (YOLO's own default; the
RT-DETR one is a little under Hugging Face's 0.5 so near misses show).

**Tiled YuNet.** Because the YuNet file is fixed at 640, a face that is small
in the frame gets only a few pixels. `yunet_t1280` / `yunet_t1920` run the
whole frame once, then scale the frame to a 1280 / 1920 px long side, cut it
into overlapping 640 tiles (6 / 12 tiles), run each, and merge by NMS.

## The test set

55 frames, chosen by JW's brief: Witchy Photo Shoot with Jo, 30 frames in four
groups (hat brim / sunbeam 5, cauldron-forest with the subject small 8,
profile / turned away / hair over face 5, white dress 12); 10 each from
Gertrude Award Ceremony (indoor, several people) and Asheville Oak Chorus
Concert (crowd, stage), every Nth file; 5 from Roadside Flowers (no people),
every Nth file. All CR3; all 55 decoded.

Annotated frames and contact sheets (not in git):
`%USERPROFILE%\storylight\trial-out\person\` (the main checkout; copied there from the trial worktree, which is removed) (`sheet_01.jpg` ..
`sheet_05.jpg`, `frames\<group>_<file>.jpg`). Colours: YuNet faces yellow with
the five landmark dots, faces only the tiled run found orange, RT-DETR persons
cyan, YOLO persons magenta, each labelled with its confidence. The sheets are
in list order: sheet 1 is hat brim + small, 2 is small/profile/white dress,
3 is white dress + Gertrude, 4 is Gertrude + Oak Chorus, 5 is Oak Chorus +
flowers.

## Results, by my inspection of the annotated frames

"Found" means a box on Em (the subject) at the threshold above. Two
profile frames show no face at all (`_T1A0121`, back to camera under the hat;
`_T1A0151`, face hidden behind the hat brim), so faces are scored out of 28
frames with a visible face, people out of 30.

| Group | YuNet 640 (faces) | YuNet tiled 1280 | RT-DETR 640 (person) | YOLO11n 640 (person) |
|---|---|---|---|---|
| Hat brim / sunbeam (5) | **5/5**, faces in the brim's shadow at 0.86-0.91 | 5/5, +1 false face (a hand) | **5/5** | 5/5 (+1 duplicate box on her, 0.41) |
| Cauldron, subject small (8) | 5/8 | **7/8** (adds `_T1A0421` head bowed over the cauldron, `_T1A9853` three-quarter profile) | **7/8** | 6/8 |
| Profile / turned away (5; 3 faces visible) | 3/3 | 3/3, +2 false faces (hands) | **5/5** (`_T1A0121` at 0.52, back turned) | 5/5 (`_T1A0121` at 0.34) |
| White dress (12) | 11/12 (misses `_T1A9133`, face tilted up into the sun) | **12/12**, +3 false faces (hands, flowers) | **12/12** (0.82-0.97) | **12/12** |
| **Subject total** | **24/28 faces** | **27/28 faces** | **29/30** | **28/30** |

Misses and mistakes in the Witchy frames, named:

- `_T1A0241` (looking up, face in profile, hair dominant): every YuNet run
  missed her face and put a 0.72 "face" on her hand on the cauldron rim. The
  only face false positive at 640 in the whole subject set. RT-DETR 0.94 and
  YOLO 0.86 found her.
- `_T1A9823` (the smallest subject, about 8% of the frame height, half behind
  the cauldron): **both person detectors missed her**; RT-DETR's only box
  (0.43) is on the stirring stick. YuNet found her face at 640 (0.80).
- `_T1A0031` (crouched behind the cauldron): YOLO missed; RT-DETR 0.78.
- `_T1A9853`: YuNet 640 missed the three-quarter face; the tiled run found it
  (0.83). RT-DETR and YOLO found her at only 0.49 / 0.44.
- RT-DETR sometimes adds a second, larger box around her plus a prop
  (`_T1A0061` 0.63 including the cauldron; `_T1A0121` 0.44). A box on her, so
  not counted as a miss, but a feature using the box would want the best one.

**Tiled YuNet trade-off.** Faces it alone found in the 30 Witchy frames: at
1280, 3 real (`_T1A0421` 0.81, `_T1A9853` 0.83, `_T1A9133` 0.67) and 7 false
(hands, a tree corner, flowers; 0.61-0.78). At 1920, more false ones,
including clusters of 1%-of-frame "faces" in her lace and the leaf litter
(`_T1A0631` alone has 7). Requiring 0.8 for a tiled-only face would keep the
two real ones at 0.81/0.83 and drop every false one seen here at 1280. One
shoot, so that number is a hint, not a setting.

**Groups (Gertrude, Oak Chorus).** All four found people in every frame (YuNet
640 in 18 of 20; it found no face in `_T1A3156`, all backs of heads, and
`_T1A7563`, a back and blurred profiles). I did not count every person by
hand. What the sheets show: RT-DETR gives the most boxes (123 and 128 over the
10 frames each), including partly-hidden people at the back, with some
duplicates on overlapping people; YOLO is sparser (75 / 64) and misses more of
the back rows; tiled YuNet adds the far audience's small faces
(`_T1A8032` 4 -> 23 at 1280, `_T1A7764` 17 -> 23), plus a few false ones on
bokeh and hands. One YuNet 640 box in `_T1A3100` sits on the back of a
turned-away head (hair), not a face.

**False positives on the flower frames: none.** 0 boxes from every detector,
including both tiled YuNet runs, on all 5.

**DirectML vs CPU agreement:** every detector gave the same number of
detections on both providers on all 55 frames.

## Timings

All per frame, warm (two warm-up runs first), milliseconds. "Run" is the model
call alone; "total" adds preprocessing (resizing the 2048 px preview and
packing the tensor) and decoding the outputs. Release build, the app closed,
JW's machine otherwise in normal use.

**In the per-frame loop** (each model runs after ~0.4-0.7 s of CPU decoding,
like a real pass over a collection), median of 55 frames:

| Detector | DirectML run | CPU run | DirectML total | CPU total |
|---|---|---|---|---|
| YuNet 640 | 2.8 | 5.7 | 32.7 | 35.1 |
| YuNet tiled 1280 (7 runs) | 18.3 | 33.2 | 165 | 181 |
| YuNet tiled 1920 (13 runs) | 95 | 59 | 337 | 360 |
| RT-DETR 640 | 160 | 137 | 188 | 182 |
| YOLO11n 640 | 88 (partly on CPU, below) | 25 | 116 | 54 |

**Back-to-back** (30 rounds of all the detectors on one frame, interleaved, so the GPU stays clocked
up), median:

| Detector | DirectML run | CPU run |
|---|---|---|
| YuNet 640 | 2.5 | 5.4 |
| YuNet tiled 1280 | 16.2 | 33.6 |
| RT-DETR 640 | 84 | 140 |
| YOLO11n 640 | 86 | 25 |

| Other | Time |
|---|---|
| Preview decode (`preview_rgba8`, CPU, embedded JPEG to 2048 px) | median 438 ms (p90 646) |
| Session creation, DirectML | YuNet 464-484 ms (2.6 s on the very first run of the day), RT-DETR 503-648 ms, YOLO 124-144 ms |
| Session creation, CPU | YuNet 8-9 ms, RT-DETR 291-355 ms, YOLO 52-76 ms |
| CPU threads | ONNX Runtime's default (one per physical core, 6) |

What the numbers say, with the mechanism where it was found:

- **YOLO11n on DirectML is slow because part of its graph runs on the CPU.**
  With `strict_gpu` on, ONNX Runtime refuses the DirectML session: *"This
  session contains graph nodes that are assigned to the default CPU EP"*.
  So each run crosses between GPU and CPU. RT-DETR and YuNet build fully on
  DirectML. Which YOLO nodes are on the CPU was not checked.
- **RT-DETR on DirectML** is 84 ms back-to-back but 160 ms in the frame loop:
  the likely reason (not proven) is that the GPU drops to idle clocks between
  frames while the CPU decodes (`nvidia-smi` showed 300 MHz, P8, at rest) and
  pays to wake up. In the loop it is no faster than the CPU.
- **Fixing the dynamic dimensions helped YOLO only.** In a first run without
  the overrides, DirectML YOLO took 124 ms in the loop (88 after). RT-DETR
  took 91 ms in that first run and 160 ms after, which I can't explain from
  one run each; its back-to-back figure (84 ms) was only measured after. CPU
  numbers didn't move. Treat the DirectML loop numbers as noisy.
- **Preprocessing costs more than YuNet itself**: ~25-30 ms per detector to
  resize the 2048 px preview (image crate, Triangle filter), done separately
  for each detector. One shared downscale would cut it.
- **The decode dominates everything**: ~440 ms per frame vs ~180 ms for
  RT-DETR + YuNet on the CPU. Folding detection into the existing analysis
  decode (`analysis::measure`, CONTRIBUTING 6a "decode once") is where it
  belongs; a separate pass would decode every frame again.

## ort and Windows ML

DirectML is in sustained engineering (no new features); Windows ML is the
successor and uses the same ONNX Runtime API. What `ort` 2.0.0-rc.13 offers
today (read from its source; **nothing below was built or run**):

- No Windows ML backend or feature as such. Its prebuilt Windows binaries
  (ONNX Runtime 1.28, downloaded from `cdn.pyke.io` at build time) include
  DirectML; there is no "CPU-only" Windows build in its list.
- It does wrap the ONNX Runtime 1.22+ calls Windows ML is built on:
  `Environment::devices()` (hardware/EP discovery; on this machine it lists
  `CPUExecutionProvider: Intel CPU` and `DmlExecutionProvider: NVIDIA GPU`),
  `SessionBuilder::with_auto_device(policy)` (ONNX Runtime picks the EP),
  `with_devices`, and `Environment::register_ep_library(name, path)`, which
  loads an execution-provider DLL at run time, the mechanism Windows ML uses
  to deliver vendor EPs.
- With the `load-dynamic` feature, `ort::init_from(path)` loads an
  `onnxruntime.dll` chosen at run time, e.g. the one the Windows App SDK ships
  for Windows ML, instead of the static one. Whether `ort`'s API level and
  that DLL's version line up was not checked.

So moving to Windows ML later looks like a change inside `provider.rs` (load
the system ONNX Runtime, register its EPs, or use auto device selection),
with the model code unchanged. Unverified.

## Build cost

- Cold `cargo test -j 2 -p storylight-vision` in a fresh worktree: **9 min
  24 s**, including the one-time ONNX Runtime download (31 MB, cached in
  `%LOCALAPPDATA%\ort.pyke.io`, 343 MB unpacked). Release build of the
  example after that: 4 min 29 s. The example exe is 26.9 MB (ONNX Runtime is
  linked statically; no DLL is copied next to it).
- `Cargo.lock` gains ~25 packages (ort, ort-sys, ureq, native-tls/openssl
  family, ...); no existing package's version changed. (At the time of the trial
  they only built for `-p storylight-vision`, because the crate was outside
  `default-members` and nothing depended on it; today it is in the default build,
  see "What was built".)

## Tests

`cargo test -j 2 -p storylight-vision`: 17 pass, on the CPU without models or
a GPU (they build their own one-node ONNX model in memory). Each was seen
failing first by breaking the code on purpose: reversing NMS's sort, reading
YOLO's output row-major, swapping YuNet's row/column, dropping RT-DETR's
sigmoid, removing the CPU from the provider plan, dropping the last tile;
7 tests went red, each the one for the broken piece.
`unusable_directml_falls_back_to_cpu` opens a model on a DirectML adapter
that doesn't exist and checks it lands on the CPU with the reason; on a
machine whose ONNX Runtime has no DirectML it checks the CPU-only plan instead
and says so.

## Recommendation (AI recommendation, for JW to rule on)

1. **People: RT-DETRv2 r18 at 640, on the CPU.** It found Em in 29 of 30
   Witchy frames, including the turned-away and small ones YOLO missed,
   reported no person on the flowers, and is Apache-2.0. ~140 ms run on the
   CPU, about a third of the preview decode it would ride along with.
2. **Faces: YuNet at 640, on the CPU,** for "where is the face / the eyes"
   (the five landmarks give eye positions for the eyes-open and
   subject-sharpness work). 24 of 28 visible faces, faces under the hat brim
   included, 5-6 ms. Add the **tiled 1280 pass only for frames where RT-DETR
   finds a person but YuNet 640 finds no face**, and keep a tiled-only face
   only at >= 0.8. That would have recovered 2 of the 4 missed faces here with
   no false ones; it costs ~150 ms on those frames only.
3. **Not YOLO11n as the main detector**: fastest on the CPU (25 ms), but it
   missed 2 subject frames RT-DETR found, finds fewer people in crowds, runs
   partly on the CPU under DirectML, and is AGPL-3.0. GPLv3 section 13 lets
   Storylight combine with it, but that ties the app's licence choices to
   Ultralytics' terms for no gain shown here.
4. **CPU, not GPU, by default.** In a real pass (decode, then detect, frame
   after frame) DirectML was no faster for RT-DETR, slower for YOLO, and saves
   ~3 ms on YuNet, while it competes with the Develop view for the GPU and
   costs ~0.5 s per session to start. Keep the DirectML path (it is one
   setting in `provider.rs`) for a later batch mode that keeps the GPU busy,
   where RT-DETR ran 84 vs 140 ms.
5. **Run it inside the existing analysis decode**, on one shared downscale
   for both models, not as a new pass.

What would change this: a second shoot where YuNet or RT-DETR does worse than
here; JW preferring speed over recall (then YOLO11n on the CPU); or a feature
that needs exact person outlines (then a segmentation model, not tried).

## Not verified

- Hit rates are my reading of the annotated images on one shoot of one person
  (30 frames), plus 25 other frames. Crowd counts were not checked person by
  person.
- Nothing ran inside the app. No feature uses this yet.
- Timings are from one machine, one run, with JW's other programs open; the
  GPU wake-up cost depends on the driver's power settings.
- Which YOLO nodes fall back to the CPU under DirectML; whether DirectML
  RT-DETR improves with fp16 or a static-shape export.
- Anything about Windows ML beyond reading `ort`'s source.
- The tiled 0.8 rule is fitted to the frames it is judged on.
