//! Tools that read several objects at once, while others change these objects.

mod common;
use common::*;
use fm_tools::ToolContext;
use fm_tools::tools::export::preview_glb;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// Boxes `names`, each changed again and again until the returned flag is set.
fn busy_scene(test: &str, names: &[&str]) -> (Arc<Env>, Arc<AtomicBool>) {
    let env = Arc::new(Env::new(test));
    let stop = Arc::new(AtomicBool::new(false));
    for name in names {
        env.call("create_object", json!({"object": name}));
        env.call("create_box", json!({"object": name, "size": [1, 1, 1]}));
    }
    // Several on each object, so that one of them is nearly always waiting.
    for name in names.iter().cycle().take(6) {
        let (env, stop, name) = (env.clone(), stop.clone(), name.to_string());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let change = |o: &mut fm_scene::Object| {
                    let root = o.root();
                    o.node_mut(root).translation.x += 0.001;
                    Ok(())
                };
                env.engine
                    .mutate(&ToolContext::new(&env.engine), &name, change)
                    .expect("the change failed");
                // Without a pause, writers keep readers waiting for very long.
                std::thread::sleep(Duration::from_micros(50));
            }
        });
    }
    (env, stop)
}

const ROUNDS: usize = 80;

/// Run `work` many times in a thread for each order of names. Panics when nothing ends for a
/// while: a thread that waits for a lock cannot be stopped, so they are left behind.
fn all_end(
    env: &Arc<Env>,
    stop: &AtomicBool,
    orders: Vec<Vec<String>>,
    work: impl Fn(&Env, &[String]) + Clone + Send + 'static,
) {
    let (done, wait) = mpsc::channel();
    let count = orders.len();
    for names in orders {
        let (env, done, work) = (env.clone(), done.clone(), work.clone());
        std::thread::spawn(move || {
            for _ in 0..ROUNDS {
                work(&env, &names);
                done.send(()).unwrap();
            }
        });
    }
    drop(done);
    for _ in 0..count * ROUNDS {
        let end = wait.recv_timeout(Duration::from_secs(10));
        assert!(end.is_ok(), "readers and writers wait for each other");
    }
    stop.store(true, Ordering::Relaxed);
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn preview(env: &Env, names: &[String]) {
    let glb = preview_glb(&env.engine, names).unwrap();
    let shown: Vec<_> = glb.versions.iter().map(|(name, _)| name).collect();
    assert_eq!(shown, names.iter().collect::<Vec<_>>());
}

fn export(env: &Env, names: &[String]) {
    let file = format!("{:?}.glb", std::thread::current().id());
    let args = json!({"objects": names, "path": file.replace(['(', ')'], "-")});
    let answer = env.call("export_scene_glb", args).json;
    assert_eq!(answer["objects"], json!(names));
}

const REPEATED: [&str; 100] = ["a"; 100];
const OBJECTS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

fn both_orders() -> Vec<Vec<String>> {
    let mut back = OBJECTS;
    back.reverse();
    vec![names(&OBJECTS), names(&back), names(&OBJECTS), names(&back)]
}

/// A second read lock waits behind a writer, which waits for the first one.
#[test]
fn a_repeated_name_never_blocks_the_preview() {
    let (env, stop) = busy_scene("locks-preview-twice", &["a"]);
    all_end(&env, &stop, vec![names(&REPEATED)], preview);
}

#[test]
fn a_repeated_name_never_blocks_the_export() {
    let (env, stop) = busy_scene("locks-export-twice", &["a"]);
    all_end(&env, &stop, vec![names(&REPEATED)], export);
}

/// One holds `a` and waits for `b`, the other the reverse, each behind a writer.
#[test]
fn opposite_orders_never_block_the_preview() {
    let (env, stop) = busy_scene("locks-preview-orders", &OBJECTS);
    all_end(&env, &stop, both_orders(), preview);
}

#[test]
fn opposite_orders_never_block_the_export() {
    let (env, stop) = busy_scene("locks-export-orders", &OBJECTS);
    all_end(&env, &stop, both_orders(), export);
}

/// Only the locks are shared: a name given twice is still two nodes of the scene, in order.
#[test]
fn a_repeated_name_is_exported_twice() {
    let env = Env::new("locks-same-result");
    for (name, size) in [("b", 1.0), ("a", 2.0)] {
        env.call("create_object", json!({"object": name}));
        env.call(
            "create_box",
            json!({"object": name, "size": [size, size, size]}),
        );
    }
    let glb = preview_glb(&env.engine, &names(&["b", "a", "b"])).unwrap();
    let versions: Vec<_> = glb.versions.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(versions, ["b", "a", "b"]);
    let (json, _) = glb_chunks(&glb.bytes);
    let nodes = json["nodes"].as_array().unwrap();
    let exported: Vec<_> = nodes.iter().map(|n| (&n["name"], &n["mesh"])).collect();
    // Both share one mesh.
    let expected = [
        (json!("b"), json!(0)),
        (json!("a"), json!(1)),
        (json!("b"), json!(0)),
    ];
    assert_eq!(
        exported,
        expected.each_ref().map(|(name, mesh)| (name, mesh))
    );
}
