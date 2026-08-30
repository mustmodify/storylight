# Download storylight-vision's models into <repo>\models and check each sha256
# against MODELS.md. A file already present with the right hash is kept.
#   powershell -File crates\vision\fetch-models.ps1
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$dest = Join-Path $PSScriptRoot '..\..\models'
New-Item -ItemType Directory -Force $dest | Out-Null
$models = @(
  @('face_detection_yunet_2023mar.onnx', 'https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx', '8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4'),
  @('rtdetr_v2_r18vd.onnx', 'https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/onnx/model.onnx', '583a236ac21c95a7fd94f284fc21485e42355bfef82c27011ba78fbc09ee87e2'),
  @('rtdetr_v2_r18vd.preprocessor_config.json', 'https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/preprocessor_config.json', 'cd38cd59999e7a95d68e487fbe5132df3d4e5c32a0836add57e6126ba0c4eaf1'),
  @('rtdetr_v2_r18vd.config.json', 'https://huggingface.co/onnx-community/rtdetr_v2_r18vd-ONNX/resolve/main/config.json', '2146837ddc24e4ab5e7c39d96ffe986d1d9048fdd4d02b37a0af5b59b17821c1'),
  @('yolo11n.onnx', 'https://github.com/ultralytics/assets/releases/download/v8.3.0/yolo11n.onnx', '634279b40c07c6391472c51ad45b81ebc48706a9a1fe72dd3396322acd0c053b')
)
foreach ($m in $models) {
  $file = Join-Path $dest $m[0]
  if ((Test-Path $file) -and ((Get-FileHash $file -Algorithm SHA256).Hash.ToLower() -eq $m[2])) { "ok      $($m[0])"; continue }
  $tmp = "$file.part"
  Invoke-WebRequest $m[1] -OutFile $tmp -UseBasicParsing
  $got = (Get-FileHash $tmp -Algorithm SHA256).Hash.ToLower()
  if ($got -ne $m[2]) { Remove-Item $tmp; throw "$($m[0]): sha256 $got, expected $($m[2])" }
  Move-Item -Force $tmp $file
  "fetched $($m[0])"
}
