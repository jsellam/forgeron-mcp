//! Lossless compression of the textures of a file.

use oxipng::{Options, optimize_from_memory};
use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::LazyLock;

/// Makes a smaller file of a PNG. `None` when it cannot.
pub type OptimizePng<'a> = dyn Fn(&[u8]) -> Option<Vec<u8>> + Sync + 'a;

/// The threads of every export, apart from those of the bakes for two reasons. A bake that waits
/// for its own tasks takes others from its pool: it would hold its object for as long as a
/// texture takes here. And oxipng spawns tasks, whose panic ends the process unless their pool
/// handles it: one texture is not worth the unsaved work of every agent.
static POOL: LazyLock<Option<ThreadPool>> = LazyLock::new(|| {
    ThreadPoolBuilder::new()
        .thread_name(|i| format!("optimize-{i}"))
        .panic_handler(|_| {})
        .build()
        .ok()
});

/// The same pixels in fewer bytes, as 8-bit RGB when the image is opaque, else RGBA. Palettes,
/// grey and fewer bits could save more, but glTF reads the channels of its maps by name, and not
/// every viewer expands them.
pub fn optimize_png(png: &[u8]) -> Option<Vec<u8>> {
    let options = Options {
        bit_depth_reduction: false,
        palette_reduction: false,
        grayscale_reduction: false,
        ..Options::from_preset(2)
    };
    optimize_from_memory(png, &options).ok()
}

/// See [`crate::Glb::optimize_textures`]; `images` are names and files.
pub(crate) fn optimize_all(images: &mut [(String, Vec<u8>)], optimize: &OptimizePng) {
    if let Some(pool) = &*POOL {
        pool.install(|| shrink(images, optimize));
    }
}

fn shrink(images: &mut [(String, Vec<u8>)], optimize: &OptimizePng) {
    let each = images.par_iter_mut().with_max_len(1);
    each.for_each(|(_, png)| {
        let smaller = catch_unwind(AssertUnwindSafe(|| optimize(png)));
        if let Ok(Some(smaller)) = smaller
            && smaller.len() < png.len()
        {
            *png = smaller;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use png::{BitDepth, ColorType, Decoder, Encoder};
    use std::io::Cursor;

    const SIDE: u32 = 96;

    /// An RGBA file, as the textures are encoded.
    fn encode(rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = Encoder::new(&mut out, SIDE, SIDE);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
        writer.finish().unwrap();
        out
    }

    fn image(pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let all = (0..SIDE * SIDE).flat_map(|i| pixel(i % SIDE, i / SIDE));
        encode(&all.collect::<Vec<u8>>())
    }

    /// The pixels of a file as RGBA, with its color type.
    fn decode(file: &[u8]) -> (ColorType, Vec<u8>) {
        let mut reader = Decoder::new(Cursor::new(file)).read_info().unwrap();
        let mut data = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut data).unwrap();
        let rgba = match info.color_type {
            ColorType::Rgba => data,
            ColorType::Rgb => data
                .chunks(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            other => panic!("{other:?}"),
        };
        (info.color_type, rgba)
    }

    /// The names of the chunks of a file.
    fn chunks(file: &[u8]) -> Vec<String> {
        let mut names = Vec::new();
        let mut at = 8;
        while at < file.len() {
            let length = u32::from_be_bytes(file[at..at + 4].try_into().unwrap());
            names.push(String::from_utf8(file[at + 4..at + 8].to_vec()).unwrap());
            at += 12 + length as usize;
        }
        names
    }

    /// A slope with some noise, as a painted surface has.
    fn rough(x: u32, y: u32) -> u8 {
        let noise = (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761) >> 28;
        (x + y / 2 + noise) as u8
    }

    /// Files with every reason to become a palette, grey, less than 8 bits or a transparent color.
    fn images() -> Vec<(&'static str, ColorType, Vec<u8>)> {
        use ColorType::{Rgb, Rgba};
        let checker = |x: u32, y: u32| (x / 8 + y / 8).is_multiple_of(2);
        vec![
            (
                "color",
                Rgb,
                image(|x, y| [rough(x, y), x as u8, y as u8, 255]),
            ),
            (
                "normal",
                Rgb,
                image(|x, y| [128 + (x % 5) as u8, 128, 250 - (y % 7) as u8, 255]),
            ),
            (
                "orm",
                Rgb,
                image(|x, y| [255, rough(x, y), if checker(x, y) { 255 } else { 0 }, 255]),
            ),
            (
                "three colors",
                Rgb,
                image(|x, y| match (checker(x, y), x > 50) {
                    (true, _) => [200, 30, 30, 255],
                    (_, true) => [20, 30, 230, 255],
                    _ => [255; 4],
                }),
            ),
            ("one color", Rgb, image(|_, _| [90, 60, 30, 255])),
            (
                "grey",
                Rgb,
                image(|x, y| [rough(x, y), rough(x, y), rough(x, y), 255]),
            ),
            (
                "black and white",
                Rgb,
                image(|x, y| {
                    if checker(x, y) {
                        [255; 4]
                    } else {
                        [0, 0, 0, 255]
                    }
                }),
            ),
            // The color under full transparency counts too: viewers blend it at the borders.
            (
                "cut out",
                Rgba,
                image(|x, y| [rough(x, y), 80, 10, if checker(x, y) { 255 } else { 0 }]),
            ),
            (
                "soft",
                Rgba,
                image(|x, y| [rough(y, x), 80, 10, (x + y) as u8]),
            ),
            ("clear", Rgba, image(|x, y| [rough(x, y), 9, 9, 0])),
        ]
    }

    #[test]
    fn pixels_stay_and_the_format_is_plain() {
        for (name, color, file) in images() {
            let small = optimize_png(&file).unwrap();
            assert!(small.len() < file.len(), "{name}: {} bytes", small.len());
            let (written, pixels) = decode(&small);
            assert_eq!(written, color, "{name}");
            assert!(pixels == decode(&file).1, "{name}: other pixels");
            // Bit depth, then compression, filter and interlacing methods.
            assert_eq!((small[24], &small[26..29]), (8, &[0; 3][..]), "{name}");
            let mut names = chunks(&small);
            names.dedup();
            assert_eq!(names, ["IHDR", "IDAT", "IEND"], "{name}");
        }
    }

    #[test]
    fn the_same_bytes_with_any_number_of_threads() {
        let run = |threads| {
            let pool = ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let named = |(name, _, file): (&str, _, _)| (name.to_string(), file);
            let mut files: Vec<_> = images().into_iter().map(named).collect();
            pool.install(|| shrink(&mut files, &optimize_png));
            files
        };
        let first = run(1);
        for threads in [1, 2, 7, 7, 7] {
            assert!(run(threads) == first, "{threads} threads");
        }
    }

    #[test]
    fn a_texture_that_cannot_be_optimized_stays_as_it_is() {
        let file = |name: &str| (name.to_string(), name.as_bytes().to_vec());
        let names = ["fails", "panics", "spawned", "larger", "equal", "works"];
        let mut files: Vec<_> = names.map(file).to_vec();
        optimize_all(&mut files, &|png| match png {
            b"fails" => None,
            b"panics" => panic!("expected by the test"),
            // As oxipng works. Outside of a pool that handles it, this ends the process.
            b"spawned" => {
                let (done, wait) = std::sync::mpsc::channel::<()>();
                rayon::spawn(move || {
                    let _done = done;
                    panic!("expected by the test");
                });
                while wait.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                    rayon::yield_now();
                }
                None
            }
            b"larger" => Some(b"larger than before".to_vec()),
            b"equal" => Some(b"other".to_vec()),
            _ => Some(b"ok".to_vec()),
        });
        let mut expected = names.map(file).to_vec();
        expected[5].1 = b"ok".to_vec();
        assert_eq!(files, expected);
        assert_eq!(optimize_png(b"not a PNG"), None);
        let mut damaged = images().remove(0).2;
        let middle = damaged.len() / 2;
        damaged[middle] ^= 1;
        assert_eq!(optimize_png(&damaged), None);
    }
}
