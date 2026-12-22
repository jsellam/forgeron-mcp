//! M14: islands packed by shape, density by painted detail, antialiased color borders.

mod common;
use common::*;
use mf_tools::ErrorCode;
use serde_json::{Value, json};

/// Three L-shaped plates of different sizes and a few small boxes.
fn plates(env: &Env) {
    env.call("create_object", json!({"object": "o"}));
    for (i, s) in [1.0, 0.8, 0.6].into_iter().enumerate() {
        let pts: Vec<[f64; 2]> = [
            [0., 0.],
            [2., 0.],
            [2., 0.4],
            [0.4, 0.4],
            [0.4, 2.],
            [0., 2.],
        ]
        .iter()
        .map(|p| [p[0] * s, p[1] * s])
        .collect();
        env.call("extrude_outline", json!({"object": "o", "node": format!("l{i}"), "parent": "o", "outline": pts, "depth": 0.1, "center": [0, 0, i]}));
        env.call("create_box", json!({"object": "o", "node": format!("b{i}"), "parent": "o", "size": [0.3, 0.3, 0.3], "center": [3, 0, i]}));
    }
    env.call("unwrap", json!({"object": "o", "method": "box"}));
}

fn stat(v: &Value, k: &str) -> f64 {
    v["stats"][k].as_f64().unwrap()
}

#[test]
fn hollows_are_filled_without_overlaps() {
    let env = Env::new("m14-shape");
    plates(&env);
    for (margin, res) in [(2, 512), (4, 1024), (8, 256)] {
        let r = env
            .call(
                "pack_uvs",
                json!({"object": "o", "margin_px": margin, "resolution": res}),
            )
            .json;
        assert_eq!(stat(&r, "overlapping_islands"), 0.0, "{r}");
        assert_eq!(stat(&r, "out_of_bounds"), 0.0, "{r}");
        assert!(
            r["stats"]["area_distortion"]["max"].as_f64().unwrap() < 1.02,
            "{r}"
        );
        if margin == 2 {
            // rectangles alone would leave the inside of each L empty
            assert!(stat(&r, "packing_efficiency_pct") > 65.0, "{r}");
        }
    }
    // same input, same layout
    let uvs = || {
        env.engine
            .read("o", |o| {
                Ok(o.state
                    .meshes
                    .values()
                    .flat_map(|m| {
                        m.faces()
                            .flat_map(|(_, f)| f.uvs.clone().unwrap())
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>())
            })
            .unwrap()
    };
    let same = json!({"object": "o", "allow_rotation": false});
    env.call("pack_uvs", same.clone());
    let a = uvs();
    env.call("undo", json!({"object": "o"}));
    env.call("pack_uvs", same);
    assert_eq!(a, uvs());
}

#[test]
fn detail_moves_texels_to_drawn_islands() {
    let env = Env::new("m14-detail");
    plates(&env);
    let e = env.err("pack_uvs", json!({"object": "o", "detail": 1}));
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    assert!(e.hint.unwrap().contains("set_paint_mode"));
    env.call(
        "set_paint_mode",
        json!({"object": "o", "mode": "texture", "resolution": 512}),
    );
    env.call(
        "paint_faces",
        json!({"object": "o", "node": "l0", "selector": {"all": true}, "color": "#808080"}),
    );
    // fine stripes on one face of the smallest plate
    let stripes: Vec<Value> = (0..12)
        .map(|i| json!({"stroke": {"points": [[-0.6, i as f64 * 0.1 - 0.5], [1.2, i as f64 * 0.1 - 0.5]], "width": 0.05}, "fill": "#000000"}))
        .collect();
    env.call("paint_decal", json!({"object": "o", "node": "l2", "name": "stripes", "at": {"point": [0.12, 0.5, 2.05], "normal": [0, 0, 1]}, "shapes": stripes}));
    // UV area of the face looking at +Z, over its surface
    let density = |node: &str| {
        env.engine
            .read("o", |o| {
                let m = o.node_mesh(o.find_node(node).unwrap()).unwrap();
                let (_, f) = m.faces().find(|(_, f)| m.face_normal(f).z > 0.9).unwrap();
                let uv = f.uvs.as_ref().unwrap();
                let a: f32 = (0..uv.len())
                    .map(|i| uv[i].perp_dot(uv[(i + 1) % uv.len()]))
                    .sum();
                Ok((a.abs() * 0.5 / m.face_area(f)).sqrt())
            })
            .unwrap()
    };
    env.call("pack_uvs", json!({"object": "o"}));
    let even = density("l2");
    assert!((even / density("l0") - 1.0).abs() < 0.01);
    let r = env
        .call("pack_uvs", json!({"object": "o", "detail": 1}))
        .json;
    assert_eq!(stat(&r, "overlapping_islands"), 0.0, "{r}");
    assert!(
        density("l2") > 2.0 * density("l0"),
        "{} {}",
        density("l2"),
        density("l0")
    );
    assert!(density("l2") > 1.3 * even);
    let e = env.err("pack_uvs", json!({"object": "o", "detail": 2}));
    assert_eq!(e.code, ErrorCode::InvalidArgument);
}

#[test]
fn color_borders_are_antialiased() {
    let env = Env::new("m14-aa");
    env.call("create_object", json!({"object": "o"}));
    let v = env.call(
        "add_vertices",
        json!({"object": "o", "positions": [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]]}),
    );
    assert!(v.json["error"].is_null());
    env.call("add_face", json!({"object": "o", "vertices": [0, 1, 2]}));
    env.call("add_face", json!({"object": "o", "vertices": [0, 2, 3]}));
    env.call(
        "unwrap",
        json!({"object": "o", "method": "planar", "options": {"axis": "z", "resolution": 64}}),
    );
    env.call(
        "set_paint_mode",
        json!({"object": "o", "mode": "texture", "resolution": 64}),
    );
    env.call(
        "paint_faces",
        json!({"object": "o", "selector": "0", "color": "#000000"}),
    );
    env.call(
        "paint_faces",
        json!({"object": "o", "selector": "1", "color": "#FFFFFF"}),
    );
    env.engine
        .read("o", |o| {
            let t = mf_paint::baked(o);
            let count =
                |f: &dyn Fn(u8) -> bool| t.rgba.iter().filter(|c| c[3] == 255 && f(c[0])).count();
            let grey = count(&|v| (30..=225).contains(&v));
            // one or two texels per row along the diagonal, and flat colors elsewhere
            assert!((40..=140).contains(&grey), "{grey}");
            assert!(count(&|v| v == 0) > 1000 && count(&|v| v == 255) > 1000);
            Ok(())
        })
        .unwrap();
}
