# Models used by storylight-vision

None of these files are in git. `fetch-models.ps1` (next to this file)
downloads them into `models/` at the repo root (gitignored) and refuses any
file whose sha256 differs from the one below. Downloaded 2026-08-29 for the
person-detection trial (@docs/design/person-detection-trial.md).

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
