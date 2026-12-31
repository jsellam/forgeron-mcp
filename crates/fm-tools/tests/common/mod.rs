//! Shared helpers for the milestone tests: a tool environment and reference assets.
#![allow(dead_code)]

use fm_tools::{Engine, EngineConfig, ToolContext, ToolOutput, registry};
use serde_json::{Value, json};

pub struct Env {
    pub engine: Engine,
    pub reg: fm_tools::Registry,
}

impl Env {
    pub fn new(name: &str) -> Env {
        let dir =
            std::env::temp_dir().join(format!("forgeron-mcp-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Env {
            engine: Engine::new(EngineConfig::new(&dir)),
            reg: registry(),
        }
    }
    pub fn call(&self, tool: &str, args: Value) -> ToolOutput {
        match self
            .reg
            .call(&ToolContext::new(&self.engine), tool, args.clone())
        {
            Ok(o) => o,
            Err(e) => panic!("{tool} {args} failed: {e:?}"),
        }
    }
    pub fn err(&self, tool: &str, args: Value) -> fm_tools::ToolError {
        self.reg
            .call(&ToolContext::new(&self.engine), tool, args)
            .expect_err("expected an error")
    }
}

pub fn build_house(env: &Env) {
    env.call("create_object", json!({"object": "house"}));
    let b = env.call(
        "create_box",
        json!({"object": "house", "size": [4, 3, 4], "center": [0, 1.5, 0]}),
    );
    let top = b.json["faces"]["top"].as_str().unwrap().to_string();
    env.call(
        "extrude",
        json!({"object": "house", "selector": top, "distance": 1.6, "group": "roof"}),
    );
    env.call(
        "scale",
        json!({"object": "house", "selector": top, "factor": [1, 1, 0.02]}),
    );
    env.call("inset", json!({"object": "house", "selector": b.json["faces"]["front"], "thickness": 0.6, "depth": -0.1}));
}

pub fn build_car(env: &Env) {
    env.call("create_object", json!({"object": "car"}));
    let b = env.call("create_box", json!({"object": "car", "size": [1.6, 0.6, 3.6], "center": [0, 0.6, 0], "segments": [1, 1, 3]}));
    // cabin: extrude the middle top face
    let g = env.call("select_faces", json!({"object": "car", "selector": {"all_of": [{"normal": {"direction": [0, 1, 0]}}, {"position": {"axis": "z", "min": -0.5, "max": 0.5}}]}}));
    let mid = g.json["faces"].as_str().unwrap().to_string();
    env.call(
        "inset",
        json!({"object": "car", "selector": mid, "thickness": 0.1}),
    );
    env.call(
        "extrude",
        json!({"object": "car", "selector": mid, "distance": 0.5}),
    );
    env.call(
        "scale",
        json!({"object": "car", "selector": mid, "factor": [0.85, 1, 0.8]}),
    );
    let _ = b;
    env.call("create_cylinder", json!({"object": "car", "node": "wheel_fl", "parent": "car", "radius": 0.35, "height": 0.25, "segments": 12, "rotation_deg": [0, 0, 90]}));
    env.call(
        "set_transform",
        json!({"object": "car", "node": "wheel_fl", "position": [0.85, 0.35, 1.1]}),
    );
    for (n, p) in [
        ("wheel_fr", [-0.85, 0.35, 1.1]),
        ("wheel_rl", [0.85, 0.35, -1.1]),
        ("wheel_rr", [-0.85, 0.35, -1.1]),
    ] {
        env.call(
            "instance_node",
            json!({"object": "car", "source": "wheel_fl", "node": n, "transform": {"position": p}}),
        );
    }
}

/// The scene of the version 3 and 4 fixtures (`tests/fixtures`): an unwrapped 1 m crate
/// painted with two materials and a decal, a checkpoint "before", then a second box.
pub fn old_scene(env: &Env) {
    env.call("create_object", json!({"object": "old"}));
    let b = env.call(
        "create_box",
        json!({"object": "old", "size": [1, 1, 1], "center": [0, 0.5, 0]}),
    );
    let unwrap = json!({"object": "old", "method": "box", "options": {"resolution": 256}});
    env.call("unwrap", unwrap.clone());
    env.call(
        "set_paint_mode",
        json!({"object": "old", "mode": "texture", "resolution": 256}),
    );
    env.call(
        "paint_material",
        json!({"object": "old", "selector": {"all": true}, "preset": "wood_planks"}),
    );
    env.call(
        "paint_material",
        json!({"object": "old", "selector": b.json["faces"]["top"], "preset": "stone_bricks"}),
    );
    env.call(
        "paint_decal",
        json!({"object": "old", "name": "badge",
        "at": {"point": [0, 0.5, 0.5], "normal": [0, 0, 1]},
        "shapes": [
            {"ellipse": {"size": [0.5, 0.4]}, "fill": "#C0392B"},
            {"stroke": {"points": [[-0.18, 0], [0.18, 0]], "width": 0.08}, "fill": "#F4F1E8"},
        ]}),
    );
    env.call("checkpoint", json!({"object": "old", "name": "before"}));
    env.call(
        "create_box",
        json!({"object": "old", "size": [0.5, 0.5, 0.5], "center": [1.2, 0.25, 0]}),
    );
    env.call("unwrap", unwrap);
}

fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let dec = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut r = dec.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    let ch = info.color_type.samples();
    let rgb: Vec<u8> = buf.chunks(ch).flat_map(|p| [p[0], p[1], p[2]]).collect();
    (info.width, info.height, rgb)
}

/// Compare a PNG with `tests/golden/<name>.png` (same tolerance as fm-render's goldens:
/// at most 0.5 % of pixels may differ by more than 24 in a channel). Writes the golden
/// when missing or with `FORGERON_MCP_BLESS=1`; look at it before keeping it.
pub fn check_golden(name: &str, png: &[u8]) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.png"));
    if std::env::var_os("FORGERON_MCP_BLESS").is_some() || !path.exists() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, png).unwrap();
        eprintln!("wrote {}", path.display());
        return;
    }
    let (w0, h0, a) = decode_png(&std::fs::read(&path).unwrap());
    let (w1, h1, b) = decode_png(png);
    assert_eq!((w0, h0), (w1, h1), "{name}: image size changed");
    let bad = a
        .chunks(3)
        .zip(b.chunks(3))
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 24))
        .count();
    let limit = (w0 * h0) as usize / 200;
    if bad > limit {
        let out = std::env::temp_dir().join(format!("forgeron-mcp-golden-{name}.png"));
        std::fs::write(&out, png).unwrap();
        panic!(
            "{name}: {bad} pixels differ (limit {limit}); new render written to {}",
            out.display()
        );
    }
}

/// A recorded file under `tests`. A missing one fails: it is never written by a test.
pub fn recorded(name: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The object of the version `v` fixture.
pub fn fixture(v: u32) -> fm_scene::Object {
    let name = format!("fixtures/v{v}.mfo");
    let bytes = recorded(&name);
    assert_eq!(bytes[8..12], v.to_le_bytes(), "{name}: format version");
    fm_tools::store::decode(&bytes, &name).unwrap()
}

/// Compare a texture with `golden/<reference>.png`. Texel by texel, within 1 per channel
/// (libm differs per OS): `check_golden` is far too tolerant for this.
pub fn assert_is_recorded(got: &fm_scene::paint::Texture, reference: &str) {
    let name = format!("golden/{reference}.png");
    let want = fm_render::image::decode(&recorded(&name)).unwrap();
    assert_eq!((got.width, got.height), (want.w, want.h), "{name}: size");
    let bad: Vec<_> = got
        .rgba
        .iter()
        .zip(&want.px)
        .enumerate()
        .filter(|(_, (a, b))| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 1))
        .collect();
    assert!(
        bad.is_empty(),
        "{name}: {} texels differ, first (index, (baked, recorded)): {:?}",
        bad.len(),
        bad[0]
    );
}

/// The JSON and binary chunks of a GLB file.
pub fn glb_chunks(glb: &[u8]) -> (Value, &[u8]) {
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    // 12 bytes of header, then each chunk behind 8 bytes of length and type.
    let (json, rest) = glb[20..].split_at(len);
    (serde_json::from_slice(json).unwrap(), &rest[8..])
}

/// The pixels of an image of a GLB as RGBA. Opaque textures are exported as RGB.
pub fn rgba(image: &gltf::image::Data) -> Vec<u8> {
    match image.format {
        gltf::image::Format::R8G8B8A8 => image.pixels.clone(),
        gltf::image::Format::R8G8B8 => {
            let pixels = image.pixels.chunks(3);
            pixels.flat_map(|p| [p[0], p[1], p[2], 255]).collect()
        }
        other => panic!("{other:?}"),
    }
}
