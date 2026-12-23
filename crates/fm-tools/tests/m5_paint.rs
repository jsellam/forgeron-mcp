//! M5: palette and texture painting, baking, textured renders and GLB export.

mod common;
use common::*;
use fm_scene::paint::{Rgba, Texture};
use fm_tools::ErrorCode;
use fm_tools::tools::render::{paint_shade, snapshot};
use glam::Vec2;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn paint_house(env: &Env) {
    env.call(
        "paint_faces",
        json!({"object": "house", "selector": {"all": true}, "color": "#D8C8A8"}),
    );
    env.call(
        "paint_group",
        json!({"object": "house", "group": "roof", "color": "#8B3A3A"}),
    );
    // the inset front panel (the door) is the face whose normal is +Z and lies lowest... use position
    env.call("paint_faces", json!({"object": "house", "selector": {"all_of": [{"normal": {"direction": [0, 0, 1]}}, {"position": {"axis": "z", "max": 1.95}}]}, "color": "#4A3020"}));
}

fn paint_car(env: &Env) {
    env.call(
        "paint_faces",
        json!({"object": "car", "node": "car", "selector": {"all": true}, "color": "#C0392B"}),
    );
    env.call("paint_faces", json!({"object": "car", "node": "car", "selector": {"position": {"axis": "y", "min": 0.95}}, "color": "#AED6F1"}));
    env.call(
        "paint_faces",
        json!({"object": "car", "node": "wheel_fl", "selector": {"all": true}, "color": "#222222"}),
    );
}

/// Export `object` and check every triangle: the color the GLB shows (its embedded
/// texture sampled at the triangle's UV centroid) equals the color Forgeron MCP renders.
fn assert_glb_matches_render(env: &Env, object: &str) -> Value {
    let path = format!("exports/{object}.glb");
    let r = env.call(
        "export_glb",
        json!({"object": object, "path": path, "tangents": true}),
    );
    let bytes = std::fs::read(r.json["path"].as_str().unwrap()).unwrap();
    let (doc, buffers, images) = gltf::import_slice(&bytes).expect("valid glb");
    assert_eq!(doc.materials().count(), 1);
    let mat = doc.materials().next().unwrap();
    let pbr = mat.pbr_metallic_roughness();
    assert_eq!(pbr.metallic_factor(), 0.0);
    assert_eq!(pbr.roughness_factor(), 1.0);
    let info = pbr.base_color_texture().expect("base color texture");
    let img = &images[info.texture().source().index()];
    assert_eq!(img.format, gltf::image::Format::R8G8B8A8);
    let tex = Texture {
        width: img.width,
        height: img.height,
        rgba: img
            .pixels
            .chunks(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect(),
    };
    let ctx = fm_tools::ToolContext::new(&env.engine);
    let _ = ctx;
    env.engine
        .read(object, |o| {
            let snap = snapshot(o, o.root(), false, &BTreeMap::new());
            for gm in doc.meshes() {
                let name = gm.name().unwrap().to_string();
                let (_, mesh, _) = snap.items.iter().find(|(n, _, _)| *n == name).unwrap();
                let shade = paint_shade(&snap, mesh);
                let prim = gm.primitives().next().unwrap();
                let rd = prim.reader(|b| Some(&buffers[b.index()]));
                let uvs: Vec<[f32; 2]> = rd.read_tex_coords(0).unwrap().into_f32().collect();
                let tangents: Vec<[f32; 4]> = rd.read_tangents().expect("tangents").collect();
                for t in &tangents {
                    let l = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                    assert!((l - 1.0).abs() < 1e-3 && t[3].abs() == 1.0, "{t:?}");
                }
                let idx: Vec<u32> = rd.read_indices().unwrap().into_u32().collect();
                let mut k = 0;
                for (fid, face) in mesh.faces() {
                    let pts = mesh.face_points(face);
                    for t in fm_core::triangulate::triangulate(&pts) {
                        let tri = &idx[k * 3..k * 3 + 3];
                        k += 1;
                        let c = tri
                            .iter()
                            .map(|&i| Vec2::from_array(uvs[i as usize]))
                            .sum::<Vec2>()
                            / 3.0;
                        let glb = tex.sample_bilinear(c);
                        let uv = face
                            .uvs
                            .as_ref()
                            .map(|u| (u[t[0]] + u[t[1]] + u[t[2]]) / 3.0);
                        let rendered = shade(fid, uv);
                        let diff = (0..4)
                            .map(|j| (glb[j] as i32 - rendered[j] as i32).abs())
                            .max()
                            .unwrap();
                        assert!(
                            diff <= 1,
                            "{object}/{name} face {fid}: glb {glb:?} vs render {rendered:?}"
                        );
                    }
                }
                assert_eq!(k * 3, idx.len());
            }
            Ok(())
        })
        .unwrap();
    r.json
}

fn baked_face_colors(env: &Env, object: &str) -> Vec<(u32, [u8; 4])> {
    env.engine
        .read(object, |o| {
            let t = fm_paint::baked(o);
            let mut out = Vec::new();
            for mesh in o.state.meshes.values() {
                for (fid, f) in mesh.faces() {
                    let uv = f.uvs.as_ref().unwrap();
                    let c = uv.iter().copied().sum::<Vec2>() / uv.len() as f32;
                    // nudge toward a corner-safe interior point: average of centroid and first triangle centroid
                    let tri = (uv[0] + uv[1] + uv[2]) / 3.0;
                    out.push((fid, t.sample_nearest((c + tri) * 0.5)));
                }
            }
            Ok(out)
        })
        .unwrap()
}

#[test]
fn palette_paint_renders_and_exports_identically() {
    let env = Env::new("m5-palette");
    build_house(&env);
    build_car(&env);
    paint_house(&env);
    paint_car(&env);
    let pal = env.call("get_palette", json!({"object": "car"}));
    assert_eq!(pal.json["colors"].as_array().unwrap().len(), 3);
    assert_eq!(pal.json["colors"][2]["color"], "#222222");
    for o in ["house", "car"] {
        assert_glb_matches_render(&env, o);
    }
    // palette edits recolor faces
    env.call(
        "set_palette_color",
        json!({"object": "car", "index": 0, "color": "#1F618D"}),
    );
    env.engine
        .read("car", |o| {
            let m = &o.state.meshes[&o.node(o.find_node("car").unwrap()).mesh.unwrap()];
            let bottom = m.faces().find(|(_, f)| f.paint == Some(0)).unwrap().1;
            assert_eq!(
                o.state.paint.face_color(bottom.paint),
                Rgba([0x1F, 0x61, 0x8D, 255])
            );
            Ok(())
        })
        .unwrap();
    // modeling keeps paint: extrude the roof top, every roof face stays roof-colored
    env.call(
        "extrude",
        json!({"object": "house", "selector": {"group": "roof"}, "distance": 0.2}),
    );
    env.engine
        .read("house", |o| {
            let roof = o
                .state
                .paint
                .palette
                .iter()
                .position(|c| c.hex() == "#8B3A3A")
                .unwrap() as u16;
            let m = &o.state.meshes[&o.node(o.root()).mesh.unwrap()];
            for f in &m.groups["roof"] {
                assert_eq!(m.face(*f).unwrap().paint, Some(roof));
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn texture_mode_bakes_gradients_and_survives_reunwrap() {
    let env = Env::new("m5-texture");
    build_house(&env);
    paint_house(&env);
    // gradients need texture mode, texture mode needs UVs
    let e = env.err("paint_gradient", json!({"object": "house", "selector": {"all": true}, "from": "#000000", "to": "#FFFFFF", "axis": "y"}));
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
    assert!(
        e.hint
            .as_deref()
            .unwrap()
            .contains("set_paint_mode with mode=\"texture\"")
    );
    let e = env.err(
        "set_paint_mode",
        json!({"object": "house", "mode": "texture"}),
    );
    assert_eq!(e.code, ErrorCode::MissingUvs);
    assert!(e.message.contains("house"), "{}", e.message);
    env.call("unwrap", json!({"object": "house", "method": "box"}));
    let r = env.call(
        "set_paint_mode",
        json!({"object": "house", "mode": "texture", "resolution": 256}),
    );
    assert_eq!(r.json["mode"], "texture");
    // palette colors carried over
    let colors = baked_face_colors(&env, "house");
    let roof = Rgba::parse("#8B3A3A").unwrap().0;
    assert!(
        colors.iter().filter(|(_, c)| *c == roof).count() == 4,
        "{colors:?}"
    );
    // walls get a vertical gradient, the roof noise
    let g = env.call("paint_gradient", json!({"object": "house", "selector": {"normal": {"direction": [1, 0, 0]}}, "from": "#202020", "to": "#E0E0E0", "axis": "y"}));
    assert_eq!(g.json["range"], json!([0.0, 4.6])); // walls and the gable above them
    env.call("paint_noise", json!({"object": "house", "selector": {"group": "roof"}, "base": "#8B3A3A", "variation": 0.3, "scale": 0.25, "seed": 3}));
    let b = env.call("bake_texture", json!({"object": "house"}));
    assert_eq!(b.json["resolution"], 256);
    assert_eq!(b.json["faces_without_uvs"], 0);
    assert_eq!(b.images.len(), 1);
    assert_glb_matches_render(&env, "house");
    let before = baked_face_colors(&env, "house");
    // re-unwrap with another method: the paint follows the faces
    env.call("unwrap", json!({"object": "house", "method": "auto"}));
    let after = baked_face_colors(&env, "house");
    assert_eq!(before.len(), after.len());
    for ((f, a), (_, b)) in before.iter().zip(&after) {
        let d = (0..3)
            .map(|k| (a[k] as i32 - b[k] as i32).abs())
            .max()
            .unwrap();
        // flat faces exactly; gradient and noise sampled at nearby points
        assert!(d <= 40, "face {f}: {a:?} vs {b:?}");
    }
    let flat_equal = before
        .iter()
        .zip(&after)
        .filter(|(a, b)| a.1 == b.1)
        .count();
    assert!(
        flat_equal * 2 > before.len(),
        "{flat_equal}/{}",
        before.len()
    );
    assert_glb_matches_render(&env, "house");
    // the texture image
    let t = env.call("render_texture", json!({"object": "house"}));
    assert_eq!(t.json["texture"]["width"], 256);
    // back to palette: one flat color per face
    let r = env.call(
        "set_paint_mode",
        json!({"object": "house", "mode": "palette"}),
    );
    assert!(r.json["approximated_faces"].as_u64().unwrap() > 0);
    let e = env.err("bake_texture", json!({"object": "house"}));
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
    assert_glb_matches_render(&env, "house");
}

#[test]
fn palette_limits_and_color_validation() {
    let env = Env::new("m5-limits");
    env.call("create_object", json!({"object": "p"}));
    env.call("create_box", json!({"object": "p"}));
    for i in 0..256 {
        env.call(
            "set_palette_color",
            json!({"object": "p", "color": format!("#{:02X}{:02X}00", i % 16 * 16, i / 16 * 16)}),
        );
    }
    let e = env.err(
        "paint_faces",
        json!({"object": "p", "selector": {"all": true}, "color": "#FFFFFF"}),
    );
    assert_eq!(e.code, ErrorCode::PaletteFull);
    // an existing color still works, as does a palette index
    env.call(
        "paint_faces",
        json!({"object": "p", "selector": {"all": true}, "color": "#000000"}),
    );
    env.call(
        "paint_faces",
        json!({"object": "p", "selector": {"faces": "0"}, "palette_index": 255}),
    );
    let e = env.err(
        "paint_faces",
        json!({"object": "p", "selector": {"all": true}, "color": "red"}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    let e = env.err(
        "set_paint_mode",
        json!({"object": "p", "mode": "palette", "resolution": 300}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
}

#[test]
fn texture_paint_persists() {
    let env = Env::new("m5-persist");
    build_house(&env);
    env.call("unwrap", json!({"object": "house", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "house", "mode": "texture", "resolution": 128, "padding_px": 2}),
    );
    env.call("paint_gradient", json!({"object": "house", "selector": {"all": true}, "from": "#000000", "to": "#FFFFFF", "axis": [0, 1, 0]}));
    env.call("paint_noise", json!({"object": "house", "selector": {"group": "roof"}, "base": "#884422", "variation": 0.2, "scale": 0.5}));
    let (bytes, before) = env
        .engine
        .read("house", |o| {
            Ok((fm_tools::store::encode(o)?, fm_paint::baked(o)))
        })
        .unwrap();
    let o = fm_tools::store::decode(&bytes, "house.mfo").unwrap();
    assert_eq!(
        o.state.paint,
        env.engine
            .read("house", |o| Ok(o.state.paint.clone()))
            .unwrap()
    );
    assert_eq!(*fm_paint::baked(&o), *before);
}
