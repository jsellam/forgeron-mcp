//! M16: PBR maps. First the safety net: what objects saved before them look like, recorded
//! before anything changed. The fixtures and references are never re-blessed.

mod common;
use common::*;
use fm_scene::Object;
use serde_json::{Value, json};
use std::path::PathBuf;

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
