# Masks that use other masks (#150, the referential half)

**Status:** plan, 2026-11-01 (Dev-1). Nothing built. It starts from the Tech Lead's seven rulings (board 2511); where this plan adds
a detail the rulings did not cover, it says so, in "Details I chose" at the end, for the Tech Lead to confirm or change.

What exists (read from main dd6976fc): a photo's edit holds up to 8 masks (`MAX_MASKS`), each with a stable `id` (the UI mints it,
`maskId()` in `ui/masks.js`; an AI mask's is `ai-<raster>`), a `name`, `invert`, `amount`, up to 4 components (`MAX_COMPONENTS`) and the
local sliders. A component joins what the mask has so far with Add (max), Subtract (`a * (1 - c)`) or Intersect (`a * c`), has its own
`invert`, and has a kind: luminance, hue, linear, radial, raster. The shader (`mask_alpha` in `pipeline_common.wgsl`) evaluates each mask
at each pixel from a uniform block, once, inside `apply_masks`, and adds each mask's local sliders weighted by its alpha. `Mask::alpha` in
`crates/pipeline/src/masks.rs` is the CPU mirror a test holds the GPU to.

What this adds: a component of a **new kind, `mask`**, whose weight is another mask's alpha. That one thing gives "merge masks into a
new one" (a mask with several `mask` components joined by Add/Subtract/Intersect), "reuse a mask" (the sky mask inside two
others) and a name the AI chat can point at (the chat side waits for #151, as ruled).

## 1. The model

- A `mask` component stores the referenced mask's **id** (`"mask": "<id>"` beside `"kind": "mask"`), never its name (ruling 1). The name
  is for display and for the chat's lookup. A rename edits one string in one mask and touches no reference.
- Masks already have ids. Edits from before ids existed (an empty `id`) get one minted the first time the panel loads them, as today
  (`ui/masks.js`); the backend refuses a `mask` component whose target id is empty.
- The component is one of the 4: a reference counts as one component (ruling 3). The caps stay 8 x 4.
- **What a reference reads:** the referenced mask's FINAL alpha, after its own invert and Amount; then the component's own `invert`
  applies, then the op (ruling 6: invert at the point of use, as ART does). So "Sky, inverted" is a component of kind `mask` with the sky's
  id and `invert` on, joined by Intersect to something else.
- **What a reference does not read:** the referenced mask's local sliders. They stay on the referenced mask, which keeps acting on the
  photo as it does today (a mask used only as a building block simply has all-zero sliders and changes nothing by itself).

## 2. Evaluating once, in order (ruling 4)

The shader gets no recursion and no re-evaluation:

- The host computes an **evaluation order**: a depth-first order in which every mask comes after the masks it refers to. `pack` writes the
  blocks in that order, so a reference's target always has a smaller block index than the mask that uses it. The host also gives the shader the
  mapping the overlay needs (`params.masks.y`, "which mask is shown", is an index into the edit's masks; it is remapped to the block index).
- A reference component packs as kind 5 with the TARGET'S BLOCK INDEX in `extra` (like a raster's layer); an unresolved reference packs
  as index 255 and reads 0.
- `apply_masks` keeps the 8 alphas in a `var<private>` array as it computes them, in block order. A kind-5 component reads
  `G_ALPHA[slot]` when `slot < i` and 0 otherwise. The overlay (`overlay_alpha`) reads the same array.
- Cost: the masks are evaluated at every pixel today; a reference adds one array read per component, not an evaluation. To be measured, not
  assumed (ruling 4): the pipeline's GPU render time on a frame with 8 masks, today's against the branch (same frame, same 8 masks, 4 of
  them referring to others), reported as medians of N runs in the sha's message.
- The CPU mirror gets `masks::alphas(masks, p) -> Vec<f32>` (all masks' alphas, in the packed order), and `Mask::alpha_with(p, &[f32])`; the GPU
  test and the pixel-diff test below use them.

## 3. Cycles, stored and new (ruling 2)

- **At the edit:** `develop.set`'s `check_settings` (`mutations/develop.rs`) already validates the `masks` setting by parsing it. It now also
  checks the graph: every `mask` component names an id that is in the same edit (and is not its own mask), and the references form no cycle (a depth-first
  search). A violation is a refusal, with a message naming the masks: "Not changed: 'Bright sky' would use itself (Bright sky -> Sky -> Bright sky)". The edit is not applied; no history step.
  This covers every way in: the panel, `develop_set` from the chat, a paste.
- **Already stored** (an older or hand-edited file): the evaluation order's depth-first search skips a back edge and packs that reference as
  unresolved (reads 0). Nothing hangs; the panel shows the broken component with a word ("refers to a mask that is not there").

## 4. Deleting a mask that others use (ruling 5)

- The panel's delete asks the edit first: if any other mask has a `mask` component pointing at it, the delete is refused with the NAMES of the
  masks that use it ("Sky is used by Bright sky and Dusk. Take it out of them first.") and nothing changes.
- The backend refuses it too (the same `check_settings` rule: a reference to an id that is not in the edit), so the chat's `develop_set`
  cannot leave a dangling reference. That message names the mask that now refers to nothing; the user-facing naming of the deleted mask's users is
  the panel's, which knows the names before it sends.
- Copy and paste of the masks group carries all the masks together (ids included), so references stay valid; pasting onto a photo that has
  masks replaces them as it does today.

## 5. The panel (ruling 7): a list of names and an indented tree

- A component of kind **Another mask** (the picker's word; the wire word is `mask`) shows a menu of the OTHER masks by name: not itself and not any mask that
  already uses this one, directly or through others (they would make a cycle; the backend refuses anyway).
- Under a mask that uses others, the panel shows the references as an **indented tree** of names, one line per reference, deeper for references of references,
  with the op ("+ Sky", "− Foliage", "x Subject") and "(inverted)". Under a mask that others use: one line, "used by Bright sky, Dusk". No new view, no
  graph editor.
- Words: the "name" is the mask's name; two masks with the same name are told apart by "(2)" in the menu only.

## 6. Tests (each seen failing first, by breaking the code on purpose)

- A reference follows a rename: rename the sky mask, the user mask still selects the sky (pure data: the stored reference is the id).
- A cycle is refused at the edit (A->B->A; A->A; A->B->C->A) with the names in the message; a stored cycle packs as unresolved and the render ends.
- A delete of a mask in use is refused, with the names; a delete of a mask not in use goes through.
- **Pixel diff:** a mask B whose only component is `mask -> A` (Add, no invert) renders pixel-identical to A on a frame with a hue range and a gradient in A, on the
  GPU against the CPU mirror, and B inverted is `1 - A`; Subtract/Intersect of two references against the CPU mirror.
- Evaluation order: a user mask listed BEFORE the mask it refers to still renders right (the order is the host's, not the list's); the overlay shows
  the right mask after the reorder.
- Undo and redo of each step (add the reference, change its op/invert, rename, remove it); a refused edit leaves no history step.
- ui-smoke: the picker lists the other masks without the cyclic ones; the tree shows an indented reference; the delete refusal names the users.
- Render time with 8 masks, before and after (reported, not asserted).

## 7. Order of work

1. This doc (a doc-only sha), for the Tech Lead's yes on "Details I chose".
2. Backend: `Kind::Mask`, the order, `pack`, the shader and its CPU mirror, the pixel-diff and order tests, the measurement. One sha.
3. Commands: `check_settings` (cycles, dangling, empty target), the refusal messages, `develop_set` coverage. One sha, with the app bin.
4. UI: the kind, the picker, the tree, the delete refusal, ui-smoke and the state test. One sha, UI only.

## Details I chose (the Tech Lead's rulings did not say)

- A reference reads the target's alpha AFTER its Amount and invert, so lowering the Amount of a mask lowers it everywhere it is reused. (The
  alternative, reading the shape before Amount, would make Amount a property of the user, not of the mask; I think reuse "as shown" is
  what a person means by "use the sky mask".)
- The referenced mask's local sliders are not inherited (section 1).
- The evaluation order is the host's (blocks are reordered at packing), not an order the user sees or sets; the overlay and the list in the
  panel keep the user's order.
- The wire word for the kind is `mask` with the target in a `mask` field; unknown words are refused by `check_settings` as today.
