"""Export the masking trial's PyTorch-only models to ONNX (MODELS.md says which).

EfficientViT-Seg (Apache-2.0) and Mask2Former (MIT) publish PyTorch weights
only, so this converts them once and checks each export against PyTorch with
ONNX Runtime. Run with: Python 3.11, torch 2.14.1 (CPU), transformers 4.46.3,
onnx 1.17.0, onnxruntime 1.20.1, timm 1.0.11, omegaconf 2.3.0, and a checkout
of github.com/mit-han-lab/efficientvit (for its model definitions; commit
de7d7733cc0329f391b33f1f459271562ec27bd5).

    python export-seg-models.py --efficientvit <checkout> --models <repo>/models

Every output takes a [1, 3, height, width] ImageNet-normalised RGB input
(`pixel_values`) and gives one [1, 150, h, w] tensor (`scores`) in ADE20K-150
order:
- efficientvit_seg_{b1,l2}_ade20k_{512x768,768x512}.onnx: logits at 1/8 of
  the input.
- mask2former_swin_large_ade_{512x768,768x512}.onnx: per-class
  probabilities at 1/4 of the input (the query masks combined as transformers'
  post_process_semantic_segmentation does, before its resize).
Each is fixed at one size (height x width), one file per orientation: the
tracing exporter bakes shape-dependent steps in for the traced shape, and
dynamic-size exports of both models gave wrong results at the other
orientation (max difference vs torch 0.23 for EfficientViT, 0.39 for
Mask2Former), which check refuses.
"""

import argparse
import os
import sys
import types

import numpy as np
import torch


def export(model, path, hw, dynamic, opset=17):
    model.eval()
    x = torch.randn(1, 3, *hw)
    torch.onnx.export(
        model,
        (x,),
        path,
        input_names=["pixel_values"],
        output_names=["scores"],
        dynamic_axes={"pixel_values": {2: "height", 3: "width"}, "scores": {2: "out_h", 3: "out_w"}} if dynamic else None,
        opset_version=opset,
        do_constant_folding=True,
        dynamo=False,
    )
    print("wrote", path, os.path.getsize(path))
    check(model, path, [hw, (hw[1], hw[0])] if dynamic else [hw])


def check(model, path, shapes):
    import onnxruntime as ort

    s = ort.InferenceSession(path, providers=["CPUExecutionProvider"])
    for hw in shapes:
        x = torch.randn(1, 3, *hw)
        with torch.no_grad():
            want = model(x).numpy()
        got = s.run(None, {"pixel_values": x.numpy()})[0]
        err = float(np.abs(want - got).max())
        print(f"  check {hw}: shape {got.shape}, max abs diff vs torch {err:.2e}")
        if err > 1e-3:
            raise SystemExit(f"{path}: export disagrees with torch at {hw}")


class Mask2FormerSemantic(torch.nn.Module):
    def __init__(self, m):
        super().__init__()
        self.m = m

    def forward(self, pixel_values):
        out = self.m(pixel_values=pixel_values)
        cls = out.class_queries_logits.softmax(-1)[..., :-1]  # [1, Q, 150], drop "no object"
        masks = out.masks_queries_logits.sigmoid()  # [1, Q, h/4, w/4]
        return torch.einsum("bqc,bqhw->bchw", cls, masks)


def efficientvit(checkout, size, models):
    sys.path.insert(0, checkout)
    # The efficientvit package imports its training/export helpers at import
    # time; the model definitions don't use them, so stand-ins are enough.
    for name in ["onnxsim", "torchprofile", "torchpack", "torchpack.distributed", "wandb"]:
        if name not in sys.modules:
            stub = types.ModuleType(name)
            stub.simplify = None
            stub.profile_macs = None
            sys.modules[name] = stub
    # A Triton (GPU kernel) RMS norm the seg models don't use.
    rms = types.ModuleType("efficientvit.models.nn.triton_rms_norm")
    rms.TritonRMSNorm2dFunc = None
    sys.modules["efficientvit.models.nn.triton_rms_norm"] = rms
    # Import the seg model module without the package __init__, which also
    # pulls in SAM / DC-AE and their dependencies.
    pkg = types.ModuleType("efficientvit.models.efficientvit")
    pkg.__path__ = [os.path.join(checkout, "efficientvit", "models", "efficientvit")]
    sys.modules["efficientvit.models.efficientvit"] = pkg
    from efficientvit.models.efficientvit import seg
    from efficientvit.models.nn.norm import set_norm_eps
    from efficientvit.models.utils import load_state_dict_from_file

    # As seg_model_zoo.py: (constructor, norm eps).
    ctor, eps = {"b1": (seg.efficientvit_seg_b1, 1e-5), "l2": (seg.efficientvit_seg_l2, 1e-7)}[size]
    m = ctor(dataset="ade20k")
    set_norm_eps(m, eps)
    m.load_state_dict(load_state_dict_from_file(os.path.join(models, f"efficientvit_seg_{size}_ade20k.pt")))
    return m


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--efficientvit", required=True)
    ap.add_argument("--models", required=True)
    ap.add_argument("--only", default="b1,l2,m2f-large")
    a = ap.parse_args()
    only = a.only.split(",")

    for size in ["b1", "l2"]:
        if size in only:
            m = efficientvit(a.efficientvit, size, a.models)
            for hw in [(512, 768), (768, 512)]:
                export(m, os.path.join(a.models, f"efficientvit_seg_{size}_ade20k_{hw[0]}x{hw[1]}.onnx"), hw, dynamic=False)

    if "m2f-large" in only:
        from transformers import Mask2FormerForUniversalSegmentation

        m = Mask2FormerSemantic(Mask2FormerForUniversalSegmentation.from_pretrained("facebook/mask2former-swin-large-ade-semantic"))
        for hw in [(512, 768), (768, 512)]:
            export(m, os.path.join(a.models, f"mask2former_swin_large_ade_{hw[0]}x{hw[1]}.onnx"), hw, dynamic=False)


if __name__ == "__main__":
    main()
