//! M16: PBR maps. First the safety net: what objects saved before them look like, recorded
//! before anything changed. The fixtures and references are never re-blessed.

mod common;
use common::*;
use fm_scene::decal::{
    Decal, DecalFill, DecalGeom, DecalImage, DecalShape, ImageMode, ImageSamples,
};
use fm_scene::history::Checkpoint;
use fm_scene::paint::{
    BevelCurve, EdgeFinish, EdgeOverride, Finish, FinishOverride, Maps, PaintKind, PaintOp,
    ReliefFinish, ReliefOverride, SurfaceFinish, SurfaceOverride,
};
use fm_scene::{Object, Rgba};
use glam::{Mat4, Vec2};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

/// Face count of the fixtures, and of their checkpoint "before".
const FACES: usize = 12;
const FACES_BEFORE: usize = 6;

/// A recorded file under `tests`. A missing one fails: it is never written by a test.
fn recorded(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The object of the version `v` fixture.
fn fixture(v: u32) -> Object {
    let name = format!("fixtures/v{v}.mfo");
    let bytes = recorded(&name);
    assert_eq!(bytes[8..12], v.to_le_bytes(), "{name}: format version");
    fm_tools::store::decode(&bytes, &name).unwrap()
}

/// Compare the baked texture with `golden/<reference>.png`. Texel by texel, within 1 per
/// channel (libm differs per OS): `check_golden` is far too tolerant for this.
fn assert_bake_is_recorded(o: &Object, reference: &str) {
    let name = format!("golden/{reference}.png");
    let want = fm_render::image::decode(&recorded(&name)).unwrap();
    let got = fm_paint::baked(o);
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
fn glb_chunks(glb: &[u8]) -> (Value, &[u8]) {
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    // 12 bytes of header, then each chunk behind 8 bytes of length and type.
    let (json, rest) = glb[20..].split_at(len);
    (serde_json::from_slice(json).unwrap(), &rest[8..])
}

#[test]
fn color_maps_are_unchanged() {
    let o = fixture(4);
    assert_bake_is_recorded(&o, "m16_v4");
    let baked = fm_paint::baked(&o);

    let env = Env::new("m16-color");
    env.engine.insert_object_quiet(o).unwrap();
    env.call("export_glb", json!({"object": "old", "path": "old.glb"}));
    let glb = std::fs::read(env.engine.project_dir().join("old.glb")).unwrap();
    let (doc, bin) = glb_chunks(&glb);
    let materials: Value = serde_json::from_slice(&recorded("fixtures/v4_materials.json")).unwrap();
    assert_eq!(doc["materials"], materials);
    assert_eq!(doc.get("extensionsUsed"), None);
    for m in doc["materials"].as_array().unwrap() {
        assert_eq!(m.get("extras"), None);
    }
    for list in ["images", "textures", "samplers"] {
        assert_eq!(doc[list].as_array().unwrap().len(), 1, "{list}");
    }
    assert_eq!(
        doc["samplers"][0],
        json!({"magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33071})
    );
    let view = &doc["bufferViews"][doc["images"][0]["bufferView"].as_u64().unwrap() as usize];
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let end = start + view["byteLength"].as_u64().unwrap() as usize;
    let image = fm_render::image::decode(&bin[start..end]).unwrap();
    assert_eq!((image.w, image.h), (baked.width, baked.height));
    assert!(image.px == baked.rgba, "the embedded PNG is not the bake");
    let primitives: Vec<&Value> = doc["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["primitives"].as_array().unwrap())
        .collect();
    assert!(!primitives.is_empty());
    for p in primitives {
        let mut attributes: Vec<&String> = p["attributes"].as_object().unwrap().keys().collect();
        attributes.sort();
        assert_eq!(attributes, ["NORMAL", "POSITION", "TEXCOORD_0"]);
    }
}

#[test]
fn version_3_and_4_files_load_with_their_checkpoints() {
    for v in [3, 4] {
        let o = fixture(v);
        assert_eq!(o.face_count(), FACES, "version {v}");
        assert_bake_is_recorded(&o, &format!("m16_v{v}"));

        let env = Env::new(&format!("m16-load-v{v}"));
        env.engine.insert_object_quiet(o).unwrap();
        env.call("rollback", json!({"object": "old", "name": "before"}));
        env.engine
            .read("old", |o| {
                assert_eq!(o.face_count(), FACES_BEFORE, "version {v}");
                assert_bake_is_recorded(o, &format!("m16_v{v}_before"));
                Ok(())
            })
            .unwrap();
    }
}

/// A decal of one shape that shows an image and sets every relief and material field.
fn image_decal(name: &str, mesh: u32, image: u64) -> Decal {
    Decal {
        name: name.into(),
        mesh,
        to_decal: Mat4::IDENTITY,
        mirrored: None,
        depth: 0.1,
        max_angle: 80.0,
        shapes: vec![DecalShape {
            id: Some("logo".into()),
            geom: DecalGeom::Image {
                image,
                size: Vec2::new(0.2, 0.1),
                mode: ImageMode::Height,
                invert: true,
                smooth: 1.5,
            },
            fill: None,
            opacity: 0.9,
            softness: 0.001,
            clip: None,
            flip: true,
            height: -0.002,
            bevel: 0.001,
            bevel_curve: BevelCurve::CircOut,
            surface: SurfaceOverride {
                metallic: Some(0.8),
                roughness: Some(0.3),
                roughness_variation: Some(0.1),
                emissive: Some(Rgba([9, 8, 7, 255])),
                emissive_strength: Some(4.0),
            },
        }],
    }
}

#[test]
fn version_5_round_trips() {
    let mut o = fixture(4);
    let mesh = *o.state.meshes.keys().next().unwrap();
    let shown = o.add_image(b"shown now".to_vec());
    let kept = o.add_image(b"shown in a checkpoint".to_vec());
    let unused = o.add_image(b"not shown".to_vec());

    let mut state = o.state.clone();
    state.paint.decals.push(image_decal("old_logo", mesh, kept));
    let checkpoint = Checkpoint { state, version: 7 };
    o.history.checkpoints.insert("logo".into(), checkpoint);

    let steel = Rgba([1, 2, 3, 255]);
    let surface = SurfaceOverride {
        metallic: Some(0.1),
        roughness: Some(0.2),
        roughness_variation: Some(0.3),
        emissive: Some(steel),
        emissive_strength: Some(5.0),
    };
    let p = &mut o.state.paint;
    p.maps = Maps::Pbr;
    p.finish = Finish {
        edges: EdgeFinish {
            wear: 0.1,
            wear_tint: steel,
            wear_metallic: 0.2,
            wear_roughness: 0.3,
            round: 0.004,
            ..p.finish.edges
        },
        surface: SurfaceFinish {
            metallic: 0.4,
            roughness: 0.5,
            roughness_variation: 0.6,
            emissive: steel,
            emissive_strength: 7.0,
        },
        relief: ReliefFinish {
            joint: 0.001,
            bevel: 0.002,
            bevel_curve: BevelCurve::CubicIn,
            grain: 0.003,
            grain_scale: 0.02,
            cavity: 0.7,
        },
        ..p.finish
    };
    let mut op = PaintOp::new(None, PaintKind::Fill { color: steel });
    op.finish = FinishOverride {
        edges: EdgeOverride {
            wear: Some(0.6),
            wear_tint: Some(steel),
            wear_metallic: Some(0.7),
            wear_roughness: Some(0.8),
            round: Some(0.009),
            ..Default::default()
        },
        surface,
        relief: ReliefOverride {
            joint: Some(0.01),
            bevel: Some(0.02),
            bevel_curve: Some(BevelCurve::Linear),
            grain: Some(0.03),
            grain_scale: Some(0.04),
            cavity: Some(0.05),
        },
        ..Default::default()
    };
    p.ops.push(op);
    p.find_or_add_material(steel, &surface).unwrap();
    p.decals.push(image_decal("logo", mesh, shown));
    let mut painted = image_decal("painted", mesh, shown);
    painted.shapes[0].fill = Some(DecalFill::Flat(steel));
    p.decals.push(painted);

    let bytes = fm_tools::store::encode(&o).unwrap();
    assert_eq!(bytes[8..12], 5u32.to_le_bytes());
    // Undo may still bring the unused image back in the live object.
    assert!(o.images.contains_key(&unused));

    let back = fm_tools::store::decode(&bytes, "test").unwrap();
    assert_eq!(back.state, o.state);
    assert_eq!(back.history.checkpoints.len(), o.history.checkpoints.len());
    for (name, c) in &o.history.checkpoints {
        let b = &back.history.checkpoints[name];
        assert_eq!((&b.state, b.version), (&c.state, c.version), "{name}");
    }
    assert_eq!(back.images.len(), 2);
    assert_eq!(back.images[&shown], o.images[&shown]);
    assert_eq!(back.images[&kept], o.images[&kept]);
}

#[test]
fn decoded_pixels_are_not_part_of_an_image() {
    let a = DecalImage::new(b"png".to_vec());
    let b = a.clone();
    let samples = ImageSamples {
        w: 1,
        h: 1,
        v: vec![1.0],
        distance: vec![0.0],
    };
    a.samples.set(Arc::new(samples)).unwrap();
    assert_eq!(a, b);
}
