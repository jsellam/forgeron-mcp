//! M17: drawings on symmetric models.

mod common;
use common::*;
use fm_paint::relief::HeightField;
use fm_scene::Object;
use fm_scene::decal::{Decal, DecalGeom};
use fm_tools::ErrorCode;
use glam::{Vec2, Vec3};
use serde_json::{Value, json};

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
