//! M11: decals (drawings baked over the paint) and texel density weights.

mod common;
use common::*;
use glam::Vec3;
use mf_tools::ErrorCode;
use serde_json::{Value, json};

const BASE: [u8; 4] = [0x80, 0x80, 0x80, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// A 2 m cube centered on the origin, grey, in texture mode.
fn cube(env: &Env) {
    env.call("create_object", json!({"object": "o"}));
    env.call("create_box", json!({"object": "o", "size": [2, 2, 2]}));
    env.call(
        "unwrap",
        json!({"object": "o", "method": "box", "options": {"resolution": 1024}}),
    );
    env.call(
        "set_paint_mode",
        json!({"object": "o", "mode": "texture", "resolution": 1024}),
    );
    env.call(
        "paint_faces",
        json!({"object": "o", "selector": {"all": true}, "color": "#808080"}),
    );
}

/// Baked color at a world point of a node's surface, on the face whose normal is nearest `n`.
fn color_at(env: &Env, node: &str, p: [f32; 3], n: [f32; 3]) -> [u8; 4] {
    env.engine
        .read("o", |o| {
            let id = o.find_node(node).unwrap();
            let w = o.world_matrix(id).inverse();
            let (p, n) = (
                w.transform_point3(Vec3::from(p)),
                w.transform_vector3(Vec3::from(n)).normalize(),
            );
            let m = o.node_mesh(id).unwrap();
            let (_, f) = m
                .faces()
                .filter(|(_, f)| m.face_normal(f).dot(n) > 0.99)
                .min_by(|a, b| {
                    let d = |f: &mf_core::Face| (m.face_centroid(f) - p).length();
                    d(a.1).total_cmp(&d(b.1))
                })
                .unwrap();
            let uv = m.uv_at(f, p).unwrap();
            Ok(mf_paint::baked(o).sample_nearest(uv))
        })
        .unwrap()
}

fn front(env: &Env, x: f32, y: f32) -> [u8; 4] {
    color_at(env, "o", [x, y, 1.0], [0.0, 0.0, 1.0])
}

fn decal(env: &Env, extra: Value) -> Value {
    let mut args = json!({
        "object": "o", "name": "dot",
        "at": {"point": [0.4, 0.2, 1.0], "normal": [0, 0, 1]},
        "shapes": [{"ellipse": {"size": [0.4, 0.2]}, "fill": "#FF0000"}],
    });
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    env.call("paint_decal", args).json
}

#[test]
fn a_decal_draws_at_its_place_and_nowhere_else() {
    let env = Env::new("m11-place");
    cube(&env);
    let r = decal(&env, json!({}));
    assert_eq!(r["faces_touched"], 1, "{r}");
    assert!(r.get("warnings").is_none(), "{r}");
    assert_eq!(front(&env, 0.4, 0.2), RED);
    assert_eq!(front(&env, 0.57, 0.2), RED); // 0.2 wide each side
    assert_eq!(front(&env, 0.4, 0.33), BASE); // but 0.1 high
    assert_eq!(front(&env, -0.4, 0.2), BASE);
    // not on the other side, although the point is under the drawing
    assert_eq!(
        color_at(&env, "o", [0.4, 0.2, -1.0], [0.0, 0.0, -1.0]),
        BASE
    );
}

#[test]
fn shapes_stack_clip_and_blend() {
    let env = Env::new("m11-shapes");
    cube(&env);
    decal(
        &env,
        json!({"at": {"point": [0, 0, 5], "normal": [0, 0, 1]}, "shapes": [
            {"id": "a", "polygon": {"points": [[-0.3, -0.3], [0.3, -0.3], [0.3, 0.3], [-0.3, 0.3]]}, "fill": "#FF0000"},
            {"ellipse": {"center": [0.3, 0], "size": [0.4, 0.4]}, "fill": "#0000FF", "clip": "a"},
            {"stroke": {"points": [[-0.2, -0.5], [-0.2, 0.5]], "width": 0.1}, "fill": "#0000FF", "opacity": 0.5},
        ]}),
    );
    assert_eq!(front(&env, 0.0, 0.0), RED);
    assert_eq!(front(&env, 0.2, 0.0), BLUE);
    assert_eq!(front(&env, 0.4, 0.0), BASE); // clipped by "a"
    let mixed = front(&env, -0.2, 0.0);
    assert!(mixed[0].abs_diff(128) <= 1 && mixed[2].abs_diff(128) <= 1);
}

#[test]
fn gradients_run_from_top_to_bottom() {
    let env = Env::new("m11-gradient");
    cube(&env);
    decal(
        &env,
        json!({"at": {"point": [0, 0, 1]}, "shapes": [
            {"polygon": {"points": [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]]},
             "fill": {"gradient": ["#FF0000", "#0000FF"]}}]}),
    );
    let (top, bottom) = (front(&env, 0.0, 0.45), front(&env, 0.0, -0.45));
    assert!(top[0] > 230 && top[2] < 25, "{top:?}");
    assert!(bottom[2] > 230 && bottom[0] < 25, "{bottom:?}");
}

#[test]
fn mirror_draws_the_other_side_and_keeps_unflipped_shapes() {
    let env = Env::new("m11-mirror");
    cube(&env);
    let shapes = |flip: bool| {
        json!({"mirror": "x", "shapes": [
            {"id": "disc", "ellipse": {"size": [0.4, 0.4]}, "fill": "#FF0000"},
            {"ellipse": {"center": [-0.1, 0], "size": [0.1, 0.1]}, "fill": "#0000FF", "clip": "disc", "flip": flip}]})
    };
    decal(&env, shapes(true));
    assert_eq!(front(&env, 0.3, 0.2), BLUE);
    assert_eq!(front(&env, -0.3, 0.2), BLUE); // toward the middle on both sides
    decal(&env, shapes(false));
    assert_eq!(front(&env, 0.3, 0.2), BLUE);
    assert_eq!(front(&env, -0.3, 0.2), RED);
    assert_eq!(front(&env, -0.5, 0.2), BLUE); // on the left on both sides
}

#[test]
fn same_name_replaces_and_remove_restores_the_paint() {
    let env = Env::new("m11-replace");
    cube(&env);
    assert_eq!(decal(&env, json!({}))["replaced"], false);
    let r = decal(
        &env,
        json!({"shapes": [{"ellipse": {"size": [0.4, 0.2]}, "fill": "#0000FF"}]}),
    );
    assert_eq!(r["replaced"], true);
    assert_eq!(front(&env, 0.4, 0.2), BLUE);
    let l = env.call("list_decals", json!({"object": "o"})).json;
    assert_eq!(l["decals"].as_array().unwrap().len(), 1);
    assert_eq!(l["decals"][0]["name"], "dot");
    env.call("remove_decal", json!({"object": "o", "name": "dot"}));
    assert_eq!(front(&env, 0.4, 0.2), BASE);
    env.call("undo", json!({"object": "o"}));
    assert_eq!(front(&env, 0.4, 0.2), BLUE);
    let e = env.err("remove_decal", json!({"object": "o", "name": "nope"}));
    assert_eq!(e.code, ErrorCode::NotFound);
}

#[test]
fn drawings_follow_pivots_instances_and_joins() {
    let env = Env::new("m11-follow");
    cube(&env);
    decal(&env, json!({}));
    env.call(
        "set_pivot",
        json!({"object": "o", "node": "o", "position": {"point": [1, -1, 0.5]}}),
    );
    assert_eq!(front(&env, 0.4, 0.2), RED);

    env.call("instance_node", json!({"object": "o", "source": "o", "node": "copy", "parent": "o", "transform": {"position": [5, 0, 0]}}));
    env.call("make_unique", json!({"object": "o", "node": "copy"}));
    let n = [0.0, 0.0, 1.0];
    let (dx, node) = env
        .engine
        .read("o", |o| {
            let (a, b) = (o.find_node("o").unwrap(), o.find_node("copy").unwrap());
            let d = o.world_matrix(b).w_axis - o.world_matrix(a).w_axis;
            Ok(([d.x, d.y, d.z], "copy"))
        })
        .unwrap();
    let there = [0.4 + dx[0], 0.2 + dx[1], 1.0 + dx[2]];
    assert_eq!(color_at(&env, node, there, n), RED);

    env.call("join_nodes", json!({"object": "o", "target": "o"}));
    let l = env.call("list_decals", json!({"object": "o"})).json;
    let names: Vec<_> = l["decals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["dot", "dot_2"]);
    env.call(
        "unwrap",
        json!({"object": "o", "method": "box", "options": {"resolution": 1024}}),
    );
    assert_eq!(color_at(&env, "o", there, n), RED);
    assert_eq!(front(&env, 0.4, 0.2), RED);
}

#[test]
fn thin_shapes_warn_and_weights_give_more_pixels() {
    let env = Env::new("m11-weights");
    cube(&env);
    env.call("create_box", json!({"object": "o", "node": "big", "parent": "o", "size": [4, 4, 4], "center": [9, 0, 0]}));
    env.call("unwrap", json!({"object": "o", "method": "box"}));
    let line = json!({"shapes": [{"stroke": {"points": [[-0.1, 0], [0.1, 0]], "width": 0.008}, "fill": "#000000"}]});
    let before = decal(&env, line.clone());
    assert!(
        before["warnings"][0].as_str().unwrap().contains("weights"),
        "{before}"
    );
    let r = env
        .call(
            "pack_uvs",
            json!({"object": "o", "resolution": 1024, "weights": {"o": 4}}),
        )
        .json;
    let (base, node) = (
        r["px_per_m"].as_f64().unwrap(),
        r["weighted_px_per_m"]["o"].as_f64().unwrap(),
    );
    assert!((node / base - 4.0).abs() < 0.02, "{r}");
    assert_eq!(r["stats"]["overlapping_islands"], 0, "{r}");
    let after = decal(&env, line);
    let px = |v: &Value| v["size_px"][0].as_f64().unwrap();
    assert!(px(&after) > 1.5 * px(&before), "{before} {after}");
    let e = env.err("pack_uvs", json!({"object": "o", "weights": {"o": 0}}));
    assert_eq!(e.code, ErrorCode::InvalidArgument);
}

#[test]
fn bad_drawings_are_refused() {
    let env = Env::new("m11-errors");
    cube(&env);
    let call = |at: Value, shapes: Value| {
        env.err(
            "paint_decal",
            json!({"object": "o", "name": "x", "at": at, "shapes": shapes}),
        )
        .code
    };
    let ok = json!([{"ellipse": {"size": [1, 1]}, "fill": "#FF0000"}]);
    let at = json!({"point": [0, 0, 1]});
    // misses the surface; two anchors; no shape; two geometries; unknown clip; bad widths
    let miss = json!({"point": [9, 0, 1], "normal": [0, 0, 1]});
    assert_eq!(call(miss, ok.clone()), ErrorCode::GeometryError);
    for (a, s) in [
        (json!({"point": [0, 0, 1], "face": 0}), ok),
        (at.clone(), json!([])),
        (
            at.clone(),
            json!([{"ellipse": {"size": [1, 1]}, "polygon": {"points": [[0, 0], [1, 0], [0, 1]]}, "fill": "#FF0000"}]),
        ),
        (
            at.clone(),
            json!([{"ellipse": {"size": [1, 1]}, "fill": "#FF0000", "clip": "later"}]),
        ),
        (
            at,
            json!([{"stroke": {"points": [[0, 0], [1, 0]], "widths": [0.1]}, "fill": "#FF0000"}]),
        ),
    ] {
        assert_eq!(call(a, s), ErrorCode::InvalidArgument);
    }
    env.call("set_paint_mode", json!({"object": "o", "mode": "palette"}));
    let e = env.err(
        "paint_decal",
        json!({"object": "o", "name": "x", "at": {"face": 0}, "shapes": [{"ellipse": {"size": [1, 1]}, "fill": "#FF0000"}]}),
    );
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
}
