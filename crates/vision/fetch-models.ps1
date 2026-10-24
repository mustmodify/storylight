# Download storylight-vision's models into <repo>\models and check each sha256
# against MODELS.md. A file already present with the right hash is kept.
#   powershell -File crates\vision\fetch-models.ps1          the models the app uses for analysis (~92 MB)
#   powershell -File crates\vision\fetch-models.ps1 -Trial   also the trial set (masking and person-detection trials, ~1.4 GB more)
param([switch]$Trial)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$dest = Join-Path $PSScriptRoot '..\..\models'
New-Item -ItemType Directory -Force $dest | Out-Null
# Each entry: file, url, sha256, and 'app' (the analysis models the app reads) or 'trial' (only the trials in docs/design read them).
$models = @(
  @('face_detection_yunet_2023mar.onnx', 'https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx', '8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4', 'app'),
  @('rtdetr_v2_r18vd.onnx', 'https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/onnx/model.onnx', '583a236ac21c95a7fd94f284fc21485e42355bfef82c27011ba78fbc09ee87e2', 'app'),
  @('rtdetr_v2_r18vd.preprocessor_config.json', 'https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/preprocessor_config.json', 'cd38cd59999e7a95d68e487fbe5132df3d4e5c32a0836add57e6126ba0c4eaf1', 'app'),
  @('rtdetr_v2_r18vd.config.json', 'https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/config.json', '2146837ddc24e4ab5e7c39d96ffe986d1d9048fdd4d02b37a0af5b59b17821c1', 'app'),
  # Eye state: the bundle is converted to facemesh_v2.onnx + blendshapes_v2.onnx by export-face-mesh.py.
  @('face_landmarker.task', 'https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task', '64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff', 'app'),
  # Animal detector under measurement (#517): D-FINE-X, Objects365 pretrained, COCO fine-tuned.
  @('dfine_x_obj2coco.onnx', 'https://huggingface.co/onnx-community/dfine_x_obj2coco-ONNX/resolve/main/onnx/model.onnx', '486ee1cba40b25f3ea8d6783f664eca88b7c12d01078984834d36834d9b2c802', 'trial'),
  @('yolo11n.onnx', 'https://github.com/ultralytics/assets/releases/download/v8.3.0/yolo11n.onnx', '634279b40c07c6391472c51ad45b81ebc48706a9a1fe72dd3396322acd0c053b', 'trial'),
  # Masking trial. The .pt files are inputs to export-seg-models.py, which makes the ONNX files.
  @('birefnet_lite.onnx', 'https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/main/onnx/model.onnx', '5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333', 'trial'),
  @('birefnet.onnx', 'https://huggingface.co/onnx-community/BiRefNet-ONNX/resolve/main/onnx/model.onnx', '58f621f00f5d756097615970a88a791584600dcf7c45b18a0a6267535a1ebd3c', 'trial'),
  @('efficientvit_seg_b1_ade20k.pt', 'https://huggingface.co/han-cai/efficientvit-seg/resolve/main/efficientvit_seg_b1_ade20k.pt', '59cca6a7ff4d1a6494b7f12072c6a68fee40ef401e971f26af01a2e0f3c8f5e7', 'trial'),
  @('efficientvit_seg_l2_ade20k.pt', 'https://huggingface.co/han-cai/efficientvit-seg/resolve/main/efficientvit_seg_l2_ade20k.pt', '4f1e3606ae3b461de582a7183275854f1d839027e386046e9187d086ddc389b9', 'trial')
)
foreach ($m in $models) {
  if ($m[3] -eq 'trial' -and -not $Trial) { "skipped $($m[0]) (trial set; -Trial fetches it)"; continue }
  $file = Join-Path $dest $m[0]
  if ((Test-Path $file) -and ((Get-FileHash $file -Algorithm SHA256).Hash.ToLower() -eq $m[2])) { "ok      $($m[0])"; continue }
  $tmp = "$file.part"
  Invoke-WebRequest $m[1] -OutFile $tmp -UseBasicParsing
  $got = (Get-FileHash $tmp -Algorithm SHA256).Hash.ToLower()
  if ($got -ne $m[2]) { Remove-Item $tmp; throw "$($m[0]): sha256 $got, expected $($m[2])" }
  Move-Item -Force $tmp $file
  "fetched $($m[0])"
}
