//! The app icon, drawn in code: a band-limited sawtooth (what a subtractive synth starts from) on a
//! dark rounded square, on Apple's icon grid (an 824 point square centred on a 1024 point canvas).
//! All lengths below are in those points.

use std::f64::consts::TAU;
use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::Path;

const CANVAS: f64 = 1024.0;
const CENTRE: f64 = CANVAS / 2.0;
const HALF_SIDE: f64 = 412.0;
const CORNER: f64 = 185.4;

/// The trace runs from `TRACE_LEFT` to `TRACE_RIGHT`, one point per canvas point.
const TRACE_LEFT: u32 = 212;
const TRACE_RIGHT: u32 = 812;
const CYCLES: f64 = 2.0;
const HARMONICS: u32 = 6;
const AMPLITUDE: f64 = 130.0;
const HALF_WIDTH: f64 = 24.0;
/// Keeps the trace visible in the smallest sizes, in pixels.
const MIN_HALF_WIDTH_PIXELS: f64 = 0.7;

const TOP: [f64; 3] = [42.0, 46.0, 53.0]; // the dark theme's `surface-2`
const BOTTOM: [f64; 3] = [16.0, 18.0, 22.0];
const AXIS: [f64; 3] = [138.0, 144.0, 155.0]; // `border`
const TRACE: [f64; 3] = [79.0, 209.0, 197.0]; // `accent`

/// The files `iconutil` expects in an `.iconset`, with their width in pixels.
pub fn iconset_entries() -> impl Iterator<Item = (String, u32)> {
    [16, 32, 128, 256, 512].into_iter().flat_map(|points| {
        [
            (format!("icon_{points}x{points}.png"), points),
            (format!("icon_{points}x{points}@2x.png"), points * 2),
        ]
    })
}

/// The icon as `size` x `size` pixels of straight-alpha RGBA.
pub fn render(size: u32) -> Vec<u8> {
    let pixel = CANVAS / f64::from(size);
    let half_width = HALF_WIDTH.max(MIN_HALF_WIDTH_PIXELS * pixel);
    let trace = trace();
    // How much of a pixel lies inside a shape, from the signed distance of its centre to the edge.
    let coverage = |distance: f64| (0.5 - distance / pixel).clamp(0.0, 1.0);
    let mut rgba = Vec::with_capacity(size as usize * size as usize * 4);
    for row in 0..size {
        let y = (f64::from(row) + 0.5) * pixel;
        let height = ((y - (CENTRE - HALF_SIDE)) / (2.0 * HALF_SIDE)).clamp(0.0, 1.0);
        let background = mix(TOP, BOTTOM, height);
        for column in 0..size {
            let x = (f64::from(column) + 0.5) * pixel;
            let alpha = coverage(square_distance(x, y));
            let mut colour = background;
            if (f64::from(TRACE_LEFT)..=f64::from(TRACE_RIGHT)).contains(&x) {
                colour = mix(colour, AXIS, 0.35 * coverage((y - CENTRE).abs() - 3.0));
            }
            let distance = trace_distance(&trace, x, y, half_width + pixel);
            colour = mix(colour, TRACE, coverage(distance - half_width));
            rgba.extend(colour.map(|c| c.round() as u8));
            rgba.push((alpha * 255.0).round() as u8);
        }
    }
    rgba
}

fn mix(from: [f64; 3], to: [f64; 3], amount: f64) -> [f64; 3] {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * amount)
}

/// Signed distance to the rounded square: negative inside.
fn square_distance(x: f64, y: f64) -> f64 {
    let qx = (x - CENTRE).abs() - (HALF_SIDE - CORNER);
    let qy = (y - CENTRE).abs() - (HALF_SIDE - CORNER);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - CORNER
}

/// The y of the waveform at each whole point from `TRACE_LEFT` to `TRACE_RIGHT`.
fn trace() -> Vec<f64> {
    let width = f64::from(TRACE_RIGHT - TRACE_LEFT);
    (TRACE_LEFT..=TRACE_RIGHT)
        .map(|x| {
            let phase = f64::from(x - TRACE_LEFT) / width * CYCLES * TAU;
            let saw: f64 = (1..=HARMONICS).map(|k| (f64::from(k) * phase).sin() / f64::from(k)).sum();
            CENTRE - AMPLITUDE * saw
        })
        .collect()
}

/// Distance from a point to the trace, looking no further than `reach` (infinite beyond it).
fn trace_distance(trace: &[f64], x: f64, y: f64, reach: f64) -> f64 {
    let first = (x - reach - f64::from(TRACE_LEFT)).floor().max(0.0) as usize;
    let last = (x + reach - f64::from(TRACE_LEFT)).ceil().max(0.0) as usize;
    let last = last.min(trace.len() - 1);
    (first..last)
        .map(|i| {
            let ax = f64::from(TRACE_LEFT) + i as f64;
            let (ay, dy) = (trace[i], trace[i + 1] - trace[i]);
            // Project onto the segment, which is one point wide.
            let t = (((x - ax) + (y - ay) * dy) / (1.0 + dy * dy)).clamp(0.0, 1.0);
            (x - ax - t).hypot(y - ay - t * dy)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Writes every size into `dir`, ready for `iconutil -c icns`.
pub fn write_iconset(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for (name, size) in iconset_entries() {
        let mut encoder = png::Encoder::new(BufWriter::new(File::create(dir.join(name))?), size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&render(size))?;
        writer.finish()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        rgba[i..i + 4].try_into().expect("four channels")
    }

    #[test]
    fn lists_the_files_iconutil_expects() {
        let names: Vec<(String, u32)> = iconset_entries().collect();
        let expected = [
            ("icon_16x16.png", 16),
            ("icon_16x16@2x.png", 32),
            ("icon_32x32.png", 32),
            ("icon_32x32@2x.png", 64),
            ("icon_128x128.png", 128),
            ("icon_128x128@2x.png", 256),
            ("icon_256x256.png", 256),
            ("icon_256x256@2x.png", 512),
            ("icon_512x512.png", 512),
            ("icon_512x512@2x.png", 1024),
        ];
        assert_eq!(names, expected.map(|(n, s)| (n.to_owned(), s)));
    }

    /// Apple's grid: an 824 point rounded square centred on a 1024 point canvas.
    #[test]
    fn draws_a_rounded_square_with_a_margin() {
        let size = 1024;
        let rgba = render(size);
        assert_eq!(rgba.len(), 1024 * 1024 * 4);
        assert_eq!(pixel(&rgba, size, 0, 0)[3], 0, "canvas corner");
        assert_eq!(pixel(&rgba, size, 97, 512)[3], 0, "left of the square");
        assert_eq!(pixel(&rgba, size, 103, 512)[3], 255, "inside its left edge");
        assert_eq!(pixel(&rgba, size, 926, 512)[3], 0, "right of the square");
        assert_eq!(pixel(&rgba, size, 110, 110)[3], 0, "outside the rounded corner");
        assert_eq!(pixel(&rgba, size, 512, 200)[3], 255, "inside");
    }

    #[test]
    fn draws_a_waveform_across_the_middle_at_every_size() {
        for size in [16, 128, 1024] {
            let rgba = render(size);
            let bright = |x: u32| (0..size).any(|y| pixel(&rgba, size, x, y)[1] > 150);
            for x in [size * 3 / 10, size / 2, size * 7 / 10] {
                assert!(bright(x), "no trace in column {x} of {size}");
            }
            assert!(!bright(0), "trace runs off the square at {size}");
        }
    }

    #[test]
    fn writes_pngs_of_the_right_size() {
        let dir = std::env::temp_dir().join(format!("xtask-iconset-{}", std::process::id()));
        write_iconset(&dir).expect("written");
        for (name, size) in iconset_entries() {
            let file = std::io::BufReader::new(std::fs::File::open(dir.join(&name)).expect("file"));
            let reader = png::Decoder::new(file).read_info().expect("a png");
            assert_eq!((reader.info().width, reader.info().height), (size, size), "{name}");
        }
        std::fs::remove_dir_all(dir).expect("removed");
    }
}
