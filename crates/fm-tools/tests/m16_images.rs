//! M16: images drawn by `paint_decal`, as black and white shapes and as height maps.

mod common;
use common::*;
use fm_paint::relief::{Height, HeightField};
use fm_scene::Object;
use fm_scene::paint::{MapSet, Texture};
use fm_tools::ErrorCode;
use glam::{Vec2, Vec3};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

/// Resolution of the plate's texture.
const RES: u32 = 256;
const GREY: [u8; 4] = [128, 128, 128, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

// ---------------------------------------------------------------- images and scene

fn png(w: u32, h: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(color);
    enc.set_depth(depth);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(data).unwrap();
    writer.finish().unwrap();
    out
}

/// An 8-bit gray image from the value (0-1) at each pixel.
fn gray(w: u32, h: u32, f: impl Fn(u32, u32) -> f32) -> Vec<u8> {
    let at = |i: u32| (f(i % w, i / w) * 255.0).round() as u8;
    let data: Vec<u8> = (0..w * h).map(at).collect();
    png(w, h, png::ColorType::Grayscale, png::BitDepth::Eight, &data)
}

/// The same with 16 bits, from the value itself.
fn gray16(w: u32, h: u32, f: impl Fn(u32, u32) -> u16) -> Vec<u8> {
    let data: Vec<u8> = (0..w * h)
        .flat_map(|i| f(i % w, i / w).to_be_bytes())
        .collect();
    png(
        w,
        h,
        png::ColorType::Grayscale,
        png::BitDepth::Sixteen,
        &data,
    )
}

/// How much of pixel (x, y) a disc covers, 0-1, in an image of `n` pixels. Its radius is 0.4
/// times the side.
fn disc(n: u32, x: u32, y: u32) -> f32 {
    let mut covered = 0;
    for i in 0..256 {
        let sub = Vec2::new((i % 16) as f32 + 0.5, (i / 16) as f32 + 0.5) / 16.0;
        let p = Vec2::new(x as f32, y as f32) + sub - n as f32 / 2.0;
        covered += (p.length() < 0.4 * n as f32) as u32;
    }
    covered as f32 / 256.0
}

/// Two triangles facing +Y, 1 m wide, that fill the texture; an environment with images.
struct Plate(Env);

impl Plate {
    fn new(name: &str, maps: &str) -> Plate {
        let env = Env::new(&format!("m16-image-{name}"));
        env.call("create_object", json!({"object": "plate"}));
        env.call("create_plane", json!({"object": "plate", "size": [1, 1]}));
        env.call("unwrap", json!({"object": "plate", "method": "planar"}));
        let mode = json!({"object": "plate", "mode": "texture", "resolution": RES, "maps": maps});
        env.call("set_paint_mode", mode);
        let grey = json!({"object": "plate", "selector": {"all": true}, "color": "#808080"});
        env.call("paint_faces", grey);
        Plate(env)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.engine.project_dir().join(name)
    }

    /// Write a file of the project.
    fn file(&self, name: &str, bytes: &[u8]) -> &Self {
        std::fs::write(self.path(name), bytes).unwrap();
        self
    }

    fn args(shapes: Value) -> Value {
        json!({"object": "plate", "name": "logo", "shapes": shapes,
               "at": {"point": [0, 0, 0], "normal": [0, 1, 0]}})
    }

    /// Draw in the middle: x right, y towards -Z.
    fn draw(&self, shapes: Value) -> Value {
        self.0.call("paint_decal", Self::args(shapes)).json
    }

    fn refused(&self, shape: Value) -> fm_tools::ToolError {
        let e = self.0.err("paint_decal", Self::args(json!([shape])));
        assert!(e.message.starts_with("shape 0"), "{}", e.message);
        e
    }

    fn read<R>(&self, f: impl FnOnce(&Object) -> R) -> R {
        self.0.engine.read("plate", |o| Ok(f(o))).unwrap()
    }

    fn maps(&self) -> Arc<MapSet> {
        self.read(fm_paint::baked_maps)
    }

    /// The heights at these points of the drawing.
    fn heights(&self, at: &[(f32, f32)]) -> Vec<Height> {
        self.read(|o| {
            let (id, mesh) = o.state.meshes.iter().next().unwrap();
            let field = HeightField::new(o, *id);
            let face = mesh.face_ids()[0];
            let at = at.iter();
            at.map(|(x, y)| field.at(face, Vec3::new(*x, 0.0, -y)))
                .collect()
        })
    }

    fn height(&self, x: f32, y: f32) -> f32 {
        self.heights(&[(x, y)])[0].local
    }

    /// The texel of `t` at this point of the drawing.
    fn texel(&self, t: &Texture, x: f32, y: f32) -> [u8; 4] {
        self.read(|o| {
            let mesh = o.state.meshes.values().next().unwrap();
            let face = mesh.face(mesh.face_ids()[0]).unwrap();
            t.sample_nearest(mesh.uv_at(face, Vec3::new(x, 0.0, -y)).unwrap())
        })
    }

    fn color(&self, x: f32, y: f32) -> [u8; 4] {
        self.texel(&self.maps().color, x, y)
    }
}

fn normal(c: &[u8; 4]) -> Vec3 {
    (Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 127.5 - 1.0).normalize()
}

fn warnings(r: &Value) -> Vec<String> {
    let list = r["warnings"].as_array().cloned().unwrap_or_default();
    list.iter()
        .map(|w| w.as_str().unwrap().to_string())
        .collect()
}

/// `{"image": {path, size, ...image}, ...shape}`.
fn image(path: &str, size: [f32; 2], image: Value, shape: Value) -> Value {
    let mut i = json!({"path": path, "size": size});
    i.as_object_mut()
        .unwrap()
        .extend(image.as_object().unwrap().clone());
    let mut s = json!({"image": i});
    s.as_object_mut()
        .unwrap()
        .extend(shape.as_object().unwrap().clone());
    s
}

#[track_caller]
fn near(a: f32, b: f32, by: f32) {
    assert!((a - b).abs() <= by, "{a} is not {b}");
}

// ---------------------------------------------------------------- masks

#[test]
fn a_mask_matches_a_drawn_disc() {
    let p = Plate::new("disc", "pbr");
    p.file("disc.png", &gray(256, 256, |x, y| disc(256, x, y)));
    for curve in ["linear", "smoothstep", "cubic_out"] {
        let with = json!({"height": -0.03, "bevel": 0.06, "bevel_curve": curve, "fill": "#FF0000"});
        let mut drawn = json!({"ellipse": {"size": [0.64, 0.64]}});
        drawn
            .as_object_mut()
            .unwrap()
            .extend(with.as_object().unwrap().clone());
        p.draw(json!([drawn]));
        let want = p.maps();
        let r = p.draw(json!([image("disc.png", [0.8, 0.8], json!({}), with)]));
        assert_eq!(r.get("warnings"), None, "{r}");
        near(
            r["images"][0]["covered_pct"].as_f64().unwrap() as f32,
            50.3,
            0.2,
        );
        let got = p.maps();
        let (a, b) = (got.normal.as_ref().unwrap(), want.normal.as_ref().unwrap());
        let apart = a.rgba.iter().zip(&b.rgba);
        let worst = apart
            .map(|(a, b)| normal(a).angle_between(normal(b)).to_degrees())
            .fold(0.0, f32::max);
        assert!(worst < 5.0, "{worst} degrees apart with {curve}");
        let colors = got.color.rgba.iter().zip(&want.color.rgba);
        let worst = colors.map(|(a, b)| a[1].abs_diff(b[1])).max().unwrap();
        assert!(worst < 12, "colors {worst} apart");
    }
}

#[test]
fn transparency_is_the_shape() {
    let p = Plate::new("alpha", "pbr");
    // Black everywhere: only the transparency tells the disc.
    let rgba: Vec<u8> = (0..64 * 64)
        .flat_map(|i| [0, 0, 0, (disc(64, i % 64, i / 64) * 255.0).round() as u8])
        .collect();
    let eight = png::BitDepth::Eight;
    p.file("a.png", &png(64, 64, png::ColorType::Rgba, eight, &rgba));
    // Opaque: the luminance tells it.
    let rgba: Vec<u8> = (0..64 * 64)
        .flat_map(|i| {
            let v = (disc(64, i % 64, i / 64) * 255.0).round() as u8;
            [v, v, v, 255]
        })
        .collect();
    p.file("b.png", &png(64, 64, png::ColorType::Rgba, eight, &rgba));
    let mut stored = Vec::new();
    for f in ["a.png", "b.png"] {
        let red = json!({"fill": "#FF0000", "height": 0.01});
        p.draw(json!([image(f, [0.8, 0.8], json!({}), red)]));
        assert_eq!(p.color(0.0, 0.0), RED);
        assert_eq!(p.color(0.38, 0.38), GREY);
        near(p.height(0.0, 0.0), 0.01, 1e-6);
        assert_eq!(p.height(0.38, 0.38), 0.0);
        stored.push(p.maps());
    }
    assert_eq!(stored[0], stored[1]);

    // In a height map, transparent is neutral, whatever its color. White, opaque on the
    // left, half transparent in the middle.
    let rgba: Vec<u8> = (0..60 * 20)
        .flat_map(|i| [255, 255, 255, [255, 128, 0][(i % 60 / 20) as usize]])
        .collect();
    p.file("c.png", &png(60, 20, png::ColorType::Rgba, eight, &rgba));
    let mode = json!({"mode": "height", "smooth": 0});
    p.draw(json!([image(
        "c.png",
        [0.6, 0.2],
        mode,
        json!({"height": 0.01, "bevel": 0.001})
    )]));
    near(p.height(-0.2, 0.0), 0.01, 1e-6);
    near(p.height(0.0, 0.0), 0.005, 5e-5);
    assert_eq!(p.height(0.2, 0.0), 0.0);
}

#[test]
fn invert_swaps_the_shape() {
    let p = Plate::new("invert", "pbr");
    p.file("disc.png", &gray(64, 64, |x, y| disc(64, x, y)));
    let mut covered = Vec::new();
    for invert in [false, true] {
        let shape = json!({"fill": "#FF0000", "height": 0.01});
        let r = p.draw(json!([image(
            "disc.png",
            [0.8, 0.8],
            json!({"invert": invert}),
            shape
        )]));
        covered.push(r["images"][0]["covered_pct"].as_f64().unwrap() as f32);
        let (disc, corner) = (p.color(0.0, 0.0), p.color(0.35, 0.35));
        assert_eq!((disc == RED, corner == RED), (!invert, invert));
        let h = p.heights(&[(0.0, 0.0), (0.35, 0.35), (0.45, 0.45)]);
        assert_eq!((h[0].local > 0.0, h[1].local > 0.0), (!invert, invert));
        assert_eq!(h[2].local, 0.0, "out of the image");
    }
    near(covered[0] + covered[1], 100.0, 0.11);
    // Up and down, in a height map.
    p.file("white.png", &gray(8, 8, |_, _| 1.0));
    for (invert, h) in [(false, 0.01), (true, -0.01)] {
        let mode = json!({"mode": "height", "invert": invert});
        p.draw(json!([image(
            "white.png",
            [0.8, 0.8],
            mode,
            json!({"height": 0.01})
        )]));
        near(p.height(0.0, 0.0), h, 1e-6);
    }
}

#[test]
fn a_mask_ends_at_the_border_of_its_image() {
    let p = Plate::new("border", "pbr");
    // White on the left half, up to three borders.
    p.file("half.png", &gray(64, 64, |x, _| (x < 32) as u8 as f32));
    let shape = json!({"height": 0.04, "bevel": 0.04, "bevel_curve": "linear"});
    p.draw(json!([image("half.png", [0.8, 0.4], json!({}), shape)]));
    for (x, y, h) in [
        (-0.2, 0.0, 0.04),
        (-0.39, 0.0, 0.01),
        (-0.2, 0.19, 0.01),
        (-0.2, -0.17, 0.03),
        (-0.01, 0.0, 0.01),
        (-0.03, 0.0, 0.03),
        (0.01, 0.0, 0.0),
        (-0.41, 0.0, 0.0),
    ] {
        near(p.height(x, y), h, 1e-4);
    }
}

#[test]
fn images_are_upright() {
    let p = Plate::new("upright", "pbr");
    // White in the top right quarter.
    p.file(
        "corner.png",
        &gray(64, 64, |x, y| (x >= 32 && y < 32) as u8 as f32),
    );
    for mode in ["mask", "height"] {
        let settings = json!({"mode": mode});
        let shape = json!({"height": 0.01, "bevel": 0.001});
        p.draw(json!([image("corner.png", [0.8, 0.4], settings, shape)]));
        let h = p.heights(&[(0.2, 0.1), (-0.2, 0.1), (0.2, -0.1), (-0.2, -0.1)]);
        let high: Vec<bool> = h.iter().map(|h| h.local > 0.009).collect();
        assert_eq!(high, [true, false, false, false], "{mode}");
    }
}

#[test]
fn a_stretched_image_keeps_even_bevels() {
    let p = Plate::new("stretched", "pbr");
    // A disc of 64 px drawn 0.8 m wide and 0.2 m high: compare with the true ellipse.
    p.file("disc.png", &gray(64, 64, |x, y| disc(64, x, y)));
    let shape = json!({"height": 0.01, "bevel": 0.03, "bevel_curve": "linear"});
    let points: Vec<(f32, f32)> = (0..400)
        .map(|i| {
            (
                (i % 20) as f32 * 0.04 - 0.38,
                (i / 20) as f32 * 0.01 - 0.095,
            )
        })
        .collect();
    p.draw(
        json!([{"ellipse": {"size": [0.64, 0.16]}, "height": 0.01, "bevel": 0.03,
                   "bevel_curve": "linear"}]),
    );
    let want = p.heights(&points);
    p.draw(json!([image("disc.png", [0.8, 0.2], json!({}), shape)]));
    let got = p.heights(&points);
    assert!(want.iter().filter(|h| h.local > 0.0).count() > 100);
    for ((g, w), at) in got.iter().zip(&want).zip(&points) {
        // 1 mm of the 3 cm of the bevel.
        assert!((g.local - w.local).abs() < 0.00035, "{at:?}: {g:?} {w:?}");
    }
}

#[test]
fn shapes_do_not_disturb_each_other() {
    let p = Plate::new("shared", "pbr");
    p.file("disc.png", &gray(64, 64, |x, y| disc(64, x, y)));
    // Different heights: these would join into one outline.
    let mask = |size, invert, height| {
        image(
            "disc.png",
            size,
            json!({"invert": invert}),
            json!({"height": height, "bevel": 0.02}),
        )
    };
    let map = |smooth| {
        image(
            "disc.png",
            [0.5, 0.5],
            json!({"mode": "height", "smooth": smooth}),
            json!({"height": 0.005}),
        )
    };
    let shapes = [
        mask([0.8, 0.8], false, 0.01),
        mask([0.4, 0.8], true, 0.011),
        map(0.0),
        map(4.0),
    ];
    let points: Vec<(f32, f32)> = (0..400)
        .map(|i| {
            (
                (i % 20) as f32 * 0.05 - 0.476,
                (i / 20) as f32 * 0.05 - 0.474,
            )
        })
        .collect();
    let mut sum = vec![0.0; points.len()];
    for s in &shapes {
        p.draw(json!([s]));
        for (t, h) in sum.iter_mut().zip(p.heights(&points)) {
            *t += h.local;
        }
    }
    // One image is kept, and each shape shows it as when it was alone.
    p.draw(json!(shapes));
    p.read(|o| assert_eq!(o.images.len(), 1));
    for (h, t) in p.heights(&points).iter().zip(sum) {
        near(h.local, t, 1e-6);
    }
}

#[test]
fn images_join_and_clip_like_other_shapes() {
    let p = Plate::new("clip", "pbr");
    p.file("disc.png", &gray(128, 128, |x, y| disc(128, x, y)));
    let up = json!({"height": 0.01, "bevel": 0.01});
    // One outline with a bar of the same height.
    let bar = json!({"polygon": {"points": [[-0.45, -0.05], [0.45, -0.05], [0.45, 0.05], [-0.45, 0.05]]},
                     "height": 0.01, "bevel": 0.01});
    p.draw(json!([
        image("disc.png", [0.5, 0.5], json!({}), up.clone()),
        bar.clone()
    ]));
    near(p.height(0.0, 0.0), 0.01, 1e-6);
    near(p.height(0.4, 0.0), 0.01, 1e-6);
    near(p.height(0.0, 0.15), 0.01, 1e-6);
    // A height map with these settings stays apart: the heights add up.
    p.file("white.png", &gray(16, 16, |_, _| 1.0));
    let white = image("white.png", [0.5, 0.5], json!({"mode": "height"}), up);
    for shapes in [
        json!([white, bar]),
        json!([bar, white]),
        json!([white, white]),
    ] {
        p.draw(shapes);
        near(p.height(0.0, 0.0), 0.02, 1e-6);
    }
    // Clipping to an image, and an image that is clipped.
    let mut frame = image("disc.png", [0.5, 0.5], json!({}), json!({"metallic": 1}));
    frame["id"] = json!("frame");
    let mut wide = bar.clone();
    wide["clip"] = json!("frame");
    wide["fill"] = json!("#FF0000");
    p.draw(json!([frame, wide]));
    assert_eq!((p.color(0.1, 0.0), p.color(0.3, 0.0)), (RED, GREY));
    let h = p.heights(&[(0.1, 0.0), (0.195, 0.0), (0.3, 0.0)]);
    near(h[0].local, 0.01, 1e-6);
    near(h[1].local, 0.005, 3e-4);
    assert_eq!(h[2].local, 0.0);
    let mut frame = bar.clone();
    frame["id"] = json!("frame");
    frame["height"] = json!(0);
    frame.as_object_mut().unwrap().remove("bevel");
    frame["metallic"] = json!(1);
    let mut map = white.clone();
    map["clip"] = json!("frame");
    map["fill"] = json!("#FF0000");
    p.draw(json!([frame, map]));
    // The outline of a height map is its rectangle.
    let colors = [(0.24, 0.0), (0.24, 0.1), (0.3, 0.0)].map(|(x, y)| p.color(x, y));
    assert_eq!(colors, [RED, GREY, GREY]);
    near(p.height(0.0, 0.0), 0.01, 1e-6);
    near(p.height(0.0, 0.045), 0.005, 1e-5);
    assert_eq!(p.height(0.0, 0.1), 0.0);
}

#[test]
fn mirrored_images_follow_flip() {
    let p = Plate::new("mirror", "pbr");
    // White on the left third only.
    p.file("left.png", &gray(60, 60, |x, _| (x < 20) as u8 as f32));
    for flip in [true, false] {
        for mode in ["mask", "height"] {
            let shape = json!({"height": 0.01, "bevel": 0.001, "fill": "#FF0000", "flip": flip});
            let settings = json!({"mode": mode, "invert": false});
            let mut args = Plate::args(json!([image("left.png", [0.3, 0.3], settings, shape)]));
            args["at"]["point"] = json!([0.25, 0, 0]);
            args["mirror"] = json!("x");
            p.0.call("paint_decal", args);
            // The drawing goes from 0.1 to 0.4, its white part to 0.2.
            let copy = |x: f32| p.height(x, 0.0) > 0.009;
            assert!(copy(0.15) && !copy(0.35));
            assert_eq!((copy(-0.15), copy(-0.35)), (flip, !flip), "{mode}");
        }
    }
    // Over the plane of symmetry, no part is twice as high.
    p.file("white.png", &gray(16, 16, |_, _| 1.0));
    for mode in ["mask", "height"] {
        let shape = image(
            "white.png",
            [0.3, 0.3],
            json!({"mode": mode}),
            json!({"height": 0.01}),
        );
        let mut args = Plate::args(json!([shape]));
        args["at"]["point"] = json!([0.1, 0, 0]);
        args["mirror"] = json!("x");
        p.0.call("paint_decal", args);
        for x in [-0.2, -0.02, 0.0, 0.02, 0.2] {
            near(p.height(x, 0.0), 0.01, 1e-6);
        }
    }
}

#[test]
fn a_mask_is_a_plain_decal_with_color_maps() {
    let p = Plate::new("color", "color");
    p.file("disc.png", &gray(128, 128, |x, y| disc(128, x, y)));
    let red = json!({"fill": "#FF0000"});
    let r = p.draw(json!([image("disc.png", [0.8, 0.8], json!({}), red)]));
    assert_eq!(r.get("warnings"), None, "{r}");
    assert_eq!((p.color(0.0, 0.3), p.color(0.35, 0.35)), (RED, GREY));
    // Antialiased, and faded with `softness`.
    let between = |p: &Plate| {
        let maps = p.maps();
        let c = maps.color.rgba.iter();
        c.filter(|c| **c != RED && **c != GREY).count()
    };
    let crisp = between(&p);
    let soft = json!({"fill": "#FF0000", "softness": 0.05});
    p.draw(json!([image("disc.png", [0.8, 0.8], json!({}), soft)]));
    assert!(crisp > 100 && between(&p) > 5 * crisp, "{crisp}");
}

// ---------------------------------------------------------------- height maps

#[test]
fn mid_grey_is_flat() {
    let p = Plate::new("grey", "pbr");
    let grey8 = |x: u32| if x < 32 { 128.0 / 255.0 } else { 1.0 };
    let grey16 = |x: u32| if x < 32 { 32768 } else { 65535 };
    p.file("8.png", &gray(64, 64, |_, _| 128.0 / 255.0));
    p.file("16.png", &gray16(64, 64, |_, _| 32768));
    p.file("half8.png", &gray(64, 64, |x, _| grey8(x)));
    p.file("half16.png", &gray16(64, 64, |x, _| grey16(x)));
    for (file, half) in [("8.png", "half8.png"), ("16.png", "half16.png")] {
        let shape = |f| {
            image(
                f,
                [0.8, 0.8],
                json!({"mode": "height"}),
                json!({"height": 0.05}),
            )
        };
        let r = p.draw(json!([shape(file)]));
        assert_eq!(r["images"][0]["covered_pct"], json!(0.0));
        assert_eq!(p.maps().normal, None, "{file}: no slope");
        assert_eq!(p.height(0.1, 0.1), 0.0);
        // Beside a slope too, up to the blur of 8 bits.
        let r = p.draw(json!([shape(half)]));
        assert_eq!(r["images"][0]["covered_pct"], json!(50.0));
        let maps = p.maps();
        let t = maps.normal.as_ref().unwrap();
        for x in [-0.38, -0.2, -0.08] {
            assert_eq!(p.height(x, 0.1), 0.0);
            assert_eq!(p.texel(t, x, 0.1), [128, 128, 255, 255]);
        }
        near(p.height(0.2, 0.1), 0.05, 1e-6);
    }
}

#[test]
fn white_stands_out_and_black_is_sunk() {
    let p = Plate::new("sunk", "pbr");
    // From the left: white, mid-grey, half as dark as the last, dark.
    let bands = [255, 128, 96, 64];
    p.file(
        "bands.png",
        &gray(80, 20, |x, _| bands[(x / 20) as usize] as f32 / 255.0),
    );
    let at = [(-0.3, 0.0), (-0.1, 0.0), (0.1, 0.0), (0.3, 0.0)];
    let draw = |height: f32| {
        let shape = json!({"height": height, "bevel": 0.001});
        p.draw(json!([image(
            "bands.png",
            [0.8, 0.2],
            json!({"mode": "height"}),
            shape
        )]));
        p.heights(&at)
    };
    for (h, (local, sunk)) in
        draw(0.01)
            .iter()
            .zip([(0.01, 0.0), (0.0, 0.0), (-0.0025, 0.5), (-0.005, 1.0)])
    {
        near(h.local, local, 1e-5);
        near(h.sunk, sunk, 1e-3);
    }
    // A negative height engraves the white part.
    for (h, (local, sunk)) in
        draw(-0.01)
            .iter()
            .zip([(-0.01, 1.0), (0.0, 0.0), (0.0025, 0.0), (0.005, 0.0)])
    {
        near(h.local, local, 1e-5);
        near(h.sunk, sunk, 1e-3);
    }
    // The bevel fades the border of the image, and nothing else.
    let shape = json!({"height": 0.01, "bevel": 0.05, "bevel_curve": "linear"});
    p.draw(json!([image(
        "bands.png",
        [0.8, 0.2],
        json!({"mode": "height"}),
        shape
    )]));
    near(p.height(-0.39, 0.0), 0.002, 1e-5);
    near(p.height(-0.3, 0.09), 0.002, 1e-5);
    near(p.height(-0.26, 0.0), 0.01, 1e-5);
}

#[test]
fn eight_bit_ramps_have_no_steps() {
    let p = Plate::new("ramp", "pbr");
    // 256 px over 128 levels: a step every other pixel.
    let level = |x: u32| (64 + x / 2) as f32 / 255.0;
    p.file("ramp.png", &gray(256, 32, |x, _| level(x)));
    // The slopes along x, across one texel.
    let slopes = |smooth: Value| {
        let mut settings = json!({"mode": "height"});
        if !smooth.is_null() {
            settings["smooth"] = smooth;
        }
        let shape = image(
            "ramp.png",
            [0.9, 0.2],
            settings,
            json!({"height": 0.1, "bevel": 0.01}),
        );
        p.draw(json!([shape]));
        let texel = 1.0 / RES as f32;
        let at: Vec<(f32, f32)> = (0..180)
            .map(|i| (-0.4 + i as f32 * texel * 1.01, 0.0))
            .collect();
        let h = p.heights(&at);
        let slopes: Vec<f32> = h.windows(2).map(|w| w[1].local - w[0].local).collect();
        let middle = slopes.iter().sum::<f32>() / slopes.len() as f32;
        let off = slopes.iter().map(|s| (s / middle - 1.0).abs());
        off.fold(0.0, f32::max)
    };
    let (default, raw) = (slopes(Value::Null), slopes(json!(0)));
    assert!(default < 0.2, "{default}");
    assert!(raw > 0.5, "the ramp has steps to hide: {raw}");
}

#[test]
fn sixteen_bits_are_kept() {
    let p = Plate::new("sixteen", "pbr");
    // A ramp that is a single level of 8 bits.
    p.file("fine.png", &gray16(64, 8, |x, _| 33000 + x as u16));
    let shape = image(
        "fine.png",
        [0.8, 0.1],
        json!({"mode": "height"}),
        json!({"height": 1, "bevel": 0.001}),
    );
    p.draw(json!([shape]));
    let at = |x: u32| ((x as f32 + 0.5) / 64.0 - 0.5) * 0.8;
    for x in [1, 20, 62] {
        // Not blurred by default either.
        let want = (232 + x) as f32 / 32767.0;
        near(p.height(at(x), 0.0), want, 1e-6);
    }
    p.read(|o| {
        let stored = o.images.values().next().unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(&stored.png))
            .read_info()
            .unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!(
            (info.color_type, info.bit_depth),
            (png::ColorType::Grayscale, png::BitDepth::Sixteen)
        );
        assert_eq!(buf[..4], [0x80, 0xE8, 0x80, 0xE9]);
    });
}

#[test]
fn a_height_map_needs_its_height() {
    let p = Plate::new("amplitude", "pbr");
    p.file("white.png", &gray(8, 8, |_, _| 1.0));
    let before = p.read(|o| o.version);
    let map = |shape| image("white.png", [0.5, 0.5], json!({"mode": "height"}), shape);
    for shape in [
        json!({}),
        json!({"fill": "#FF0000"}),
        json!({"metallic": 1, "height": 0}),
    ] {
        let e = p.refused(map(shape));
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert!(
            e.message.contains("`height`") && e.message.contains("amplitude"),
            "{}",
            e.message
        );
    }
    // A mask follows the rule of the other shapes.
    let e = p.refused(image("white.png", [0.5, 0.5], json!({}), json!({})));
    assert!(e.message.contains("nothing to draw"), "{}", e.message);
    let red = json!({"fill": "#FF0000"});
    let e = p.refused(image("white.png", [0.5, 0.5], json!({"smooth": 1}), red));
    assert!(e.message.contains("smooth"), "{}", e.message);
    assert_eq!(p.read(|o| (o.version, o.images.len())), (before, 0));
}

// ---------------------------------------------------------------- files

/// The same bakes, and the drawing at its place.
fn assert_same(p: &Plate, want: &MapSet, when: &str) {
    p.read(|o| assert!(*fm_paint::baked_maps(o) == *want, "after {when}"));
}

#[test]
fn images_survive_batch_undo_checkpoint_and_reload() {
    let p = Plate::new("survive", "pbr");
    p.file("disc.png", &gray(64, 64, |x, y| disc(64, x, y)));
    p.file("map.png", &gray(64, 64, |x, _| x as f32 / 63.0));
    let shapes = json!([
        image(
            "disc.png",
            [0.8, 0.8],
            json!({}),
            json!({"fill": "#FF0000", "height": 0.01})
        ),
        image(
            "map.png",
            [0.4, 0.4],
            json!({"mode": "height"}),
            json!({"height": 0.02})
        ),
    ]);
    let mut args = Plate::args(shapes);
    args.as_object_mut().unwrap().remove("object");
    let r = p.0.call(
        "batch",
        json!({"object": "plate", "calls": [{"tool": "paint_decal", "args": args}]}),
    );
    assert_eq!(r.json["results"][0]["images"].as_array().unwrap().len(), 2);
    for f in ["disc.png", "map.png"] {
        std::fs::remove_file(p.path(f)).unwrap();
    }
    let want = p.maps();
    assert!(want.normal.is_some());
    assert_eq!(p.color(0.0, 0.3), RED);
    assert!(p.height(0.15, 0.0) > 0.015 && p.height(0.0, 0.3) > 0.009);

    let object = json!({"object": "plate"});
    let named = json!({"object": "plate", "name": "drawn"});
    p.0.call("checkpoint", named.clone());
    p.0.call("undo", object.clone());
    assert_eq!(p.color(0.0, 0.3), GREY);
    p.0.call("redo", object.clone());
    assert_same(&p, &want, "redo");
    p.0.call("remove_decal", json!({"object": "plate", "name": "logo"}));
    assert_eq!(p.maps().normal, None);
    p.0.call("undo", object.clone());
    assert_same(&p, &want, "undo");
    p.0.call("remove_decal", json!({"object": "plate", "name": "logo"}));
    p.0.call("rollback", named.clone());
    assert_same(&p, &want, "rollback");

    // Removed again: the file still has the images, for the checkpoint.
    p.0.call("remove_decal", json!({"object": "plate", "name": "logo"}));
    let saved = p.read(|o| fm_tools::store::encode(o).unwrap());
    p.0.call("rollback", named.clone());
    let drawn = p.read(|o| fm_tools::store::encode(o).unwrap());
    p.0.call("delete_object", object);
    for (bytes, rollback) in [(drawn, false), (saved, true)] {
        let env = Env::new(&format!("m16-image-reload-{rollback}"));
        let o = fm_tools::store::decode(&bytes, "test").unwrap();
        env.engine.insert_object_quiet(o).unwrap();
        let p = Plate(env);
        if rollback {
            assert_eq!(p.maps().normal, None);
            p.0.call("rollback", named.clone());
        }
        assert_same(&p, &want, "reload");
    }
}

#[test]
fn bad_images_are_refused() {
    let p = Plate::new("bad", "pbr");
    let good = gray(300, 300, |x, y| {
        ((x * 7919 + y * 104729) % 251) as f32 / 250.0
    });
    p.file("good.png", &good);
    p.file("text.png", b"this is not an image");
    p.file("empty.png", b"");
    p.file("cut.png", &good[..good.len() / 2]);
    let mut damaged = good.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 0x55;
    p.file("damaged.png", &damaged);
    p.file("wide.png", &gray(8193, 1, |_, _| 1.0));
    // A header that announces a huge image, and nothing behind it.
    p.file("hollow.png", &{
        let mut head = gray(8192, 8192, |_, _| 0.0);
        head.truncate(200);
        head
    });
    std::fs::create_dir_all(p.path("folder.png")).unwrap();
    let before = p.read(|o| (o.version, o.state.clone()));
    let red = || json!({"fill": "#FF0000"});
    for (file, code, says) in [
        ("text.png", ErrorCode::InvalidArgument, "not a PNG or JPEG"),
        ("empty.png", ErrorCode::InvalidArgument, "not a PNG or JPEG"),
        ("cut.png", ErrorCode::InvalidArgument, "PNG"),
        ("damaged.png", ErrorCode::InvalidArgument, "PNG"),
        ("wide.png", ErrorCode::InvalidArgument, "8192"),
        ("hollow.png", ErrorCode::InvalidArgument, "PNG"),
        ("missing.png", ErrorCode::NotFound, "missing.png"),
        ("folder.png", ErrorCode::NotFound, "folder.png"),
        ("", ErrorCode::InvalidArgument, "path"),
        (
            "https://example.com/a.png",
            ErrorCode::InvalidArgument,
            "network",
        ),
    ] {
        let e = p.refused(image(file, [0.5, 0.5], json!({}), red()));
        assert_eq!(e.code, code, "{file}: {}", e.message);
        assert!(e.message.contains(says), "{file}: {}", e.message);
    }
    for (settings, says) in [
        (json!({"size": [0, 1]}), "size"),
        (json!({"size": [1, -1]}), "size"),
        (json!({"size": [1, 1e300]}), "size"),
        (json!({"mode": "height", "smooth": -1}), "smooth"),
        (json!({"mode": "height", "smooth": 1e9}), "smooth"),
    ] {
        let shape = json!({"height": 0.01});
        let e = p.refused(image("good.png", [0.5, 0.5], settings, shape));
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert!(e.message.contains(says), "{}", e.message);
    }
    // One kind per shape.
    let mut both = image("good.png", [0.5, 0.5], json!({}), red());
    both["ellipse"] = json!({"size": [1, 1]});
    assert!(p.refused(both).message.contains("image"));
    // A good image before a bad one is not kept either.
    let shapes = json!([
        image("good.png", [0.5, 0.5], json!({}), red()),
        image("text.png", [0.5, 0.5], json!({}), red())
    ]);
    let e = p.0.err("paint_decal", Plate::args(shapes));
    assert!(e.message.starts_with("shape 1"), "{}", e.message);
    let mut nowhere = Plate::args(json!([image("good.png", [0.5, 0.5], json!({}), red())]));
    nowhere["at"]["point"] = json!([5, 0, 0]);
    p.0.err("paint_decal", nowhere);
    assert_eq!(p.read(|o| (o.version, o.state.clone())), before);
    assert_eq!(p.read(|o| o.images.len()), 0);
    // An absolute path out of the project is read, as for reference pictures.
    let outside = std::env::temp_dir().join(format!("m16-out-{}.png", std::process::id()));
    std::fs::write(&outside, &good).unwrap();
    p.draw(json!([image(
        outside.to_str().unwrap(),
        [0.5, 0.5],
        json!({}),
        red()
    )]));
    std::fs::remove_file(outside).unwrap();
}

#[test]
fn only_files_of_a_reasonable_size_are_read() {
    let p = Plate::new("size", "pbr");
    let sparse = |name: &str, len: u64| {
        let f = std::fs::File::create(p.path(name)).unwrap();
        f.set_len(len).unwrap();
    };
    let limit = 64 << 20;
    sparse("large.png", limit + 1);
    // Read, and then refused for what it holds.
    sparse("limit.png", limit);
    let decal = |file: &str| {
        let red = json!({"fill": "#FF0000"});
        p.refused(image(file, [0.5, 0.5], json!({}), red))
    };
    let compare = |file: &str| {
        let args = json!({"object": "plate", "reference": file});
        p.0.err("compare_reference", args)
    };
    for e in [decal("large.png"), compare("large.png")] {
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert!(
            e.message.contains("large.png") && e.message.contains("at most 64 MB"),
            "{}",
            e.message
        );
    }
    for e in [decal("limit.png"), compare("limit.png")] {
        assert!(e.message.contains("not a PNG or JPEG"), "{}", e.message);
    }
    // A device never ends, whatever size it tells.
    #[cfg(unix)]
    for e in [decal("/dev/zero"), compare("/dev/zero")] {
        assert!(
            e.message.contains("/dev/zero is not a regular file"),
            "{}",
            e.message
        );
    }
    for name in ["large.png", "limit.png"] {
        std::fs::remove_file(p.path(name)).unwrap();
    }
}

#[test]
fn odd_masks_do_not_crash() {
    let p = Plate::new("odd", "pbr");
    p.file("dot.png", &gray(1, 1, |_, _| 1.0));
    p.file("no_dot.png", &gray(1, 1, |_, _| 0.0));
    p.file("black.png", &gray(40, 30, |_, _| 0.0));
    p.file("white.png", &gray(40, 30, |_, _| 1.0));
    p.file("row.png", &gray(9, 1, |x, _| (x % 2) as f32));
    p.file("column.png", &gray(1, 9, |_, y| (y % 2) as f32));
    p.file("noise.png", &gray(9, 9, |x, y| ((x + y) % 2) as f32));
    let points: Vec<(f32, f32)> = (0..441)
        .map(|i| ((i % 21) as f32 * 0.05 - 0.5, (i / 21) as f32 * 0.05 - 0.5))
        .collect();
    for (file, covered) in [
        ("dot.png", Some(100.0)),
        ("no_dot.png", Some(0.0)),
        ("black.png", Some(0.0)),
        ("white.png", Some(100.0)),
        ("row.png", None),
        ("column.png", None),
        ("noise.png", None),
    ] {
        for invert in [false, true] {
            for mode in ["mask", "height"] {
                let mut args = Plate::args(json!([image(
                    file,
                    [0.6, 0.4],
                    json!({"mode": mode, "invert": invert}),
                    json!({"height": 0.01, "fill": "#FF0000"})
                )]));
                args["mirror"] = json!("x");
                let r = p.0.call("paint_decal", args).json;
                for h in p.heights(&points) {
                    assert!(
                        h.local.is_finite() && h.local.abs() < 0.0101,
                        "{file} {h:?}"
                    );
                    assert!((0.0..=1.0).contains(&h.sunk), "{file} {h:?}");
                }
                p.maps();
                if mode == "height" {
                    continue;
                }
                let got = r["images"][0]["covered_pct"].as_f64().unwrap();
                let about = warnings(&r).into_iter().filter(|w| w.contains("invert"));
                match covered {
                    Some(c) => {
                        assert_eq!(got, if invert { 100.0 - c } else { c }, "{file}");
                        assert_eq!(about.count(), 1, "{r}");
                        // All of the rectangle, or nothing of it.
                        assert_eq!(p.color(0.25, 0.15) == RED, got == 100.0, "{file}");
                    }
                    None => {
                        assert!(got > 0.0 && got < 100.0);
                        assert_eq!(about.count(), 0, "{r}");
                    }
                }
            }
        }
    }
}

#[test]
fn large_images_are_reduced() {
    let p = Plate::new("large", "pbr");
    // Stripes of one pixel average to grey, on the left of a white part.
    p.file(
        "large.png",
        &gray(
            3000,
            1500,
            |x, _| if x < 1500 { (x % 2) as f32 } else { 1.0 },
        ),
    );
    let shape = json!({"height": 0.01, "bevel": 0.001});
    p.draw(json!([image(
        "large.png",
        [0.8, 0.4],
        json!({"mode": "height"}),
        shape
    )]));
    p.read(|o| {
        let stored = &o.images.values().next().unwrap().png;
        let r = png::Decoder::new(std::io::Cursor::new(stored))
            .read_info()
            .unwrap();
        assert_eq!(r.info().size(), (1024, 512));
    });
    near(p.height(0.2, 0.0), 0.01, 1e-5);
    let greys: Vec<(f32, f32)> = (0..50).map(|i| (-0.35 + i as f32 * 0.006, 0.0)).collect();
    let h = p.heights(&greys);
    let mean = h.iter().map(|h| h.local).sum::<f32>() / h.len() as f32;
    near(mean, 0.0, 3e-4);
}

// ---------------------------------------------------------------- what the tools say

#[test]
fn list_decals_tells_images() {
    let p = Plate::new("list", "pbr");
    p.file("disc.png", &gray(64, 64, |x, y| disc(64, x, y)));
    let red = json!({"fill": "#FF0000"});
    p.draw(json!([
        {"ellipse": {"size": [0.9, 0.9]}, "fill": "#00FF00"},
        image("disc.png", [0.5, 0.25], json!({}), red),
        image("disc.png", [0.5, 0.5], json!({"mode": "height"}), json!({"height": 0.01})),
    ]));
    let r = p.0.call("list_decals", json!({"object": "plate"})).json;
    assert_eq!(
        r["decals"][0]["images"],
        json!([{"shape": 1, "mode": "mask", "size": [0.5, 0.25]},
               {"shape": 2, "mode": "height", "size": [0.5, 0.5]}])
    );
    assert_eq!(r["decals"][0]["has"], json!(["color", "relief"]));
    // A drawing without any does not speak of images.
    let r = p.draw(json!([{"ellipse": {"size": [0.9, 0.9]}, "fill": "#00FF00"}]));
    assert_eq!(r.get("images"), None);
    let r = p.0.call("list_decals", json!({"object": "plate"})).json;
    assert_eq!(r["decals"][0].get("images"), None);
}

#[test]
fn too_fine_images_are_reported() {
    let p = Plate::new("fine", "pbr");
    // A line of 4 px in 64, thinner elsewhere.
    let line = |x: u32, y: u32| ((30..34).contains(&y) && (x < 32 || y < 31)) as u8 as f32;
    p.file("line.png", &gray(64, 64, line));
    let mask = |size: f32, shape: Value| {
        let r = p.draw(json!([image("line.png", [size, size], json!({}), shape)]));
        warnings(&r)
    };
    let texel = 1.0 / RES as f32;
    let engraved = json!({"height": -0.01, "bevel": 0.01});
    // 4 / 64 of the size, in texels.
    assert!(mask(50.0 * texel, engraved.clone()).is_empty());
    let w = mask(41.0 * texel, engraved);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("image in drawing 'logo'")
            && w[0].contains("2.5 texels")
            && w[0].contains("resolution 512"),
        "{w:?}"
    );
    // In color, as for other shapes.
    let red = json!({"fill": "#FF0000"});
    assert!(mask(40.0 * texel, red.clone()).is_empty());
    let w = mask(16.0 * texel, red);
    assert!(w.len() == 1 && w[0].contains("1.0 texels wide"), "{w:?}");

    // A height map: pixels smaller than the texels.
    p.file("map.png", &gray(64, 64, |x, _| x as f32 / 63.0));
    let map = |size: f32| {
        let shape = image(
            "map.png",
            [size, size],
            json!({"mode": "height"}),
            json!({"height": 0.01}),
        );
        warnings(&p.draw(json!([shape])))
    };
    assert!(map(70.0 * texel).is_empty());
    let w = map(40.0 * texel);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("pixels of image in drawing 'logo'") && w[0].contains("resolution 512"),
        "{w:?}"
    );
    // The bevel of a height map matters when the border is not neutral.
    let thin = |file: &str| {
        let shape = json!({"height": 0.01, "bevel": 0.001});
        warnings(&p.draw(json!([image(
            file,
            [0.8, 0.8],
            json!({"mode": "height"}),
            shape
        )])))
    };
    p.file(
        "neutral.png",
        &gray(64, 64, |x, y| {
            let middle = (16..48).contains(&x) && (16..48).contains(&y);
            if middle { 1.0 } else { 128.0 / 255.0 }
        }),
    );
    assert!(thin("neutral.png").is_empty());
    assert!(thin("map.png")[0].contains("bevel in drawing 'logo'"));
}

#[test]
fn a_batch_only_adds_images_when_it_succeeds() {
    let p = Plate::new("batch", "pbr");
    p.file("disc.png", &gray(16, 16, |x, y| disc(16, x, y)));
    // One image on show, and one that only undo can bring back.
    for (file, level) in [("undone.png", 0.6), ("shown.png", 1.0)] {
        p.file(file, &gray(16, 16, |x, _| level * (x % 2) as f32));
        let mut args = Plate::args(json!([image(
            file,
            [0.5, 0.5],
            json!({}),
            json!({"height": 0.01})
        )]));
        args["name"] = json!("first");
        p.0.call("paint_decal", args);
    }
    let kept = p.read(|o| o.images.clone());
    assert_eq!(kept.len(), 2);
    let mut args = Plate::args(json!([image(
        "disc.png",
        [0.5, 0.5],
        json!({}),
        json!({"fill": "#FF0000"})
    )]));
    args.as_object_mut().unwrap().remove("object");
    let draw = json!({"tool": "paint_decal", "args": args});
    let fails = json!({"tool": "remove_decal", "args": {"name": "nothing"}});
    p.0.err("batch", json!({"object": "plate", "calls": [draw, fails]}));
    assert_eq!(p.read(|o| o.images.clone()), kept);
    p.0.call("batch", json!({"object": "plate", "calls": [draw]}));
    let after = p.read(|o| o.images.clone());
    assert_eq!(after.len(), 3);
    for (key, image) in &kept {
        assert_eq!(after.get(key), Some(image));
    }
}
