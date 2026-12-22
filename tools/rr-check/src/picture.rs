// SPDX-License-Identifier: MIT
//! Pictures against the clean one: errors by what a pixel shows, and files to look at.
use std::io::Write;
use std::path::Path;

pub type Pixels = Vec<[f32; 4]>;

pub const REGIONS: [&str; 6] = ["surfaces", "mirror", "glass", "moving", "posts", "sky"];

/// What is seen: the range of a display, with its curve.
pub fn shown(value: f32) -> f32 {
    let value = if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    };
    (value / (1.0 + value)).powf(1.0 / 2.2)
}

/// The error of a picture: over all pixels, then by region.
#[derive(Clone, Copy, Default)]
pub struct Error {
    pub all: f64,
    pub regions: [f64; REGIONS.len()],
    /// Mean brightness against the clean picture's, minus one.
    pub bias: f64,
    pub broken: usize,
}

/// Peak signal to noise of what is seen, in decibels.
fn decibels(squares: f64, count: f64) -> f64 {
    if count == 0.0 {
        return f64::NAN;
    }
    -10.0 * (squares / count).max(1e-12).log10()
}

/// Sums over the rows of a picture, on every processor.
fn summed<const N: usize>(length: usize, part: impl Fn(usize) -> [f64; N] + Sync) -> [f64; N] {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let each = length.div_ceil(threads).max(1);
    let part = &part;
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..length)
            .step_by(each)
            .map(|from| {
                scope.spawn(move || {
                    let mut sums = [0.0; N];
                    for at in from..(from + each).min(length) {
                        for (sum, value) in sums.iter_mut().zip(part(at)) {
                            *sum += value;
                        }
                    }
                    sums
                })
            })
            .collect();
        parts.into_iter().fold([0.0; N], |mut all, part| {
            let part = part.join().expect("a sum");
            for (sum, value) in all.iter_mut().zip(part) {
                *sum += value;
            }
            all
        })
    })
}

/// `clean` has its region in the fourth channel.
pub fn error(picture: &Pixels, clean: &Pixels) -> Error {
    const R: usize = REGIONS.len();
    // Squares and counts by region, then the light there is and that there should be, and what is
    // not finite.
    let sums = summed::<{ 2 * R + 3 }>(clean.len(), |at| {
        let (got, want) = (picture[at], clean[at]);
        let mut sums = [0.0; 2 * R + 3];
        let region = (want[3] as usize).min(R - 1);
        for c in 0..3 {
            if !got[c].is_finite() {
                sums[2 * R + 2] += 1.0;
                continue;
            }
            sums[region] += f64::from(shown(got[c]) - shown(want[c])).powi(2) / 3.0;
            sums[2 * R] += f64::from(got[c]);
            sums[2 * R + 1] += f64::from(want[c]);
        }
        sums[R + region] = 1.0;
        sums
    });
    let (squares, counts) = (&sums[..R], &sums[R..2 * R]);
    Error {
        all: decibels(squares.iter().sum(), counts.iter().sum()),
        regions: std::array::from_fn(|at| decibels(squares[at], counts[at])),
        bias: sums[2 * R] / sums[2 * R + 1] - 1.0,
        broken: sums[2 * R + 2] as usize,
    }
}

/// How much a pixel changes from frame to frame while nothing moves: the root of the mean variance
/// of what is seen, in 1/255.
pub fn flicker(frames: &[Pixels]) -> f64 {
    let count = frames.len() as f64;
    let length = frames[0].len();
    let [sum] = summed(length, |at| {
        let (mut total, mut squares) = (0.0, 0.0);
        for frame in frames {
            let [r, g, b, _] = frame[at];
            let value = f64::from(shown(0.2126 * r + 0.7152 * g + 0.0722 * b));
            total += value;
            squares += value * value;
        }
        [(squares / count - (total / count).powi(2)).max(0.0)]
    });
    (sum / length as f64).sqrt() * 255.0
}

fn crc(bytes: &[u8], mut value: u32) -> u32 {
    for &byte in bytes {
        value ^= u32::from(byte);
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb8_8320 & (value & 1).wrapping_neg());
        }
    }
    value
}

/// A PNG without compression.
pub fn write_png(path: &Path, size: [u32; 2], rgb: &[u8]) -> std::io::Result<()> {
    let line = size[0] as usize * 3;
    let mut raw = Vec::with_capacity(rgb.len() + size[1] as usize);
    for row in rgb.chunks(line) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut data = vec![0x78, 0x01];
    let blocks = raw.chunks(65_535).count();
    for (at, block) in raw.chunks(65_535).enumerate() {
        let length = block.len() as u16;
        data.push(u8::from(at + 1 == blocks));
        data.extend_from_slice(&length.to_le_bytes());
        data.extend_from_slice(&(!length).to_le_bytes());
        data.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    data.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    file.write_all(&[137, 80, 78, 71, 13, 10, 26, 10])?;
    let mut head = Vec::new();
    head.extend_from_slice(&size[0].to_be_bytes());
    head.extend_from_slice(&size[1].to_be_bytes());
    head.extend_from_slice(&[8, 2, 0, 0, 0]);
    for (kind, body) in [(b"IHDR", &head[..]), (b"IDAT", &data), (b"IEND", &[])] {
        file.write_all(&(body.len() as u32).to_be_bytes())?;
        file.write_all(kind)?;
        file.write_all(body)?;
        let sum = !crc(body, crc(kind, u32::MAX));
        file.write_all(&sum.to_be_bytes())?;
    }
    file.flush()
}

/// The picture at half its size or whole, in 8 bits.
pub fn bytes(picture: &Pixels, size: [u32; 2], shrink: u32) -> ([u32; 2], Vec<u8>) {
    let small = size.map(|length| length / shrink);
    let mut out = Vec::with_capacity((small[0] * small[1] * 3) as usize);
    for y in 0..small[1] {
        for x in 0..small[0] {
            let mut sums = [0.0; 3];
            for dy in 0..shrink {
                for dx in 0..shrink {
                    let at = (y * shrink + dy) * size[0] + x * shrink + dx;
                    for (sum, &value) in sums.iter_mut().zip(&picture[at as usize]) {
                        *sum += shown(value);
                    }
                }
            }
            let count = (shrink * shrink) as f32;
            out.extend(sums.map(|sum| (sum / count * 255.0 + 0.5) as u8));
        }
    }
    (small, out)
}

/// A fingerprint of every bit of a picture.
pub fn fingerprint(picture: &Pixels) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for value in picture.iter().flatten() {
        hash = (hash ^ u64::from(value.to_bits())).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
