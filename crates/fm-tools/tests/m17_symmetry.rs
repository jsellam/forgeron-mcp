//! M17: drawings on symmetric models.

mod common;
use common::*;
use fm_paint::relief::HeightField;
use fm_scene::Object;
use fm_scene::decal::{Decal, DecalGeom};
use fm_scene::paint::{MapSet, Texture};
use fm_tools::ErrorCode;
use glam::{Vec2, Vec3};
use serde_json::{Value, json};
use std::sync::Arc;

const RES: u32 = 256;

/// A 1 m plate in the middle of the ground, facing up, with a texture of its own.
fn plate(name: &str, maps: &str) -> Env {
    let env = Env::new(&format!("m17-{name}"));
    env.call("create_object", json!({"object": "o"}));
    env.call("create_plane", json!({"object": "o", "size": [1, 1]}));
    env.call("unwrap", json!({"object": "o", "method": "planar"}));
    texture(&env, maps);
    env
}

fn texture(env: &Env, maps: &str) {
    env.call(
        "set_paint_mode",
        json!({"object": "o", "mode": "texture", "resolution": RES, "maps": maps}),
    );
    env.call(
        "paint_faces",
        json!({"object": "o", "selector": {"all": true}, "color": "#808080"}),
    );
}

fn read<R>(env: &Env, f: impl FnOnce(&Object) -> R) -> R {
    env.engine.read("o", |o| Ok(f(o))).unwrap()
}

/// A drawing in the middle of the plate: x right, y towards -Z.
fn args(shapes: Value, extra: Value) -> Value {
    let mut a = json!({"object": "o", "name": "d", "shapes": shapes,
                       "at": {"point": [0, 0, 0], "normal": [0, 1, 0]}});
    let fields = extra.as_object().unwrap().clone();
    a.as_object_mut().unwrap().extend(fields);
    a
}

fn draw(env: &Env, shapes: Value, extra: Value) -> Value {
    env.call("paint_decal", args(shapes, extra)).json
}

/// The same with `symmetric` x, which is not refused.
fn whole(env: &Env, shapes: Value) -> Decal {
    let r = draw(env, shapes, json!({"symmetric": "x"}));
    assert_eq!(r["symmetric"], "x", "{r}");
    assert_eq!(r["mirrored"], false, "{r}");
    assert!(listed(env).contains(&json!("x")), "{r}");
    decals(env).remove(0)
}

/// The axes that list_decals gives as those of the drawing's symmetry.
fn listed(env: &Env) -> Vec<Value> {
    let l = env.call("list_decals", json!({"object": "o"})).json;
    let axes = l["decals"][0]["symmetric"].as_array();
    axes.cloned().unwrap_or_default()
}

fn refused(env: &Env, shapes: Value, extra: Value) -> String {
    let e = env.err("paint_decal", args(shapes, extra));
    assert_eq!(e.code, ErrorCode::InvalidArgument, "{e:?}");
    format!("{} / {}", e.message, e.hint.unwrap_or_default())
}

fn decals(env: &Env) -> Vec<Decal> {
    read(env, |o| o.state.paint.decals.clone())
}

/// Height and color of the plate at this place, on the face that is there.
fn at(o: &Object, x: f32, z: f32) -> (f32, [u8; 4]) {
    let p = Vec3::new(x, 0.0, z);
    let (id, mesh) = o.state.meshes.iter().next().unwrap();
    let faces = mesh.faces().filter(|(_, f)| {
        let (lo, hi) = mesh
            .face_points(f)
            .iter()
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), q| {
                (lo.min(*q), hi.max(*q))
            });
        p.cmpge(lo - 1e-6).all() && p.cmple(hi + 1e-6).all()
    });
    let (f, face) = faces.last().unwrap();
    let height = HeightField::new(o, *id).at(f, p).local;
    let maps = fm_paint::baked_maps(o);
    (
        height,
        maps.color.sample_nearest(mesh.uv_at(face, p).unwrap()),
    )
}

/// Places of the plate, off the plane x = 0.
fn places() -> impl Iterator<Item = (f32, f32)> {
    (0..600).map(|i| {
        (
            (i % 20) as f32 * 0.0211 + 0.0021,
            (i / 20) as f32 * 0.0301 - 0.44,
        )
    })
}

/// The two sides are the same. Returns how many places are drawn on, on one side.
#[track_caller]
fn assert_symmetric(env: &Env) -> usize {
    read(env, |o| {
        let mut n = 0;
        for (x, z) in places() {
            let (a, b) = (at(o, x, z), at(o, -x, z));
            assert!((a.0 - b.0).abs() < 1e-6, "{x} {z}: {a:?} {b:?}");
            n += (a.0 != 0.0) as usize;
        }
        n
    })
}

/// The heights of two drawings, `d` now and `b`, are the same.
#[track_caller]
fn assert_draws(env: &Env, half: Value, full: Value) {
    let heights = |env: &Env| {
        read(env, |o| -> Vec<f32> {
            places()
                .flat_map(|(x, z)| [at(o, x, z).0, at(o, -x, z).0])
                .collect()
        })
    };
    whole(env, half);
    let got = heights(env);
    draw(env, full, json!({}));
    let want = heights(env);
    assert!(want.iter().filter(|h| **h != 0.0).count() > 20);
    for (g, w) in got.iter().zip(&want) {
        assert!((g - w).abs() < 1e-6, "{g} {w}");
    }
}

fn shape(geom: Value) -> Value {
    let mut s = json!({"fill": "#000000", "height": -0.02, "bevel": 0.03});
    s.as_object_mut()
        .unwrap()
        .extend(geom.as_object().unwrap().clone());
    s
}

fn polygon(points: Value) -> Value {
    shape(json!({"polygon": {"points": points}}))
}

fn stroke(points: Value) -> Value {
    shape(json!({"stroke": {"points": points, "width": 0.08, "smooth": false}}))
}

#[test]
fn half_an_outline_becomes_one_shape() {
    let env = plate("outline", "pbr");
    let half = json!([[0, -0.2], [0.3, -0.2], [0.3, 0.1], [0, 0.2]]);
    draw(&env, json!([polygon(half.clone())]), json!({}));
    assert_eq!(listed(&env), [] as [Value; 0]);
    // With `mirror`, the slope of the bevel comes up to the surface on the plane.
    draw(&env, json!([polygon(half.clone())]), json!({"mirror": "x"}));
    assert_eq!(read(&env, |o| at(o, 0.0, 0.0).0), 0.0);

    let d = whole(&env, json!([polygon(half.clone())]));
    assert_eq!((d.shapes.len(), d.mirrored), (1, None));
    let (h, c) = read(&env, |o| at(o, 0.0, 0.0));
    assert_eq!((h, c), (-0.02, [0, 0, 0, 255]));
    let full = json!([[-0.3, -0.2], [0.3, -0.2], [0.3, 0.1], [0, 0.2], [-0.3, 0.1]]);
    assert_draws(&env, json!([polygon(half)]), json!([polygon(full.clone())]));
    // The other half, from another point, with points on the plane by 2 mm and one more there.
    let other = json!([
        [-0.3, 0.1],
        [-0.3, -0.2],
        [0.002, -0.2],
        [0, 0],
        [-0.002, 0.2]
    ]);
    assert_draws(
        &env,
        json!([polygon(other)]),
        json!([polygon(full.clone())]),
    );
    // The whole outline.
    assert_draws(
        &env,
        json!([polygon(full.clone())]),
        json!([polygon(full.clone())]),
    );
    // Rounded: as the whole outline is, not as the half is.
    let smooth = |points: &Value| {
        json!([shape(
            json!({"polygon": {"points": points, "smooth": true}})
        )])
    };
    let half = json!([[0, -0.2], [0.3, -0.2], [0.3, 0.1], [0, 0.2]]);
    let full = json!([
        [0, -0.2],
        [0.3, -0.2],
        [0.3, 0.1],
        [0, 0.2],
        [-0.3, 0.1],
        [-0.3, -0.2]
    ]);
    assert_draws(&env, smooth(&half), smooth(&full));
    // Off the plane: two shapes.
    let d = whole(
        &env,
        json!([polygon(json!([[0.1, 0], [0.3, 0], [0.3, 0.2]]))]),
    );
    assert_eq!(d.shapes.len(), 2);
    assert!(assert_symmetric(&env) > 10);
}

#[test]
fn a_line_goes_on_across_the_plane() {
    let env = plate("line", "pbr");
    let one = |half: Value, full: Value, closed: bool| {
        let d = whole(&env, json!([half.clone()]));
        assert_eq!(d.shapes.len(), 1, "{half}");
        let DecalGeom::Stroke { points } = &d.shapes[0].geom else {
            panic!("{d:?}")
        };
        assert_eq!(points[0] == points[points.len() - 1], closed, "{half}");
        assert_draws(&env, json!([half]), json!([full]));
        assert_symmetric(&env);
    };
    // Ending on the plane, then beginning there.
    let full = stroke(json!([[-0.3, 0.2], [0, 0], [0.3, 0.2]]));
    one(stroke(json!([[0.3, 0.2], [0, 0]])), full.clone(), false);
    one(stroke(json!([[0.001, 0], [0.3, 0.2]])), full.clone(), false);
    one(full.clone(), full, false);
    // Both ends: a ring.
    let ring = json!([
        [0, 0.2],
        [0.3, 0.2],
        [0.3, -0.2],
        [0, -0.2],
        [-0.3, -0.2],
        [-0.3, 0.2],
        [0, 0.2]
    ]);
    one(
        stroke(json!([[0, 0.2], [0.3, 0.2], [0.3, -0.2], [0, -0.2]])),
        stroke(ring.clone()),
        true,
    );
    one(stroke(ring.clone()), stroke(ring), true);
    // Along the plane.
    let along = stroke(json!([[0, 0.3], [0, -0.3]]));
    one(along.clone(), along, false);
    // Widths and the curve go on too.
    let brush = |points: Value, widths: Value| {
        shape(json!({"stroke": {"points": points, "widths": widths}}))
    };
    one(
        brush(
            json!([[0, 0.1], [0.2, 0.1], [0.3, -0.2]]),
            json!([0.1, 0.06, 0.02]),
        ),
        brush(
            json!([[-0.3, -0.2], [-0.2, 0.1], [0, 0.1], [0.2, 0.1], [0.3, -0.2]]),
            json!([0.02, 0.06, 0.1, 0.06, 0.02]),
        ),
        false,
    );
    // Off the plane, though it is wide enough to reach it: two lines, one relief.
    let d = whole(&env, json!([stroke(json!([[0.02, 0.1], [0.3, 0.1]]))]));
    assert_eq!(d.shapes.len(), 2);
    assert_symmetric(&env);
    assert_eq!(
        read(&env, |o| at(o, 0.0, -0.1).0),
        -0.02
            * read(&env, |_| {
                // 2 cm inside the round end of radius 4 cm, over a smoothstep of 3 cm.
                fm_paint::relief::curve(Default::default(), 0.02 / 0.03)
            })
    );
}

#[test]
fn ellipses_are_drawn_once_or_twice() {
    let env = plate("ellipse", "pbr");
    let ellipse = |center: Value, size: Value, turn: f32| {
        shape(json!({"ellipse": {"center": center, "size": size, "rotation_deg": turn}}))
    };
    for (s, n) in [
        (ellipse(json!([0, 0.1]), json!([0.4, 0.2]), 0.0), 1),
        (ellipse(json!([0.001, 0]), json!([0.4, 0.2]), 90.0), 1),
        (ellipse(json!([0, 0]), json!([0.3, 0.3]), 30.0), 1),
        (ellipse(json!([0, 0]), json!([0.4, 0.2]), 30.0), 2),
        (ellipse(json!([-0.25, 0]), json!([0.3, 0.1]), 30.0), 2),
    ] {
        let d = whole(&env, json!([s.clone()]));
        assert_eq!(d.shapes.len(), n, "{s}");
        assert!(assert_symmetric(&env) > 10, "{s}");
    }
}

#[test]
fn clips_go_with_their_side() {
    let env = plate("clip", "pbr");
    let eye = json!({"id": "eye", "ellipse": {"center": [0.2, 0], "size": [0.2, 0.2]}, "fill": "#FF0000"});
    let mut pupil =
        shape(json!({"ellipse": {"center": [0.25, 0], "size": [0.14, 0.14]}, "clip": "eye"}));
    pupil["fill"] = json!({"gradient": ["#000000", "#0000FF"], "angle_deg": 0});
    // One bar across both eyes, which only shows in them, then one across a disc of its own.
    let mut bar = stroke(json!([[0, 0], [0.4, 0]]));
    bar["clip"] = json!("eye");
    let disc = json!({"id": "disc", "ellipse": {"center": [0, -0.3], "size": [0.2, 0.2]}, "fill": "#00FF00"});
    let mut cut = stroke(json!([[0, -0.3], [0.4, -0.3]]));
    cut["clip"] = json!("disc");
    let d = whole(&env, json!([eye, pupil, bar, disc, cut]));
    let clips: Vec<_> = d.shapes.iter().map(|s| s.clip).collect();
    let (a, b) = (Some(0), Some(1));
    assert_eq!(clips, [None, None, a, b, a, b, None, Some(6)]);
    assert_symmetric(&env);
    let h = |x, y: f32| read(&env, |o| at(o, x, -y).0);
    assert_eq!(
        (h(0.0, 0.0), h(0.2, 0.0), h(-0.2, 0.0)),
        (0.0, -0.02, -0.02)
    );
    assert_eq!((h(0.0, -0.3), h(0.2, -0.3)), (-0.02, 0.0));
    // The gradients are each other's image, seen on a flat pupil.
    let c = |x| read(&env, |o| at(o, x, -0.06).1);
    assert!(
        c(0.25)[2].abs_diff(c(-0.25)[2]) < 6,
        "{:?} {:?}",
        c(0.25),
        c(-0.25)
    );
}

#[test]
fn any_direction_of_the_drawing_works() {
    let env = plate("up", "pbr");
    for deg in [0.0f32, 30.0, 45.0, 90.0, 135.0, 180.0, 200.0, -90.0, 359.99] {
        let (s, c) = deg.to_radians().sin_cos();
        // y of the drawing, then x, in (x, z) of the plate.
        let (up, right) = (Vec2::new(s, -c), Vec2::new(c, s));
        let p = |x: f32, z: f32| {
            let p = Vec2::new(x, z);
            json!([p.dot(right), p.dot(up)])
        };
        let shapes = json!([
            polygon(json!([
                p(0.0, -0.1),
                p(0.2, -0.1),
                p(0.2, 0.1),
                p(0.0, 0.2)
            ])),
            stroke(json!([p(0.0, -0.3), p(0.3, -0.25)])),
            stroke(json!([p(0.3, 0.3), p(0.4, 0.0)])),
            shape(
                json!({"ellipse": {"center": p(0.2, 0.35), "size": [0.2, 0.1], "rotation_deg": 20}})
            ),
        ]);
        // The anchor is off the plane and the normal leans: both go to it.
        let r = draw(
            &env,
            shapes,
            json!({"symmetric": "x", "at": {"point": [0.1, 0.2, 0], "normal": [0.4, 1, 0], "up": [up.x, 0, up.y]}}),
        );
        assert_eq!(r["shapes"], 6, "{r}");
        assert!(r["warnings"].to_string().contains("moved onto it"), "{r}");
        assert!(assert_symmetric(&env) > 60, "{deg}");
        let h = read(&env, |o| (at(o, 0.0, 0.0).0, at(o, 0.0, -0.3).0));
        assert_eq!(h, (-0.02, -0.02), "{deg}");
    }
}

#[test]
fn the_plane_is_the_one_of_the_node() {
    let env = plate("node", "pbr");
    env.call(
        "set_transform",
        json!({"object": "o", "node": "o", "position": [3, 1, 2], "rotation_deg": [20, 50, 70], "scale": [2, 1, 0.5]}),
    );
    let half = json!([polygon(json!([
        [0, -0.1],
        [0.3, -0.1],
        [0.3, 0.1],
        [0, 0.1]
    ]))]);
    for at in [
        json!({"point": [0, 0, 0], "normal": [0, 1, 0], "space": "local", "up": [0, 0, -1]}),
        json!({"point": [0.1, 0.05, 0], "space": "local", "up": [0, 0, 1]}),
        json!({"face": 0, "up": [0, 0, -1], "space": "local"}),
    ] {
        let r = draw(
            &env,
            half.clone(),
            json!({"symmetric": "x", "at": at, "depth": 0.5}),
        );
        assert_eq!(r["shapes"], 1, "{r}");
        assert!(assert_symmetric(&env) > 20, "{at}");
    }
    // Under a node that is stretched, a turned one is skewed: it has no mirror image.
    env.call(
        "add_node",
        json!({"object": "o", "node": "arm", "parent": "o"}),
    );
    env.call(
        "create_plane",
        json!({"object": "o", "node": "skewed", "parent": "arm", "size": [1, 1]}),
    );
    env.call(
        "set_transform",
        json!({"object": "o", "node": "skewed", "rotation_deg": [0, 30, 0]}),
    );
    let mut a = args(
        half,
        json!({"symmetric": "x", "node": "skewed", "at": {"point": [0, 0, 0], "space": "local"}}),
    );
    let e = env.err("paint_decal", a.clone());
    assert_eq!(e.code, ErrorCode::GeometryError);
    assert!(e.message.contains("skewed"), "{e:?}");
    a["symmetric"] = Value::Null;
    env.call("paint_decal", a);
}

#[test]
fn what_cannot_be_completed_is_refused() {
    let env = plate("refused", "pbr");
    let half = json!([polygon(json!([
        [0, -0.1],
        [0.3, -0.1],
        [0.3, 0.1],
        [0, 0.1]
    ]))]);
    let sym = || json!({"symmetric": "x"});
    let says = |shapes: Value, extra: Value, what: &str| {
        let e = refused(&env, shapes, extra);
        assert!(e.contains(what), "{e}");
    };
    says(
        half.clone(),
        json!({"symmetric": "x", "mirror": "x"}),
        "not both",
    );
    // The plate lies in the plane y = 0.
    says(half.clone(), json!({"symmetric": "y"}), "normal");
    let mut unflipped = half.clone();
    unflipped[0]["flip"] = json!(false);
    says(unflipped, sym(), "flip");
    // Both sides, a hole, and nothing but the plane.
    let one_half = "one half only";
    says(
        json!([polygon(json!([[-0.1, 0], [0.3, 0], [0.3, 0.1]]))]),
        sym(),
        one_half,
    );
    says(
        json!([stroke(json!([[-0.1, 0], [0.3, 0.1]]))]),
        sym(),
        one_half,
    );
    let c = json!([
        [0, 0.3],
        [0.3, 0.3],
        [0.3, -0.3],
        [0, -0.3],
        [0, -0.2],
        [0.2, -0.2],
        [0.2, 0.2],
        [0, 0.2]
    ]);
    says(json!([polygon(c)]), sym(), "hole");
    says(
        json!([polygon(json!([[0, 0], [0, 0.1], [0, 0.2]]))]),
        sym(),
        "all its points",
    );
    // Colors that would not be the same on both sides, or painted twice.
    let mut across = half.clone();
    across[0]["fill"] = json!({"gradient": ["#FF0000", "#0000FF"], "angle_deg": 0});
    says(across.clone(), sym(), "gradient");
    across[0]["fill"]["gradient"] = json!(["#FF0000", "#0000FF", "#FF0000"]);
    whole(&env, across.clone());
    across[0]["fill"] = json!({"gradient": ["#FF0000", "#0000FF"]});
    whole(&env, across.clone());
    across[0]["fill"] = json!({"radial": ["#FF0000", "#0000FF"]});
    whole(&env, across);
    let near = |extra: Value| {
        let mut s = shape(json!({"ellipse": {"center": [0.1, 0], "size": [0.3, 0.1]}}));
        s.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!([s])
    };
    whole(&env, near(json!({})));
    says(near(json!({"opacity": 0.5})), sym(), "painted twice");
    says(near(json!({"softness": 0.01})), sym(), "painted twice");
    says(near(json!({"fill": "#FF000080"})), sym(), "painted twice");
    // Not refused where the two do not meet.
    let mut far = near(json!({"opacity": 0.5}));
    far[0]["ellipse"]["center"] = json!([0.2, 0]);
    whole(&env, far);
}

#[test]
fn an_image_is_taken_as_it_is() {
    let env = plate("image", "pbr");
    let mut bytes = Vec::new();
    let mut enc = png::Encoder::new(&mut bytes, 2, 1);
    enc.set_color(png::ColorType::Grayscale);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&[0, 255]).unwrap();
    w.finish().unwrap();
    std::fs::write(env.engine.project_dir().join("logo.png"), bytes).unwrap();
    let image = json!([shape(
        json!({"image": {"path": "logo.png", "size": [0.4, 0.4]}})
    )]);
    let r = draw(&env, image.clone(), json!({"symmetric": "x"}));
    assert_eq!(r["shapes"], 1, "{r}");
    // Its pixels tell that it is not symmetric, except from top to bottom.
    assert_eq!(listed(&env), ["z"]);
    let off = json!({"symmetric": "x", "at": {"point": [0.2, 0, 0]}});
    let e = refused(&env, image.clone(), off);
    assert!(e.contains("`mirror`"), "{e}");
    // In each shape of a pair, it is one image, listed once.
    let mut clipped = json!([{"id": "eye", "ellipse": {"center": [0.1, 0], "size": [0.1, 0.1]}, "fill": "#FF0000"}, image[0]]);
    clipped[1]["clip"] = json!("eye");
    let r = draw(&env, clipped, json!({"symmetric": "x"}));
    assert_eq!(r["images"].as_array().unwrap().len(), 1, "{r}");
    let shown = |s: &fm_scene::decal::DecalShape| matches!(s.geom, DecalGeom::Image { image, .. } if image != 0);
    assert_eq!(
        decals(&env)[0].shapes.iter().filter(|s| shown(s)).count(),
        2
    );
}

#[test]
fn a_full_drawing_is_saved() {
    let env = plate("full", "color");
    let dot = |i: usize| {
        let center = [0.05 + (i % 8) as f32 * 0.05, (i / 8) as f32 * 0.05 - 0.2];
        json!({"ellipse": {"center": center, "size": [0.02, 0.02]}, "fill": "#000000"})
    };
    let d = whole(&env, (0..64).map(dot).collect());
    assert_eq!(d.shapes.len(), 128);
    let bytes = read(&env, |o| fm_tools::store::encode(o).unwrap());
    let back = fm_tools::store::decode(&bytes, "o").unwrap();
    assert_eq!(back.state.paint.decals, [d]);
    let e = refused(&env, (0..65).map(dot).collect(), json!({"symmetric": "x"}));
    assert!(e.contains("64"), "{e}");
}

// ---------------------------------------------------------------- mirrored meshes

/// The half of the plate where x is below 0, or its quarter where z is below 0 too.
fn half_plate(name: &str, maps: &str, quarter: bool) -> Env {
    let (depth, z) = if quarter { (0.5, -0.25) } else { (1.0, 0.0) };
    piece(name, maps, [0.5, depth], [-0.25, 0.0, z])
}

/// The half where z is below 0: y is above 0 in the drawings.
fn back_plate(name: &str, maps: &str) -> Env {
    piece(name, maps, [1.0, 0.5], [0.0, 0.0, -0.25])
}

fn piece(name: &str, maps: &str, size: [f32; 2], center: [f32; 3]) -> Env {
    let env = Env::new(&format!("m17-{name}"));
    env.call("create_object", json!({"object": "o"}));
    env.call(
        "create_plane",
        json!({"object": "o", "size": size, "center": center}),
    );
    env.call("unwrap", json!({"object": "o", "method": "planar"}));
    texture(&env, maps);
    env
}

fn maps(env: &Env) -> Arc<MapSet> {
    read(env, fm_paint::baked_maps)
}

/// The largest difference of a channel between two textures.
fn difference(a: &Option<Arc<Texture>>, b: &Option<Arc<Texture>>) -> u8 {
    let (Some(a), Some(b)) = (a, b) else {
        assert_eq!(a.is_some(), b.is_some(), "a map comes or goes");
        return 0;
    };
    let texels = a.rgba.iter().flatten().zip(b.rgba.iter().flatten());
    texels.map(|(x, y)| x.abs_diff(*y)).max().unwrap()
}

/// The same for two sets of maps: all of them but the normal map, then that one.
fn differences(a: &MapSet, b: &MapSet) -> (u8, u8) {
    let paint = [
        difference(&Some(a.color.clone()), &Some(b.color.clone())),
        difference(&a.orm, &b.orm),
        difference(&a.emissive, &b.emissive),
    ];
    let normal = difference(&a.normal, &b.normal);
    (paint.into_iter().max().unwrap(), normal)
}

/// The texels are those of before, within rounding.
#[track_caller]
fn assert_same(env: &Env, before: &MapSet) {
    let d = differences(before, &maps(env));
    assert!(d.0 <= 1 && d.1 <= 1, "{d:?}");
}

fn mirror(env: &Env, extra: Value) -> Value {
    let mut a = json!({"object": "o", "axis": "x"});
    a.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    env.call("mirror", a).json
}

/// Shapes with all that a shape can set, at `x` or ending there.
fn rich(x: f32) -> Value {
    json!([
        {"id": "a", "polygon": {"points": [[x, -0.2], [x, 0.2], [x - 0.2, 0.2], [x - 0.15, -0.2]]},
         "fill": {"gradient": ["#FF0000", "#0000FF"], "angle_deg": 20}, "opacity": 0.7,
         "height": -0.02, "bevel": 0.03, "metallic": 1, "roughness": 0.2},
        {"polygon": {"points": [[x, -0.05], [x, 0.05], [x - 0.3, 0.05]]}, "clip": "a", "softness": 0.02,
         "fill": "#00FF00", "emissive": "#FFFF00", "height": 0.01},
        {"stroke": {"points": [[x, 0.1], [x - 0.1, -0.1]], "width": 0.03}, "fill": "#FFFFFF80", "height": -0.02},
    ])
}

#[test]
fn mirror_keeps_the_drawings_of_the_first_half() {
    for kind in ["pbr", "color"] {
        for (x, name) in [(-0.05, "away"), (0.0, "ends")] {
            let env = half_plate(&format!("mirror-{name}-{kind}"), kind, false);
            let mut shapes = rich(x);
            if name == "ends" {
                // Without the line, whose round end goes over the plane.
                shapes.as_array_mut().unwrap().pop();
            }
            draw(&env, shapes, json!({}));
            let (drawn, before) = (decals(&env), maps(&env));
            let r = mirror(&env, json!({}));
            assert_eq!(r["drawings_mirrored"], json!([{"name": "d"}]), "{r}");
            assert!(r.get("warnings").is_none(), "{r}");
            assert!(assert_symmetric(&env) > 20 || kind == "color");
            if name == "away" {
                assert_same(&env, &before);
            } else {
                // The slope of the texels on the plane is measured across it, where the
                // surface now goes on.
                let after = maps(&env);
                let d = differences(&before, &after);
                assert!(d.0 <= 1 && d.1 <= 6, "{kind}: {d:?}");
                read(&env, |o| {
                    let mesh = o.state.meshes.values().next().unwrap();
                    let face = mesh.face(mesh.face_ids()[0]).unwrap();
                    let (Some(a), Some(b)) = (&before.normal, &after.normal) else {
                        return;
                    };
                    for (x, z) in places() {
                        let uv = mesh.uv_at(face, Vec3::new(-x - 0.006, 0.0, z)).unwrap();
                        let (a, b) = (a.sample_nearest(uv), b.sample_nearest(uv));
                        assert!((0..4).all(|k| a[k].abs_diff(b[k]) <= 1), "{x} {z}");
                    }
                });
            }
            env.call("undo", json!({"object": "o"}));
            assert_eq!(decals(&env), drawn);
        }
    }
}

#[test]
fn a_drawing_across_the_plane_says_so() {
    let env = half_plate("mirror-cross", "pbr", false);
    draw(&env, rich(0.05), json!({}));
    let r = mirror(&env, json!({}));
    assert_eq!(r["drawings_mirrored"], json!([{"name": "d"}]), "{r}");
    let w = r["warnings"][0].as_str().unwrap();
    assert!(w.contains("'d'") && w.contains("`symmetric`"), "{w}");
    assert_symmetric(&env);
}

#[test]
fn mirror_follows_the_plane_of_the_world() {
    for (turn, normal) in [(90, 1), (20, 40)] {
        let env = half_plate(&format!("mirror-world-{turn}"), "pbr", false);
        env.call(
            "set_transform",
            json!({"object": "o", "node": "o", "position": [-0.6, 0.3, 0], "rotation_deg": [0, turn, 0]}),
        );
        // Not where the shapes of `args` are: the node has moved.
        let at = json!({"point": [-0.25, 0, 0], "normal": [0, 1, 0], "space": "local"});
        draw(&env, rich(0.05), json!({"at": at}));
        let before = maps(&env);
        let r = mirror(&env, json!({"space": "world"}));
        assert_eq!(r["drawings_mirrored"], json!([{"name": "d"}]), "{r}");
        // Slopes are measured along two directions of the space of the node. Across an oblique
        // plane, the image has others: a little more or less on the borders of a bevel.
        let d = differences(&before, &maps(&env));
        assert!(d.0 <= 1 && d.1 <= normal, "{turn}: {d:?}");
    }
}

#[test]
fn mirror_leaves_alone_what_is_symmetric_or_elsewhere() {
    let env = half_plate("mirror-sym", "pbr", false);
    let mut half = polygon(json!([[0, -0.2], [-0.3, -0.2], [-0.3, 0.1], [0, 0.2]]));
    half["opacity"] = json!(0.5);
    whole(&env, json!([half]));
    let (drawn, before) = (decals(&env), maps(&env));
    let r = mirror(&env, json!({}));
    assert!(r.get("drawings_mirrored").is_none(), "{r}");
    assert_eq!(decals(&env), drawn);
    assert_same(&env, &before);
    assert!(assert_symmetric(&env) > 20);

    // Drawn on both sides already.
    let env = half_plate("mirror-both", "pbr", false);
    draw(&env, rich(-0.05), json!({"mirror": "x"}));
    let (drawn, before) = (decals(&env), maps(&env));
    let r = mirror(&env, json!({}));
    assert!(r.get("drawings_mirrored").is_none(), "{r}");
    assert_eq!(decals(&env), drawn);
    assert_same(&env, &before);

    // With shapes that kept their side in the copy: they cannot, on the same texels.
    let env = half_plate("mirror-flip", "pbr", false);
    let light =
        |x: f32| json!({"ellipse": {"center": [x, 0], "size": [0.1, 0.1]}, "fill": "#FFFFFF"});
    let mut shapes = json!([light(-0.25), light(-0.2)]);
    shapes[0]["ellipse"]["size"] = json!([0.3, 0.3]);
    shapes[0]["fill"] = json!("#000000");
    shapes[0]["id"] = json!("eye");
    shapes[1]["clip"] = json!("eye");
    shapes[1]["flip"] = json!(false);
    draw(&env, shapes, json!({"mirror": "x"}));
    let before = maps(&env);
    let r = mirror(&env, json!({}));
    assert!(r["warnings"][0].as_str().unwrap().contains("flip"), "{r}");
    assert_same(&env, &before);

    // Past the end of the plate, and on its other side.
    let env = half_plate("mirror-out", "pbr", false);
    let at = json!({"point": [-0.25, 0, 0], "normal": [0, 1, 0]});
    let mut dot = shape(json!({"ellipse": {"center": [-0.6, 0], "size": [0.2, 0.2]}}));
    draw(&env, json!([dot.clone()]), json!({"at": at}));
    dot["ellipse"]["center"] = json!([0, 0]);
    draw(
        &env,
        json!([dot]),
        json!({"at": at, "name": "low", "depth": 0.01}),
    );
    env.call(
        "move",
        json!({"object": "o", "selector": {"all": true}, "offset": [0, 0.1, 0]}),
    );
    let r = mirror(&env, json!({}));
    assert!(r.get("drawings_mirrored").is_none(), "{r}");
    assert!(decals(&env).iter().all(|d| d.mirrored.is_none()));
}

#[test]
fn a_second_plane_makes_four_images() {
    let env = half_plate("mirror-four", "pbr", true);
    let mark = json!([polygon(json!([[-0.3, 0.1], [-0.1, 0.1], [-0.1, 0.3]]))]);
    draw(&env, mark.clone(), json!({}));
    let before = maps(&env);
    // The first copy comes from paint_decal: the mesh has only one quarter.
    draw(&env, mark, json!({"mirror": "z"}));
    let r = mirror(&env, json!({}));
    assert_eq!(
        r["drawings_mirrored"],
        json!([{"name": "d", "added": "d_mirror"}]),
        "{r}"
    );
    let r = env.call("mirror", json!({"object": "o", "axis": "z"})).json;
    assert!(r.get("drawings_mirrored").is_none(), "{r}");
    assert_eq!(decals(&env).len(), 2);
    assert_same(&env, &before);
    for (x, z) in [(-0.15, -0.15), (0.15, -0.15), (-0.15, 0.15), (0.15, 0.15)] {
        assert_eq!(read(&env, |o| at(o, x, z).0), -0.02, "{x} {z}");
    }

    // A name that is taken, and one as long as names are.
    let env = half_plate("mirror-names", "pbr", false);
    let mark = json!([polygon(json!([[-0.3, 0.1], [-0.1, 0.1], [-0.1, 0.3]]))]);
    let long = "n".repeat(64);
    for (name, across) in [("d", "z"), ("d_mirror", "x"), (&long, "z")] {
        draw(&env, mark.clone(), json!({"name": name, "mirror": across}));
    }
    let r = mirror(&env, json!({}));
    let added = |k: usize| {
        r["drawings_mirrored"][k]["added"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(added(0), "d_mirror_2", "{r}");
    assert_eq!(added(1), format!("{}_mirror", "n".repeat(57)), "{r}");
    // An object that is full refuses, and nothing has changed.
    env.call("undo", json!({"object": "o"}));
    let n = decals(&env).len();
    for i in n..255 {
        draw(&env, mark.clone(), json!({"name": format!("x{i}")}));
    }
    let faces = read(&env, Object::face_count);
    let e = env.err("mirror", json!({"object": "o", "axis": "x"}));
    assert!(e.message.contains("256"), "{e:?}");
    assert_eq!(
        (decals(&env).len(), read(&env, Object::face_count)),
        (255, faces)
    );
}

/// The plane of the world is a diagonal of the plate, and the drawing is symmetric across it. Its
/// copy is across the plane of the node, at another angle.
#[test]
fn a_copy_at_another_angle_does_not_double_a_symmetric_drawing() {
    let disc = json!([{"ellipse": {"center": [0, 0], "size": [0.2, 0.2]}, "fill": "#FF0000",
        "opacity": 0.5, "height": -0.02}]);
    for whole in [false, true] {
        let env = half_plate(&format!("mirror-angle-{whole}"), "pbr", false);
        if whole {
            // The copy reaches the plate too, so it needs an image.
            env.call("mirror", json!({"object": "o", "axis": "x"}));
            env.call("unwrap", json!({"object": "o", "method": "planar"}));
        }
        env.call(
            "set_transform",
            json!({"object": "o", "node": "o", "rotation_deg": [0, 45, 0]}),
        );
        // A point of the diagonal, in the space of the node.
        let on_plane = |z: f32| {
            read(&env, |o| o.world_matrix(o.root()))
                .transform_point3(Vec3::new(-0.2, 0.0, z))
                .x
        };
        let z = if on_plane(0.2).abs() < 1e-4 {
            0.2
        } else {
            -0.2
        };
        assert!(on_plane(z).abs() < 1e-4);
        let place = json!({"point": [-0.2, 0, z], "normal": [0, 1, 0], "space": "local"});
        draw(&env, disc.clone(), json!({"at": place, "mirror": "x"}));
        let r = mirror(&env, json!({"space": "world"}));
        let all = decals(&env);
        if whole {
            assert_eq!(
                r["drawings_mirrored"],
                json!([{"name": "d", "added": "d_mirror"}]),
                "{r}"
            );
            assert_eq!(all.len(), 2);
            assert!(
                all[1].mirrored.is_none(),
                "the disc on the plane is drawn twice"
            );
        } else {
            assert!(r.get("drawings_mirrored").is_none(), "{r}");
            assert_eq!(all.len(), 1);
        }
        let height = read(&env, |o| at(o, -0.2, z).0);
        assert!((height + 0.02).abs() < 1e-6, "{height}");
    }
}

#[test]
fn joining_a_mirrored_instance_is_the_same() {
    // Drawn on one half, ending on the plane, then across it; not opaque, to see it doubled.
    let mut half = polygon(json!([[0, -0.2], [-0.3, -0.2], [-0.3, 0.1], [0, 0.2]]));
    half["opacity"] = json!(0.5);
    for (shapes, extra, ends) in [
        (rich(-0.05), json!({}), false),
        (json!([half.clone()]), json!({}), true),
        (json!([half]), json!({"symmetric": "x"}), false),
    ] {
        let env = half_plate("join", "pbr", false);
        draw(&env, shapes, extra);
        let before = maps(&env);
        env.call(
            "instance_node",
            json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"scale": [-1, 1, 1]}}),
        );
        let r = env
            .call("join_nodes", json!({"object": "o", "target": "o"}))
            .json;
        let all = decals(&env);
        assert_eq!(all.len(), 1, "{r}");
        assert_symmetric(&env);
        let d = differences(&before, &maps(&env));
        assert!(d.0 <= 1 && d.1 <= if ends { 6 } else { 1 }, "{d:?}");
        // As `mirror` does it.
        env.call("undo", json!({"object": "o"}));
        env.call("remove_node", json!({"object": "o", "node": "other"}));
        mirror(&env, json!({}));
        let mut same = decals(&env);
        same[0].mesh = all[0].mesh;
        assert_eq!(same, all);
        env.call("delete_object", json!({"object": "o"}));
    }
    // What goes or changes is said.
    let env = half_plate("join-says", "pbr", false);
    let mut light = disc(0.1, 0.0, 0.05, "#FFFFFF");
    light["flip"] = json!(false);
    draw(
        &env,
        json!([disc(0.0, 0.0, 0.3, "#000000")]),
        json!({"name": "whole"}),
    );
    draw(
        &env,
        json!([light]),
        json!({"name": "light", "mirror": "x"}),
    );
    env.call(
        "instance_node",
        json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"scale": [-1, 1, 1]}}),
    );
    let r = env
        .call("join_nodes", json!({"object": "o", "target": "o"}))
        .json;
    assert_eq!(names(&env), ["whole", "light"]);
    let said = r["warnings"].to_string();
    assert!(said.contains("whole_2") && said.contains("'light'"), "{r}");
    // A copy that is only moved, or a drawing of another shape, stays as it is.
    let env = half_plate("join-moved", "pbr", false);
    draw(&env, rich(-0.05), json!({}));
    env.call(
        "instance_node",
        json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"position": [2, 0, 0]}}),
    );
    env.call("join_nodes", json!({"object": "o", "target": "o"}));
    let all = decals(&env);
    assert_eq!((all.len(), all[1].name.as_str()), (2, "d_2"));
}

fn disc(x: f32, y: f32, size: f32, color: &str) -> Value {
    json!({"ellipse": {"center": [x, y], "size": [size, size]}, "fill": color})
}

fn names(env: &Env) -> Vec<String> {
    decals(env).into_iter().map(|d| d.name).collect()
}

#[test]
fn drawings_keep_their_order() {
    // By `mirror`, and by a mirrored instance that is joined.
    for join in [false, true] {
        let env = back_plate(&format!("order-{join}"), "pbr");
        let half = |mut s: Value| {
            s["opacity"] = json!(0.6);
            s["height"] = json!(-0.01);
            json!([s])
        };
        let put = |name: &str, shape: Value, mut extra: Value| {
            extra["name"] = json!(name);
            draw(&env, half(shape), extra);
        };
        put(
            "disc",
            disc(0.25, 0.25, 0.3, "#FFFFFF"),
            json!({"mirror": "x"}),
        );
        put("dot", disc(0.25, 0.25, 0.1, "#FF0000"), json!({}));
        put(
            "wide",
            disc(0.3, 0.2, 0.2, "#0000FF"),
            json!({"mirror": "x"}),
        );
        put("last", disc(0.2, 0.2, 0.15, "#00FF00"), json!({}));
        let before = maps(&env);
        if join {
            env.call(
                "instance_node",
                json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"scale": [1, 1, -1]}}),
            );
            env.call("join_nodes", json!({"object": "o", "target": "o"}));
        } else {
            env.call("mirror", json!({"object": "o", "axis": "z"}));
        }
        let all = ["disc", "disc_mirror", "dot", "wide", "wide_mirror", "last"];
        assert_eq!(names(&env), all);
        assert_same(&env, &before);
        let shown = |x: f32, z: f32| read(&env, |o| at(o, x, z));
        for (x, z) in [
            (0.25, 0.25),
            (0.35, 0.2),
            (-0.25, 0.25),
            (0.2, 0.15),
            (0.4, 0.45),
        ] {
            let (a, b) = (shown(x, z), shown(x, -z));
            assert!(
                (a.0 - b.0).abs() < 1e-6 && a.1 == b.1,
                "{x} {z}: {a:?} {b:?}"
            );
        }
    }
}

#[test]
fn a_copy_across_another_plane_keeps_its_light() {
    // A light that keeps its side in the copy: at the second plane, and away from it.
    for y in [0.0, 0.2] {
        let env = back_plate(&format!("light-{y}"), "pbr");
        let mut eye = disc(0.25, y, 0.3, "#000000");
        eye["id"] = json!("eye");
        let mut light = disc(0.3, y, 0.06, "#FFFFFF");
        light["clip"] = json!("eye");
        light["flip"] = json!(false);
        draw(&env, json!([eye, light]), json!({"mirror": "x"}));
        let before = maps(&env);
        let r = env.call("mirror", json!({"object": "o", "axis": "z"})).json;
        assert!(r.get("warnings").is_none(), "{r}");
        assert_eq!(names(&env).len(), if y == 0.0 { 1 } else { 2 });
        assert!(decals(&env).iter().all(|d| !d.shapes[1].flip));
        assert_same(&env, &before);
        for z in [-y - 0.01, y + 0.01] {
            let light = |x: f32| read(&env, |o| at(o, x, z).1[0]) > 200;
            let lit = [-0.3, -0.2, 0.2, 0.3].map(light);
            assert_eq!(lit, [false, true, false, true], "{y} {z}");
        }
    }
}

/// The two drawings that hold the four images of one are one drawing where they meet.
#[test]
fn a_second_plane_adds_nothing_up() {
    for kind in ["pbr", "color"] {
        for (low, name) in [(0.0, "ends"), (-0.05, "crosses")] {
            let env = back_plate(&format!("second-{name}-{kind}"), kind);
            let mut half = polygon(json!([[0.1, low], [0.35, low], [0.3, 0.3], [0.13, 0.25]]));
            half["opacity"] = json!(0.5);
            half["metallic"] = json!(1);
            let half = json!([half]);
            let mirror_z = || {
                let before = maps(&env);
                env.call("mirror", json!({"object": "o", "axis": "z"}));
                let after = maps(&env);
                (differences(&before, &after), after)
            };
            // Across one plane only: what it has to be.
            draw(&env, half.clone(), json!({}));
            let (one, expected) = mirror_z();
            let height = |x: f32, z: f32| read(&env, |o| at(o, x, z).0);
            let heights =
                || [(0.2, 0.0), (0.2, 0.02), (0.2, -0.01), (0.3, -0.04)].map(|(x, z)| height(x, z));
            let first = heights();
            env.call("undo", json!({"object": "o"}));

            draw(&env, half, json!({"mirror": "x"}));
            let (two, after) = mirror_z();
            assert_eq!(names(&env), ["d", "d_mirror"]);
            if low == 0.0 {
                assert!(two.0 <= 1 && two.1 <= 6, "{kind}: {two:?}");
            }
            assert_eq!(two, one, "{kind} {name}");
            assert_eq!(heights(), first, "{kind} {name}");
            // The side of x above 0 is the same as without the first copy.
            let mut sides = [0; 2];
            for (a, b) in expected.color.rgba.iter().zip(&after.color.rgba) {
                sides[(a != b) as usize] += 1;
            }
            let painted = |c: &&[u8; 4]| **c != expected.color.rgba[0];
            let drawn = expected.color.rgba.iter().filter(painted).count();
            assert!(sides[1] > 0 && sides[1] <= drawn, "{sides:?} {drawn}");
        }
    }
}

#[test]
fn eight_images_have_one_height() {
    let env = back_plate("eight", "pbr");
    let mut s = disc(0.05, 0.1, 0.4, "#000000");
    s["height"] = json!(-0.02);
    s["bevel"] = json!(0.03);
    draw(&env, json!([s]), json!({"mirror": "x"}));
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    env.call(
        "set_transform",
        json!({"object": "o", "node": "o", "rotation_deg": [0, 45, 0]}),
    );
    env.call(
        "mirror",
        json!({"object": "o", "axis": "x", "space": "world"}),
    );
    assert_eq!(decals(&env).len(), 4);
    let height = read(&env, |o| at(o, 0.0, -0.01).0);
    assert!((height + 0.02).abs() < 1e-5, "{height}");
}

fn join(env: &Env, scales: &[[f32; 3]]) -> Value {
    for (i, scale) in scales.iter().enumerate() {
        env.call(
            "instance_node",
            json!({"object": "o", "source": "o", "node": format!("other{i}"), "parent": "o", "transform": {"scale": scale}}),
        );
    }
    env.call("join_nodes", json!({"object": "o", "target": "o"}))
        .json
}

fn height(env: &Env, x: f32, z: f32) -> f32 {
    read(env, |o| at(o, x, z).0)
}

#[track_caller]
fn assert_height(env: &Env, x: f32, z: f32, expected: f32) {
    let h = height(env, x, z);
    assert!((h - expected).abs() < 1e-5, "{x} {z}: {h}, not {expected}");
}

/// Draw a disc 0.01 deep, centered on its anchor: the shapes are the same everywhere.
fn dent(env: &Env, name: &str, (x, z): (f32, f32), extra: Value) -> Value {
    let mut s = disc(0.0, 0.0, 0.2, "#000000");
    s["height"] = json!(-0.01);
    let mut a = json!({"name": name, "at": {"point": [x, 0, z], "normal": [0, 1, 0]}});
    let extra = extra.as_object().unwrap().clone();
    a.as_object_mut().unwrap().extend(extra);
    draw(env, json!([s]), a)
}

#[test]
fn separate_drawings_still_add_up_after_mirror() {
    // The second is the image of the first across a plane that nobody mirrored.
    let env = back_plate("separate", "pbr");
    dent(&env, "a", (0.25, -0.2), json!({"mirror": "x"}));
    dent(&env, "b", (0.25, -0.3), json!({"mirror": "x"}));
    let before = maps(&env);
    assert_height(&env, 0.25, -0.25, -0.02);
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    assert_eq!(names(&env), ["a", "a_mirror", "b", "b_mirror"]);
    assert_same(&env, &before);
    for (x, z) in [(0.25, -0.25), (0.25, 0.25), (-0.25, -0.25), (-0.25, 0.25)] {
        assert_height(&env, x, z, -0.02);
    }

    // The same drawing turned over itself, on the plane.
    let env = back_plate("turned", "pbr");
    let mark = json!([{"polygon": {"points": [[-0.1, -0.1], [0.1, -0.1], [-0.05, 0.1]]},
                       "fill": "#000000", "height": -0.01, "bevel": 0.005}]);
    for (name, up) in [("a", -1), ("b", 1)] {
        let place = json!({"point": [0.25, 0, 0], "normal": [0, 1, 0], "up": [0, 0, up]});
        draw(
            &env,
            mark.clone(),
            json!({"name": name, "at": place, "mirror": "x"}),
        );
    }
    assert_height(&env, 0.25, -0.01, -0.02);
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    assert_eq!(names(&env), ["a", "a_mirror", "b", "b_mirror"]);
    assert_height(&env, 0.25, -0.01, -0.02);
    assert_height(&env, 0.25, 0.01, -0.02);
}

#[test]
fn equal_drawings_keep_their_order_when_joined() {
    let env = back_plate("equal", "pbr");
    let ring = json!([
        disc(0.0, 0.0, 0.2, "#000000"),
        disc(0.0, 0.0, 0.16, "#FFFFFF")
    ]);
    for (name, z) in [("a", -0.2), ("b", -0.3)] {
        let place = json!({"point": [0.25, 0, z], "normal": [0, 1, 0]});
        draw(
            &env,
            ring.clone(),
            json!({"name": name, "at": place, "mirror": "x"}),
        );
    }
    let before = maps(&env);
    let r = join(&env, &[[1.0, 1.0, -1.0]]);
    assert_eq!(names(&env), ["a", "a_mirror", "b", "b_mirror"]);
    let added = |n: &str| json!({"name": n, "added": format!("{n}_mirror")});
    assert_eq!(r["drawings_mirrored"], json!([added("a"), added("b")]));
    assert_same(&env, &before);
}

#[test]
fn drawings_made_by_hand_are_separate() {
    // Drawn on a node and on its mirrored instance: the same place of one mesh.
    let env = half_plate("by-hand", "pbr", false);
    env.call(
        "instance_node",
        json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"scale": [-1, 1, 1]}}),
    );
    dent(
        &env,
        "a",
        (-0.25, -0.1),
        json!({"node": "o", "mirror": "z"}),
    );
    dent(
        &env,
        "b",
        (0.25, -0.1),
        json!({"node": "other", "mirror": "z"}),
    );
    assert_height(&env, -0.25, -0.1, -0.02);
    assert_height(&env, -0.25, 0.1, -0.02);

    // Named as an image, without being one.
    let env = back_plate("by-name", "pbr");
    dent(&env, "d", (0.25, -0.1), json!({"mirror": "x"}));
    dent(&env, "d_mirror", (0.25, -0.2), json!({"mirror": "x"}));
    assert_height(&env, 0.25, -0.15, -0.02);
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    assert_eq!(
        names(&env),
        ["d", "d_mirror_2", "d_mirror", "d_mirror_mirror"]
    );
    assert_height(&env, 0.25, -0.15, -0.02);
    assert_height(&env, 0.25, 0.15, -0.02);
}

#[test]
fn a_pair_ends_with_its_original() {
    let env = back_plate("ends-pair", "pbr");
    dent(&env, "d", (0.25, -0.05), json!({"mirror": "x"}));
    let mirror_z = || env.call("mirror", json!({"object": "o", "axis": "z"})).json;
    mirror_z();
    assert_eq!(names(&env), ["d", "d_mirror"]);
    assert_height(&env, 0.25, 0.0, -0.01);
    // All the images are there.
    let drawn = decals(&env);
    let r = mirror_z();
    assert!(r.get("drawings_mirrored").is_none(), "{r}");
    assert_eq!(decals(&env), drawn);

    // Another drawing under the name of the original.
    let mut other = disc(0.0, 0.0, 0.3, "#000000");
    other["height"] = json!(-0.01);
    let place = json!({"point": [0.25, 0, -0.05], "normal": [0, 1, 0]});
    draw(&env, json!([other]), json!({"at": place, "mirror": "x"}));
    assert_eq!(names(&env), ["d", "d_mirror"]);
    assert_height(&env, 0.25, 0.0, -0.02);
    env.call("undo", json!({"object": "o"}));
    assert_height(&env, 0.25, 0.0, -0.01);

    // Without the original, the image is a drawing like any other.
    env.call("remove_decal", json!({"object": "o", "name": "d"}));
    assert_eq!(names(&env), ["d_mirror"]);
    assert_height(&env, 0.25, 0.04, -0.01);
    assert_height(&env, 0.25, -0.12, 0.0);
    dent(&env, "d", (0.25, -0.05), json!({"mirror": "x"}));
    assert_height(&env, 0.25, 0.0, -0.02);
}

#[test]
fn a_pair_stays_one_when_joined() {
    // Four quarters at once: the same drawings as `mirror` twice.
    let env = half_plate("quarters", "pbr", true);
    dent(&env, "d", (-0.05, -0.05), json!({}));
    join(
        &env,
        &[[-1.0, 1.0, 1.0], [1.0, 1.0, -1.0], [-1.0, 1.0, -1.0]],
    );
    assert_eq!(names(&env), ["d", "d_mirror"]);
    assert!(decals(&env).iter().all(|d| d.mirrored.is_some()));
    assert_height(&env, 0.0, 0.0, -0.01);
    for (x, z) in [(-0.1, -0.1), (0.1, -0.1), (-0.1, 0.1), (0.1, 0.1)] {
        assert_height(&env, x, z, -0.01);
    }

    // A pair that is copied beside itself, under other names.
    let env = back_plate("pair-moved", "pbr");
    dent(&env, "d", (0.25, -0.05), json!({"mirror": "x"}));
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    env.call(
        "instance_node",
        json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"position": [2, 0, 0]}}),
    );
    env.call("join_nodes", json!({"object": "o", "target": "o"}));
    assert_eq!(names(&env), ["d", "d_mirror", "d_2", "d_2_mirror"]);
    assert_height(&env, 0.25, 0.0, -0.01);
    assert_height(&env, 2.25, 0.0, -0.01);
}

/// Join `node` into the root after its scale went into its mesh, as the advice on scales says.
fn join_applied(env: &Env, node: &str) -> Value {
    env.call("add_node", json!({"object": "o", "node": "fresh"}));
    let into = |target: &str, node: &str| {
        let args = json!({"object": "o", "target": target, "nodes": [node]});
        env.call("join_nodes", args).json
    };
    into("fresh", node);
    into("o", "fresh")
}

fn instance(env: &Env, scale: [f32; 3]) {
    env.call(
        "instance_node",
        json!({"object": "o", "source": "o", "node": "other", "parent": "o", "transform": {"scale": scale}}),
    );
}

#[test]
fn a_half_whose_scale_was_applied_is_paired() {
    let mut mark = disc(0.0, 0.0, 0.2, "#000000");
    for (key, v) in [("height", -0.01), ("bevel", 0.005), ("opacity", 0.5)] {
        mark[key] = json!(v);
    }
    for extra in [json!({}), json!({"mirror": "x"})] {
        for pivot in [false, true] {
            let env = back_plate(
                &format!("applied-{}-{pivot}", extra["mirror"].is_null()),
                "pbr",
            );
            let place = json!({"point": [0.25, 0, -0.05], "normal": [0, 1, 0]});
            let mut with = extra.clone();
            with["at"] = place;
            draw(&env, json!([mark.clone()]), with);
            instance(&env, [1.0, 1.0, -1.0]);
            let r = if pivot {
                env.call("make_unique", json!({"object": "o", "node": "other"}));
                env.call(
                    "set_pivot",
                    json!({"object": "o", "node": "other", "position": {"point": [0.1, 0, 0.2]}}),
                );
                env.call(
                    "join_nodes",
                    json!({"object": "o", "target": "o", "nodes": ["other"]}),
                )
                .json
            } else {
                join_applied(&env, "other")
            };
            let joined = (names(&env), maps(&env));
            assert_height(&env, 0.25, 0.0, -0.01);
            let expected = if extra["mirror"].is_null() {
                json!([{"name": "d"}])
            } else {
                json!([{"name": "d", "added": "d_mirror"}])
            };
            assert_eq!(r["drawings_mirrored"], expected, "{r}");
            // As `mirror` does it.
            while env
                .engine
                .read("o", |o| Ok(o.find_node("other").is_some()))
                .unwrap()
                || names(&env).len() > 1
                || read(&env, Object::face_count) > 1
            {
                env.call("undo", json!({"object": "o"}));
            }
            env.call("mirror", json!({"object": "o", "axis": "z"}));
            assert_eq!(names(&env), joined.0);
            let d = differences(&maps(&env), &joined.1);
            assert!(d.0 <= 1 && d.1 <= 2, "{d:?}");
        }
    }
}

#[test]
fn equal_drawings_keep_their_order_when_the_scale_was_applied() {
    let env = back_plate("equal-applied", "pbr");
    let ring = json!([
        disc(0.0, 0.0, 0.2, "#000000"),
        disc(0.0, 0.0, 0.16, "#FFFFFF")
    ]);
    for (name, z) in [("b", -0.3), ("a", -0.2)] {
        let place = json!({"point": [0.25, 0, z], "normal": [0, 1, 0]});
        draw(
            &env,
            ring.clone(),
            json!({"name": name, "at": place, "mirror": "x"}),
        );
    }
    let before = maps(&env);
    instance(&env, [1.0, 1.0, -1.0]);
    join_applied(&env, "other");
    assert_eq!(names(&env), ["b", "b_mirror", "a", "a_mirror"]);
    assert_same(&env, &before);
}

#[test]
fn equal_drawings_of_two_parts_add_up_when_joined() {
    // Another part, with its own texels, whose drawing is the mirror image of the first.
    let env = back_plate("parts", "pbr");
    dent(&env, "d", (0.25, -0.05), json!({}));
    env.call("add_node", json!({"object": "o", "node": "part"}));
    env.call(
        "create_plane",
        json!({"object": "o", "node": "part", "size": [1, 0.5], "center": [0, 0, -0.25]}),
    );
    env.call(
        "unwrap",
        json!({"object": "o", "node": "part", "method": "planar"}),
    );
    env.call("pack_uvs", json!({"object": "o"}));
    dent(&env, "e", (0.25, -0.05), json!({"node": "part"}));
    env.call(
        "set_transform",
        json!({"object": "o", "node": "part", "scale": [1, 1, -1]}),
    );
    let r = join_applied(&env, "part");
    assert!(r.get("drawings_mirrored").is_none(), "{r}");
    assert_eq!(names(&env), ["d", "e"]);
    assert_height(&env, 0.25, 0.0, -0.02);
}

#[test]
fn an_image_that_is_left_behind_is_said() {
    let env = back_plate("stale", "pbr");
    let said = |r: &Value| r["warnings"].to_string();
    dent(&env, "d", (0.25, -0.05), json!({"mirror": "x"}));
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    // The same again: the image is right.
    let r = dent(&env, "d", (0.25, -0.05), json!({"mirror": "x"}));
    assert!(!said(&r).contains("d_mirror"), "{r}");
    // Elsewhere, even straight away from the plane.
    for at in [(0.1, -0.05), (0.25, -0.3)] {
        let r = dent(&env, "d", at, json!({"mirror": "x"}));
        assert!(said(&r).contains("'d_mirror'"), "{r}");
        // Without it both halves would be blank.
        assert!(!said(&r).contains("remove_decal"), "{r}");
        assert_eq!(names(&env), ["d", "d_mirror"]);
        env.call("undo", json!({"object": "o"}));
    }
    // The other half is gone: only the image is left behind.
    env.call("delete", json!({"object": "o", "faces": {"faces": "1"}}));
    let r = dent(&env, "d", (0.1, -0.05), json!({"mirror": "x"}));
    assert!(
        said(&r).contains("remove_decal") && said(&r).contains("'d_mirror'"),
        "{r}"
    );
    assert!(!said(&r).contains("texels"), "{r}");
    for _ in 0..2 {
        env.call("undo", json!({"object": "o"}));
    }
    // The image itself is drawn again: nothing is left behind.
    let r = dent(&env, "d_mirror", (0.25, 0.2), json!({"mirror": "x"}));
    assert!(!said(&r).contains("remove_decal"), "{r}");
    env.call("undo", json!({"object": "o"}));

    let r = env
        .call("remove_decal", json!({"object": "o", "name": "d"}))
        .json;
    assert!(said(&r).contains("'d_mirror'"), "{r}");
    assert_eq!(names(&env), ["d_mirror"]);
    // No pair, no warning.
    let r = env
        .call("remove_decal", json!({"object": "o", "name": "d_mirror"}))
        .json;
    assert!(r.get("warnings").is_none(), "{r}");
}

/// The warning about a drawing that is painted over, if there is one.
fn hidden(r: &Value) -> Option<String> {
    let list = r["warnings"].as_array().cloned().unwrap_or_default();
    let mut list = list.iter().filter_map(Value::as_str);
    list.find(|w| w.contains("share their texels"))
        .map(String::from)
}

/// The arguments that a warning says to change.
fn advised(w: &str) -> Vec<Value> {
    let from = w.match_indices('{').map(|(i, _)| i);
    let mut out = Vec::new();
    let mut end = 0;
    for i in from {
        if i >= end {
            let mut json = serde_json::Deserializer::from_str(&w[i..]).into_iter::<Value>();
            if let Some(Ok(v)) = json.next() {
                end = i + json.byte_offset();
                out.push(v);
            }
        }
    }
    out
}

fn is_drawn(env: &Env, x: f32, z: f32) -> bool {
    read(env, |o| at(o, x, z).1[0]) < 60
}

const SPOT: &str = "#000000";

/// Draw a black disc with these arguments, as advised, until nothing is hidden.
fn follow(env: &Env, args: Value) -> usize {
    let call = |a: &Value| draw(env, json!([disc(0.0, 0.0, 0.2, SPOT)]), a.clone());
    let mut args = args;
    let w = hidden(&call(&args)).expect("a warning");
    let advice = advised(&w);
    for change in &advice {
        let changes = change.as_object().unwrap().clone();
        args.as_object_mut().unwrap().extend(changes);
        let r = call(&args);
        if advice.last() == Some(change) {
            assert_eq!(hidden(&r), None, "{r}");
        }
    }
    advice.len()
}

fn spot(x: f32, z: f32) -> Value {
    json!({"at": {"point": [x, 0, z], "normal": [0, 1, 0]}})
}

#[test]
fn a_drawing_that_is_painted_over_says_so() {
    // One plane: drawn again after `mirror`, then a new one.
    let env = back_plate("over-one", "pbr");
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), spot(0.25, -0.2));
    assert_eq!(hidden(&r), None);
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), spot(-0.2, -0.3));
    assert!(!is_drawn(&env, -0.2, -0.3) && !is_drawn(&env, -0.2, 0.3));
    let w = hidden(&r).unwrap();
    assert!(w.contains(r#"{"mirror":"z"}"#), "{w}");
    assert!(!r["warnings"].to_string().contains("remove_decal"), "{r}");
    assert_eq!(follow(&env, spot(-0.2, -0.3)), 1);
    assert!(is_drawn(&env, -0.2, -0.3) && is_drawn(&env, -0.2, 0.3));
    let mut new = spot(0.3, -0.3);
    new["name"] = json!("new");
    assert_eq!(follow(&env, new), 1);
    assert!(is_drawn(&env, 0.3, -0.3) && is_drawn(&env, 0.3, 0.3));
    // On the half that is baked last it shows on both.
    let mut last = spot(0.0, 0.3);
    last["name"] = json!("last");
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), last);
    assert_eq!(hidden(&r), None, "{r}");
    assert!(is_drawn(&env, 0.0, -0.3) && is_drawn(&env, 0.0, 0.3));
    // Across the plane, only the part on the first half is hidden.
    let mut part = spot(0.0, -0.03);
    part["name"] = json!("part");
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), part);
    assert!(hidden(&r).is_some(), "{r}");
}

#[test]
fn a_drawing_with_two_planes_says_which_second_one_to_make() {
    let env = back_plate("over-two", "pbr");
    let two = |x: f32, z: f32| {
        let mut a = spot(x, z);
        a["mirror"] = json!("x");
        a
    };
    draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), two(0.35, -0.35));
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), two(0.15, -0.15));
    let all = r["warnings"].to_string();
    assert!(
        !all.contains("remove_decal") && all.contains("'d_mirror'"),
        "{r}"
    );
    let second = &advised(&hidden(&r).unwrap())[0];
    assert_eq!(second["name"], "d_mirror");
    assert_eq!(second["at"]["point"], json!([0.15, 0.0, 0.15]));
    let places = |x: f32, z: f32| [(x, z), (x, -z), (-x, z), (-x, -z)];
    assert!(
        places(0.35, 0.35)
            .iter()
            .all(|(x, z)| is_drawn(&env, *x, *z))
    );
    assert_eq!(follow(&env, two(0.15, -0.15)), 1);
    assert_eq!(names(&env), ["d", "d_mirror"]);
    assert!(
        places(0.15, 0.15)
            .iter()
            .all(|(x, z)| is_drawn(&env, *x, *z))
    );
    assert!(
        places(0.35, 0.35)
            .iter()
            .all(|(x, z)| !is_drawn(&env, *x, *z))
    );

    // A drawing that is not the same from left to right: its points are turned round.
    let mark = |s: f32| json!([{"polygon": {"points": [[0, 0], [0.1 * s, 0], [0.1 * s, 0.1]]}, "fill": SPOT}]);
    let r = draw(&env, mark(1.0), two(0.15, -0.15));
    let w = hidden(&r).unwrap();
    assert!(w.contains("negated"), "{w}");
    let mut second = two(0.15, -0.15);
    let changes = advised(&w)[0].as_object().unwrap().clone();
    second.as_object_mut().unwrap().extend(changes);
    draw(&env, mark(-1.0), second);
    assert!(
        places(0.23, 0.17)
            .iter()
            .all(|(x, z)| is_drawn(&env, *x, *z))
    );
    assert!(
        places(0.18, 0.23)
            .iter()
            .all(|(x, z)| !is_drawn(&env, *x, *z))
    );

    // Four quarters on the same texels: a new drawing needs both.
    let env = half_plate("over-four", "pbr", true);
    env.call("mirror", json!({"object": "o", "axis": "x"}));
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    assert_eq!(follow(&env, spot(-0.2, -0.3)), 2);
    assert!(places(0.2, 0.3).iter().all(|(x, z)| is_drawn(&env, *x, *z)));
}

#[test]
fn a_plane_that_no_axis_gives_is_left_to_the_reader() {
    // Mirrored across a plane of the world that is not one of the node.
    let env = back_plate("over-world", "pbr");
    env.call(
        "set_transform",
        json!({"object": "o", "node": "o", "position": [0, 0, -0.5]}),
    );
    env.call(
        "mirror",
        json!({"object": "o", "axis": "z", "space": "world"}),
    );
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), spot(0.2, -0.8));
    let w = hidden(&r).unwrap();
    assert!(w.contains("`mirror`") && w.contains("unwrap"), "{w}");
    assert!(advised(&w).is_empty(), "{w}");
}

#[test]
fn nothing_is_said_when_nothing_is_hidden() {
    // Instances of one mesh.
    let env = back_plate("shown-instance", "pbr");
    instance(&env, [1.0, 1.0, -1.0]);
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), spot(0.25, -0.2));
    assert_eq!(hidden(&r), None, "{r}");
    // A copy over the first one, that the drawing reaches too.
    let env = back_plate("shown-stacked", "pbr");
    env.call(
        "array",
        json!({"object": "o", "count": 2, "offset": [0, 0.02, 0]}),
    );
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), spot(0.25, -0.2));
    assert_eq!(hidden(&r), None, "{r}");
    // With its image: as its copy, as another decal, or symmetric.
    let env = back_plate("shown-image", "pbr");
    let mut both = spot(0.25, -0.2);
    both["mirror"] = json!("x");
    draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), both.clone());
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), both);
    assert_eq!(r.get("warnings"), None, "{r}");
    for (name, key) in [("copy", "mirror"), ("whole", "symmetric")] {
        let mut a = spot(-0.2, if key == "mirror" { -0.2 } else { 0.0 });
        a["name"] = json!(name);
        a[key] = json!("z");
        let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), a);
        assert_eq!(hidden(&r), None, "{r}");
    }
}

#[test]
fn an_image_that_still_shows_the_drawing_is_not_to_be_removed() {
    // Drawn again at the same place without its own copy: only the old image shows it.
    let env = back_plate("over-kept", "pbr");
    let mut two = spot(0.25, -0.2);
    two["mirror"] = json!("x");
    draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), two);
    env.call("mirror", json!({"object": "o", "axis": "z"}));
    let r = draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), spot(0.25, -0.2));
    let w = hidden(&r).expect("a warning");
    assert!(w.contains("former image"), "{w}");
    assert_eq!(advised(&w)[0], json!({"mirror": "z"}));
    assert!(r["warnings"].to_string().contains("'d_mirror'"), "{r}");
    let list = r["warnings"].as_array().unwrap();
    let removal = list.iter().filter_map(Value::as_str);
    for w in removal.filter(|w| w.contains("remove_decal")) {
        assert!(w.contains("once 'd' is drawn again"), "{w}");
    }
    // Followed in that order, the drawing is on both halves.
    let mut again = spot(0.25, -0.2);
    again["mirror"] = json!("z");
    draw(&env, json!([disc(0.0, 0.0, 0.2, SPOT)]), again);
    env.call("remove_decal", json!({"object": "o", "name": "d_mirror"}));
    assert!(is_drawn(&env, 0.25, -0.2) && is_drawn(&env, 0.25, 0.2));
    assert!(!is_drawn(&env, -0.25, -0.2) && !is_drawn(&env, -0.25, 0.2));
}
