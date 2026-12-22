//! How much drawing each UV island carries, to share the texels out (`pack_uvs` `detail`).

use mf_core::FaceId;
use mf_core::selector::uv_islands;
use mf_scene::{MeshId, Object};
use std::collections::{BTreeMap, HashMap};

/// Side of the blocks an island is compared with, in texels.
const BLOCK: u32 = 4;
/// Difference (RMS, out of 255) from which an island counts as fully detailed.
const FULL: f32 = 18.0;

/// Detail (0 = plain, 1 = drawn all over) of every face, the same within an island: what
/// would be lost if the island were four times coarser. Islands must not overlap.
pub fn face_detail(o: &Object, res: u32) -> BTreeMap<MeshId, BTreeMap<FaceId, f32>> {
    let (tex, _) = crate::bake(o, res, 0);
    let mut island_of: HashMap<(MeshId, FaceId), usize> = HashMap::new();
    let mut n = 0;
    for (mid, mesh) in &o.state.meshes {
        for island in uv_islands(mesh) {
            for f in island {
                island_of.insert((*mid, f), n);
            }
            n += 1;
        }
    }
    // count, sum of the channels, sum of their squares
    let mut blocks: HashMap<(usize, u32, u32), (f32, [f32; 3], f32)> = HashMap::new();
    let (samples, _) = crate::surface_samples(o, res);
    for s in &samples {
        let Some(&i) = island_of.get(&(s.mesh, s.face)) else {
            continue;
        };
        let (x, y) = (s.index % res, s.index / res);
        let c = tex.rgba[s.index as usize];
        let b = blocks.entry((i, x / BLOCK, y / BLOCK)).or_default();
        b.0 += 1.0;
        for (sum, v) in b.1.iter_mut().zip(c) {
            *sum += v as f32;
            b.2 += v as f32 * v as f32;
        }
    }
    let mut total = vec![(0.0f64, 0.0f64); n];
    for ((i, ..), (k, sum, sq)) in blocks {
        total[i].0 += k as f64;
        total[i].1 += (sq - sum.iter().map(|v| v * v).sum::<f32>() / k).max(0.0) as f64;
    }
    let mut out: BTreeMap<MeshId, BTreeMap<FaceId, f32>> = BTreeMap::new();
    for ((mid, f), i) in island_of {
        let (k, e) = total[i];
        let rms = if k > 0.0 { (e / k).sqrt() as f32 } else { 0.0 };
        out.entry(mid).or_default().insert(f, (rms / FULL).min(1.0));
    }
    out
}
