# Models used by storylight-vision

None of these files are in git. `fetch-models.ps1` (next to this file)
downloads them into `models/` at the repo root (gitignored) and refuses any
file whose sha256 differs from the one below. Downloaded 2026-08-29 for the
person-detection trial (@docs/design/person-detection-trial.md).

**Where the app's models come from (JW, 2026-12-23).** The installer carries no model: the app downloads each one the
first time it is needed and checks its sha256. A model someone else already hosts is downloaded from its home (the
Hugging Face links below). A model only we have (our own conversion, such as SCUNet's DirectML file or the EfficientViT
region pair) is a release of our models repository, https://github.com/mustmodify/storylight-models, one release per
model (`models-v1` SCUNet, `regions-v1` EfficientViT-Seg B1), with its source, licence, conversion steps and sha256 in
that repository's README and NOTICE. A new file there is published on JW's yes, like any public post. Look there before
proposing a new place to host one. A file only ever gets a new release name, never a changed one, so old app versions
keep working.

**Which files the app uses.** By default `fetch-models.ps1` fetches only the analysis models the app reads, about 92 MB:
`face_detection_yunet_2023mar.onnx`, `rtdetr_v2_r18vd.onnx` with its two json files, and `face_landmarker.task` (the bundle
`export-face-mesh.py` turns into the two eye models). Everything else below is the TRIAL set (`yolo11n.onnx`, `birefnet_lite.onnx`,
`birefnet.onnx`, and the two `.pt` files, about 1.4 GB), fetched only with `-Trial`; the app downloads its own Subject mask model itself
(`storylight_vision::models`).

| File (as saved) | What | Source URL | Bytes | sha256 | Licence |
|---|---|---|---|---|---|
| `face_detection_yunet_2023mar.onnx` | YuNet face detector, fp32 | https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx | 232,589 | `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4` | MIT (OpenCV zoo; `LICENSE` in the same repo, copyright Shiqi Yu) |
| `rtdetr_v2_r18vd.onnx` | RT-DETRv2 r18vd, COCO 80 classes, fp32 | https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/onnx/model.onnx | 81,057,510 | `583a236ac21c95a7fd94f284fc21485e42355bfef82c27011ba78fbc09ee87e2` | Apache-2.0 (model card; converted from `PekingU/rtdetr_v2_r18vd`, the official RT-DETR authors' weights) |
| `rtdetr_v2_r18vd.preprocessor_config.json` | its preprocessing (640x640 stretch, 1/255, no normalising) | https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/preprocessor_config.json | 444 | `cd38cd59999e7a95d68e487fbe5132df3d4e5c32a0836add57e6126ba0c4eaf1` | Apache-2.0 |
| `rtdetr_v2_r18vd.config.json` | its config (class 0 = person) | https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/config.json | 5,731 | `2146837ddc24e4ab5e7c39d96ffe986d1d9048fdd4d02b37a0af5b59b17821c1` | Apache-2.0 |
| `yolo11n.onnx` | Ultralytics YOLO11n, COCO 80 classes, 640x640, fp32 | https://github.com/ultralytics/assets/releases/download/v8.3.0/yolo11n.onnx | 10,930,182 | `634279b40c07c6391472c51ad45b81ebc48706a9a1fe72dd3396322acd0c053b` | AGPL-3.0 (Ultralytics; official release asset, not a local export). Combinable with Storylight's GPL-3.0-or-later under GPLv3 section 13 |

Why these sources: the YuNet and YOLO files are their projects' own published
ONNX files. The RT-DETR authors publish PyTorch `.pth` weights only (their
release assets live in github.com/lyuwenyu/storage, tags v0.1/v0.2; no
`.onnx` there as of 2026-08-29), so the RT-DETR file is the onnx-community
conversion of the Hugging Face port of those weights.

## Masking trial (2026-08-29)

For @docs/design/masking-trial.md. Licences read from each source's own
LICENSE file or model card on 2026-08-29. Downloaded by `fetch-models.ps1`:

| File (as saved) | What | Source URL | Bytes | sha256 | Licence |
|---|---|---|---|---|---|
| `birefnet_lite.onnx` | BiRefNet_lite (Swin-T), foreground at 1024 x 1024, fp32 | https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/main/onnx/model.onnx (repo revision de15b22b) | 224,005,088 | `5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333` | MIT (model card; github.com/ZhengPeng7/BiRefNet `LICENSE`, MIT, copyright 2024 ZhengPeng; weights `ZhengPeng7/BiRefNet_lite`, MIT) |
| `birefnet.onnx` | BiRefNet (Swin-L), foreground at 1024 x 1024, fp32 | https://huggingface.co/onnx-community/BiRefNet-ONNX/resolve/main/onnx/model.onnx (revision 534d3c82) | 972,666,916 | `58f621f00f5d756097615970a88a791584600dcf7c45b18a0a6267535a1ebd3c` | MIT (as above; weights `ZhengPeng7/BiRefNet`, MIT) |
| `efficientvit_seg_b1_ade20k.pt` | EfficientViT-Seg B1, ADE20K-150, PyTorch weights | https://huggingface.co/han-cai/efficientvit-seg/resolve/main/efficientvit_seg_b1_ade20k.pt | 19,339,726 | `59cca6a7ff4d1a6494b7f12072c6a68fee40ef401e971f26af01a2e0f3c8f5e7` | Apache-2.0 (the author's model repo card; code github.com/mit-han-lab/efficientvit `LICENSE`, Apache-2.0) |
| `efficientvit_seg_l2_ade20k.pt` | EfficientViT-Seg L2, ADE20K-150, PyTorch weights | https://huggingface.co/han-cai/efficientvit-seg/resolve/main/efficientvit_seg_l2_ade20k.pt | 206,163,333 | `4f1e3606ae3b461de582a7183275854f1d839027e386046e9187d086ddc389b9` | Apache-2.0 (as above) |

**The EfficientViT-Seg B1 pair (`efficientvit_seg_b1_ade20k_512x768.onnx` and `_768x512.onnx`) is downloaded by the
app** (#1132), not installed with it: the first thing that needs it (Auto Texture, a region mask, Smooth backdrop)
fetches both from the `regions-v1` release of https://github.com/mustmodify/storylight-models (which carries the
Apache-2.0 text and attribution kept in `crates/vision/licenses/`) and checks each against the sha256 below. They were
made with `export-seg-models.py` from the pinned `.pt` (the re-export caveat below stands). The other models are the
opt-in download (`storylight_vision::models`).

Made locally by `export-seg-models.py` (next to this file), which converts
the PyTorch weights to ONNX and checks each file against PyTorch with ONNX
Runtime (max difference 1e-4 to 3e-4 for EfficientViT, 5e-6 for
Mask2Former). The Mask2Former weights come through `transformers` from
https://huggingface.co/facebook/mask2former-swin-large-ade-semantic
(revision aa25c924, `model.safetensors`, 866,052,064 bytes, sha256
`b143c144341c15b4f20165cc6d2c9305fb1b66792f68a6e0e06d2b20dc063b14`; licence
MIT: github.com/facebookresearch/Mask2Former `LICENSE`, copyright 2022 Meta;
the Hugging Face card says "other" and was written by Hugging Face, not the
authors). The hashes below are of this machine's exports; whether a re-export
is byte-identical was not checked, so `fetch-models.ps1` does not fetch these.

| File | What | Bytes | sha256 |
|---|---|---|---|
| `efficientvit_seg_b1_ade20k_512x768.onnx` / `_768x512.onnx` | B1, landscape / portrait input (h x w), logits at 1/8 | 19,312,501 each | `55e80a37036985a8573e6909a6f25c04028934fba8b764134a3d8ebd7e838030` / `f55ad3f8de6ab359111448fca0cb669147f60cac44c1ade28f1064003f81bb9d` |
| `efficientvit_seg_l2_ade20k_512x768.onnx` / `_768x512.onnx` | L2, same | 206,128,654 each | `b0dcdff291f4a87866ad09799a41e663a112994d70e187a5d5eb5a16a44ec51b` / `9b52a59527b313c06aeab3d429c5335b4aaa158079b0c05db5403250697358b5` |
| `mask2former_swin_large_ade_512x768.onnx` / `_768x512.onnx` | Mask2Former Swin-L ADE20K semantic, per-class probabilities at 1/4 | 913,196,807 each | `90d23fde821fbe0fa5226b43d9d0ca6f68e8a4d5bc324982e73a81a4ffca6cfb` / `407b65918f9c2fb6d2ca50de9344d01cbbe86a83e174f8d153f14c78162d865d` |

Excluded on licence: MaskFormer ADE20K exports (`onnx-community/maskformer-*-ade`;
github.com/facebookresearch/MaskFormer `LICENSE` is CC BY-NC 4.0), SegFormer
(NVIDIA's non-commercial licence), Sapiens (CC BY-NC 4.0).

## Eye state (2026-08-30)

For the eyes-open reading in the analysis (`storylight_library::subjects`,
@docs/design/eye-state-trial.md). Google publishes MediaPipe's face models
only as TFLite files inside the Face Landmarker bundle, so `fetch-models.ps1`
downloads the bundle and `export-face-mesh.py` (next to this file) converts
the two models the app uses to ONNX, checking each against TensorFlow Lite's
interpreter (on 40 real face crops the landmarks agree to 6e-4 px; the
blendshapes to 2e-6). Licences read from Google's model cards on 2026-08-30.

| File (as saved) | What | Source URL | Bytes | sha256 | Licence |
|---|---|---|---|---|---|
| `face_landmarker.task` | MediaPipe Face Landmarker bundle (zip: BlazeFace, Face Mesh V2, Blendshape V2), float16 | https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task | 3,758,596 | `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff` | Apache-2.0 (model cards: "Model Card MediaPipe Face Mesh V2", "Model Card Blendshape V2", storage.googleapis.com/mediapipe-assets). Training data is Google's own (smartphone captures; in-lab multi-view captures), no third-party dataset terms |

Made locally by `export-face-mesh.py` (tf2onnx 1.17.0, batch fixed to 1).
Whether a re-export is byte-identical was not checked, so `fetch-models.ps1`
does not fetch these; run the script after it.

| File | What | Bytes | sha256 |
|---|---|---|---|
| `facemesh_v2.onnx` | Face Mesh V2: [1, 256, 256, 3] RGB 0..1 face crop -> 478 landmarks (`Identity`), face logit (`Identity_1`) | 4,921,002 | `8588aa2d432edbc171e8fcdb53d89282bdb63289ce915a2f4d2ed49f97a4b15f` |
| `blendshapes_v2.onnx` | Blendshape V2: [1, 146, 2] landmarks -> 52 coefficients | 1,882,445 | `bdd004c0a947fe7a868def3f0c64149fe04a899c75da880624e84293c6581078` |

Rejected on licence for eye state: dense-landmark models trained on 300-W or
InsightFace data (non-commercial research only), and open/closed-eye
classifiers trained on CEW or MRL Eye (terms unclear; MRL is infrared).

## Describe the photo: CLIP ViT-B/32 (#790)

OpenAI's CLIP (MIT), as `Xenova/clip-vit-base-patch32`'s ONNX exports (https://huggingface.co/Xenova/clip-vit-base-patch32, MIT per its card).
Not fetched by `fetch-models.ps1`: put the files in the models folder yourself (the app finds them there; each is optional, and everything
here is off where the files are not). The image side makes the 512-number embedding stored per photo; the text side (step 2) turns any phrase into the
same space, for the editable tag words and the search by words. Chosen over CLIP ViT-B/16 and SigLIP 2 base on JW's scenes (E:
esearch90\FINDINGS.md).

| File (as saved) | Repo file | What | Bytes | sha256 |
|---|---|---|---|---|
| `clip_b32_vision_int8.onnx` | `onnx/vision_model_int8.onnx` | image tower, int8, 224 px | 88,648,877 | `0ab0c1b3ace708e539633af1744d5a95247fe4e14d3e08ff197ef82a6cb9bd93` |
| `clip_b32_text_int8.onnx` | `onnx/text_model_int8.onnx` | text tower, int8, 77 ids padded with 0, `input_ids` only, `text_embeds` out | 64,070,791 | `18845f2ccc35223bb7fec403383a131154b11ac0918df25cf51986df5efd3a21` |
| `clip_b32_tokenizer.json` | `tokenizer.json` | the byte-level BPE vocabulary and merges (read by `clip_text.rs`) | 2,224,119 | `f7f3b7af117d467b58374797691a6438d3e6b9e9cef800dfd5dced7f697a90cd` |

## Remove: LaMa big-lama (#913; research #909 and #910)

Carve's ONNX export of LaMa (Apache-2.0), https://huggingface.co/Carve/LaMa-ONNX. Model id `remove`; the app downloads it from the
Models list (JW's yes, board 179) and never hosts a copy of its own. Input `image` [1,3,512,512] 0..1 and `mask` [1,1,512,512] (1 = paint),
output 0..255. DirectML refuses 144 of its matrix multiplies (a 2-D matrix against a rank-5 tensor), so after the download
the app makes a second file by the three node rewrites of #910, in `onnx_rewrite.rs` (the 432 nodes it touches are named in
`lama_rewrite_table.txt`; #909's research script `table_fix.py` made the table from the shape-inferred graph): rank-5 MatMul and rank-4 by 2-D MatMul
become a Reshape, a 2-D MatMul and a Reshape back, and every `Einsum "ij,jk->ik"` becomes a MatMul. Same arithmetic: the rewritten file
equals the original on the CPU to 0.0005 of 255, and on DirectML to 0.002 (130 ms a 512 fill on the RTX 2060, +703 MiB). The rewrite is
byte for byte the same on every machine (a test makes it twice and checks the hash below). Both files' sizes and sha256 are pinned in
`models.rs`; a rewrite that came out differently is never kept. Not fetched by `fetch-models.ps1`.

| File (as saved) | What | Bytes | sha256 |
|---|---|---|---|
| `lama_fp32.onnx` | Carve's `lama_fp32.onnx`, as downloaded | 208,044,816 | `1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6` |
| `lama_dml.onnx` | the above, rewritten for DirectML on this machine (the file the app runs) | 208,192,368 | `a8c2dacd7002f29fba85bd03940d2d33edb699d9c431a96f47ec26af9c10805b` |

## Trained denoise: SCUNet (#933)

SCUNet (Swin-Conv-UNet), Kai Zhang, Yawei Li, Jingyun Liang, Jiezhang Cao, Yulun Zhang, Hao Tang, Deng-Ping Fan, Radu Timofte and Luc Van Gool,
"Practical Blind Image Denoising via Swin-Conv-UNet and Data Synthesis", 2022. Code and weights: https://github.com/cszn/SCUNet, Apache-2.0
(`LICENSE`, copyright 2022 Kai Zhang; the full text is `licenses/scunet-APACHE-2.0.txt`). Model id `denoise`; the app downloads it from the Models
list and checks the sha256 below. The file is made by us, with no third-party ONNX in the chain: the weights `scunet_color_real_psnr.pth`
(71,982,841 bytes, sha256 `fa78899ba2caec9d235a900e91d96c689da71c42029230c2028b00f09f809c2e`; the file KAIR's v1.0 release, github.com/cszn/KAIR, lists
under that name with the same size; KAIR publishes no hash) are loaded strictly into the authors' `network_scunet.py` and exported with `torch.onnx.export`
(opset 17, a static 1 x 3 x 512 x 512 shape; ONNX Runtime against torch on the CPU: 3.6e-07), then rebuilt for DirectML: constant folding, the 56
window-attention `Einsum` nodes as 3-D MatMuls (DirectML runs them 7 times slower), fp16 weights with fp32 in and out, equal constants stored once, one
file. Against the PyTorch fp32 answer on the parity tile: 0.094 of 255 at most; against the file made from a third-party conversion that the research used first: 0.25 at most on
eight real high-ISO crops. The conversion steps are also in the README of the models repository. Published as a release file of our public repository
(JW's yes to hosting, questions 217 and 257): `https://github.com/mustmodify/storylight-models/releases/download/models-v1/scunet_dml_fp16.onnx`.

| File (as saved) | What | Bytes | sha256 |
|---|---|---|---|
| `scunet_dml_fp16.onnx` | SCUNet colour, real-noise PSNR, fixed 512 x 512, fp16 weights, for DirectML | 59,267,855 | `dc7553bb49965ac8918ff1b1950619633e386122c645d39105f375363ce7f687` |
