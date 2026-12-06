//! The Remove tool's guides (#913): where the spots are, drawn over the photo by the display shader while the tool's tab is open (`spot_guides` in
//! pipeline_common.wgsl). View state like the shown mask: never part of the edit, and never drawn into an export, a thumbnail or a 100% window.
//!
//! Packed into the tail of the mask buffer, which the shader reads as `mask_set.spots`: vec4 0 is `(count, selected + 1, 0, 0)`; then two vec4s a spot,
//! `(0, cx, cy, r, ..)` for a circle and `(1, first point, points, size, ..)` for a brush stroke (its points in the pool after the spots, two to a vec4);
//! all places are fractions of the upright picture, a radius or a size a fraction of its LONG edge (a brush's size is the stroke's diameter).

/// The most spots drawn: the edit's own limit.
pub const MAX_SPOTS: usize = 64;
/// The points all brush strokes may have together; a longer set is thinned evenly.
pub const POOL_POINTS: usize = 512;
/// vec4s: the head, two a spot, then the points two to a vec4.
pub const VEC4S: usize = 1 + 2 * MAX_SPOTS + POOL_POINTS / 2;
/// Floats in the guides' region.
pub const FLOATS: usize = VEC4S * 4;

/// One spot as it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub enum Guide {
    Circle { cx: f32, cy: f32, r: f32 },
    Brush { points: Vec<[f32; 2]>, size: f32 },
}

/// The region for these spots, `selected` (an index) drawn as the chosen one. Empty list: all zero, nothing drawn.
pub fn pack(guides: &[Guide], selected: Option<usize>) -> Vec<f32> {
    let mut out = vec![0.0f32; FLOATS];
    let guides = &guides[..guides.len().min(MAX_SPOTS)];
    let total: usize = guides.iter().map(|g| if let Guide::Brush { points, .. } = g { points.len().max(1) } else { 0 }).sum();
    // thin every stroke by the same step when the pool is too small for them all
    let step = total.div_ceil(POOL_POINTS).max(1);
    let pool_at = 4 * (1 + 2 * MAX_SPOTS);
    let mut used = 0usize;
    for (i, g) in guides.iter().enumerate() {
        let at = 4 * (1 + 2 * i);
        match g {
            Guide::Circle { cx, cy, r } => out[at..at + 4].copy_from_slice(&[0.0, *cx, *cy, *r]),
            Guide::Brush { points, size } => {
                let first = used;
                let kept: Vec<[f32; 2]> = if points.is_empty() { vec![[0.5, 0.5]] } else { points.iter().step_by(step).copied().collect() };
                for p in kept.iter().take(POOL_POINTS - used) {
                    out[pool_at + 2 * used] = p[0];
                    out[pool_at + 2 * used + 1] = p[1];
                    used += 1;
                }
                out[at..at + 4].copy_from_slice(&[1.0, first as f32, (used - first) as f32, *size]);
            }
        }
    }
    out[0] = guides.len() as f32;
    out[1] = selected.filter(|s| *s < guides.len()).map_or(0.0, |s| s as f32 + 1.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_packs_to_nothing() {
        assert!(pack(&[], None).iter().all(|f| *f == 0.0));
        assert_eq!(pack(&[], Some(3)).len(), FLOATS);
    }

    #[test]
    fn a_circle_and_a_stroke_pack_where_the_shader_reads_them() {
        let v = pack(&[Guide::Circle { cx: 0.25, cy: 0.5, r: 0.01 }, Guide::Brush { points: vec![[0.1, 0.2], [0.3, 0.4]], size: 0.02 }], Some(1));
        assert_eq!(&v[0..2], &[2.0, 2.0]);
        assert_eq!(&v[4..8], &[0.0, 0.25, 0.5, 0.01]);
        assert_eq!(&v[12..16], &[1.0, 0.0, 2.0, 0.02]);
        let pool = 4 * (1 + 2 * MAX_SPOTS);
        assert_eq!(&v[pool..pool + 4], &[0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn strokes_too_long_for_the_pool_are_thinned_and_the_selection_must_exist() {
        let long: Vec<[f32; 2]> = (0..512).map(|i| [i as f32 / 512.0, 0.5]).collect();
        let v = pack(&[Guide::Brush { points: long.clone(), size: 0.01 }, Guide::Brush { points: long, size: 0.01 }], Some(9));
        assert_eq!(v[1], 0.0, "a selection past the list selects nothing");
        let (first2, n2) = (v[4 * 3 + 1] as usize, v[4 * 3 + 2] as usize);
        assert!(first2 + n2 <= POOL_POINTS && n2 > 0, "{first2} + {n2}");
    }
}
