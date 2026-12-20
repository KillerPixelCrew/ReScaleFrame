// SPDX-License-Identifier: MIT
//! Where a point of the rendered picture is in the picture of another view.
//!
//! Vectors are rows. A map takes normalized device coordinates and an inverse view depth `w`:
//! `h = x * rows[0] + y * rows[1] + rows[2] + w * rows[3]`, the point seen is `h.xy / h.z` and its
//! inverse depth there `w / h.z`. With `w = 0` it is the homography of a pure rotation; the last
//! row holds the parallax. This is the plane-plus-parallax form of McMillan and Bishop's warping
//! equation ("Plenoptic Modeling", SIGGRAPH 1995; Mark, McMillan and Bishop, "Post-Rendering 3D
//! Warping", I3D 1997).
use rsf_game_sys::camera_math::multiply_4x4;

pub(super) type Matrix = [f64; 16];
pub(super) type Map = [[f64; 3]; 4];

pub(super) const IDENTITY: Matrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// The guard band beside an uncovered edge is this many times as wide as what is uncovered.
const BAND: f64 = 3.0;
/// No side may give more than this, in normalized device coordinates (the picture is 2 wide).
const MOST_UNCOVERED: f64 = 0.28;

pub(super) fn wide(matrix: &[f32; 16]) -> Matrix {
    matrix.map(f64::from)
}

pub(super) fn single(matrix: &Matrix) -> [f32; 16] {
    matrix.map(|value| value as f32)
}

/// The inverse of a rotation followed by a translation.
pub(super) fn rigid_inverse(m: &Matrix) -> Matrix {
    let mut out = IDENTITY;
    for row in 0..3 {
        for column in 0..3 {
            out[row * 4 + column] = m[column * 4 + row];
        }
        out[12 + row] = -(0..3).map(|k| m[12 + k] * m[row * 4 + k]).sum::<f64>();
    }
    out
}

pub(super) fn is_rigid(m: &Matrix) -> bool {
    let dot = |a: usize, b: usize| (0..3).map(|k| m[a * 4 + k] * m[b * 4 + k]).sum::<f64>();
    m.iter().all(|value| value.is_finite())
        && [m[3], m[7], m[11], m[15] - 1.0]
            .iter()
            .all(|&v| v.abs() < 1e-6)
        && (0..3).all(|a| (0..3).all(|b| (dot(a, b) - f64::from(u8::from(a == b))).abs() < 1e-3))
}

/// A perspective projection and what its depth values mean.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Projection {
    scale: [f64; 2],
    centre: [f64; 2],
    /// The sign of the view's third axis along the line of sight.
    forward: f64,
    /// `depth = bias + slope * inverse view depth`.
    pub(super) bias: f64,
    pub(super) slope: f64,
}

impl Projection {
    pub(super) fn of(m: &Matrix) -> Option<Self> {
        let none = [m[1], m[2], m[3], m[4], m[6], m[7], m[12], m[13], m[15]];
        let forward = m[11];
        (m.iter().all(|value| value.is_finite())
            && none.iter().all(|value| value.abs() < 1e-9)
            && (forward.abs() - 1.0).abs() < 1e-6
            && m[0] > 0.0
            && m[5] > 0.0
            && m[14] != 0.0)
            .then(|| Self {
                scale: [m[0], m[5]],
                centre: [m[8], m[9]],
                forward,
                bias: m[10] * forward,
                slope: m[14],
            })
    }

    /// The direction through a point of the screen at view depth one.
    fn ray(&self, x: f64, y: f64) -> [f64; 3] {
        [
            (x - self.forward * self.centre[0]) / self.scale[0],
            (y - self.forward * self.centre[1]) / self.scale[1],
            self.forward,
        ]
    }

    fn project(&self, v: [f64; 3]) -> [f64; 3] {
        [
            v[0] * self.scale[0] + v[2] * self.centre[0],
            v[1] * self.scale[1] + v[2] * self.centre[1],
            v[2] * self.forward,
        ]
    }

    /// The map from this projection's picture to the one after `motion` of the view's space.
    pub(super) fn map(&self, motion: &Matrix) -> Map {
        let turned = |x: f64, y: f64| {
            let ray = self.ray(x, y);
            let turned = std::array::from_fn(|column| {
                (0..3).map(|row| ray[row] * motion[row * 4 + column]).sum()
            });
            self.project(turned)
        };
        let origin = turned(0.0, 0.0);
        let less = |a: [f64; 3]| std::array::from_fn(|i| a[i] - origin[i]);
        [
            less(turned(1.0, 0.0)),
            less(turned(0.0, 1.0)),
            origin,
            self.project([motion[12], motion[13], motion[14]]),
        ]
    }

    /// The map a clip-to-clip matrix makes.
    pub(super) fn clip_map(&self, clip: &Matrix) -> Map {
        let row = |row: usize| [0, 1, 3].map(|column| clip[row * 4 + column]);
        let (x, y, z, one) = (row(0), row(1), row(2), row(3));
        [
            x,
            y,
            std::array::from_fn(|i| one[i] + self.bias * z[i]),
            std::array::from_fn(|i| self.slope * z[i]),
        ]
    }
}

pub(super) fn apply(map: &Map, at: [f64; 2], w: f64) -> Option<[f64; 2]> {
    let h: [f64; 3] =
        std::array::from_fn(|i| at[0] * map[0][i] + at[1] * map[1][i] + map[2][i] + w * map[3][i]);
    (h[2] > 1e-6).then(|| [h[0] / h[2], h[1] / h[2]])
}

/// What far things leave uncovered beside each edge: right, left, top, bottom, in normalized
/// device coordinates. `None` where the picture is turned too far to hide it.
pub(super) fn uncovered(to_source: &Map) -> Option<[f64; 4]> {
    let mut out = [0.0_f64; 4];
    for step in 0..=16 {
        let along = f64::from(step) / 8.0 - 1.0;
        for at in [[1.0, along], [-1.0, along], [along, 1.0], [along, -1.0]] {
            let [x, y] = apply(to_source, at, 0.0)?;
            for (most, beyond) in out.iter_mut().zip([x, -x, y, -y]) {
                *most = most.max(beyond - 1.0);
            }
        }
    }
    (out.iter().all(|&side| side <= MOST_UNCOVERED)
        && out[0] + out[1] <= MOST_UNCOVERED
        && out[2] + out[3] <= MOST_UNCOVERED)
        .then_some(out)
}

/// A position in the source pulled back onto the picture. Untouched up to the band, then a
/// parabola that leaves it with slope one and reaches the edge where the most uncovered position
/// was: the band is stretched, twice at the edge itself, and nothing is repeated.
#[cfg_attr(not(test), allow(dead_code))] // The shader's, here to be tested.
pub(super) fn pull_in(position: f64, beyond: f64) -> f64 {
    let into = position - (1.0 - BAND * beyond);
    if beyond <= 0.0 || into <= 0.0 {
        return position;
    }
    position - into * into * curve(beyond)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn push_out(position: f64, beyond: f64) -> f64 {
    let into = position - (1.0 - BAND * beyond);
    if beyond <= 0.0 || into <= 0.0 {
        return position;
    }
    let c = curve(beyond);
    1.0 - BAND * beyond + (1.0 - (1.0 - 4.0 * c * into).max(0.0).sqrt()) / (2.0 * c)
}

fn curve(beyond: f64) -> f64 {
    1.0 / ((BAND + 1.0) * (BAND + 1.0) * beyond)
}

/// The two numbers of a side the shader needs: where its band begins, and the curve.
pub(super) fn band(beyond: f64) -> [f32; 2] {
    if beyond <= 0.0 {
        return [f32::MAX, 0.0];
    }
    [(1.0 - BAND * beyond) as f32, curve(beyond) as f32]
}

/// The last clip space for a frame seen from its newest view, whose last frame was seen from its
/// own newest view.
pub(super) fn clip_to_previous(
    to_clip: &Matrix,
    from_clip: &Matrix,
    newest: &Matrix,
    previous: &Matrix,
    previous_projection: Option<(&Matrix, &Matrix, &Matrix)>,
) -> Matrix {
    // Newest clip, newest view, rendered view, rendered clip, last rendered clip ...
    let back = multiply_4x4(from_clip, &rigid_inverse(newest));
    let last = multiply_4x4(&multiply_4x4(&back, to_clip), previous);
    match previous_projection {
        // ... last rendered view, last newest view, last newest clip.
        Some((from_clip, newest, to_clip)) => multiply_4x4(
            &multiply_4x4(&multiply_4x4(&last, from_clip), newest),
            to_clip,
        ),
        None => last,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 60 degrees high, 16:9, looking down the negative axis, reversed depth.
    fn projection() -> Matrix {
        let y = 1.0 / 30f64.to_radians().tan();
        let (near, far) = (0.1, 1000.0);
        let mut m = [0.0; 16];
        (m[0], m[5], m[10], m[11], m[14]) = (
            y * 9.0 / 16.0,
            y,
            near / (far - near),
            -1.0,
            near * far / (far - near),
        );
        m
    }

    /// The view turned to the right by `angle`, then moved.
    fn turned(angle: f64, by: [f64; 3]) -> Matrix {
        let (sin, cos) = angle.sin_cos();
        let mut m = IDENTITY;
        (m[0], m[2], m[8], m[10]) = (cos, -sin, sin, cos);
        m[12..15].copy_from_slice(&by);
        m
    }

    fn close(a: [f64; 2], b: [f64; 2]) {
        assert!(
            (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9,
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn a_map_moves_a_point_as_the_matrices_do() {
        let clip = projection();
        let p = Projection::of(&clip).unwrap();
        let motion = turned(0.05, [0.2, -0.1, 0.3]);
        let point = [1.5, -0.7, -6.0, 1.0];
        let times = |v: [f64; 4], m: &Matrix| -> [f64; 4] {
            std::array::from_fn(|c| (0..4).map(|r| v[r] * m[r * 4 + c]).sum())
        };
        let seen = |v: [f64; 4]| {
            let h = times(v, &clip);
            ([h[0] / h[3], h[1] / h[3]], h[2] / h[3])
        };
        let (here, depth) = seen(point);
        let w = (depth - p.bias) / p.slope;
        assert!((w - 1.0 / 6.0).abs() < 1e-9);
        let there = seen(times(point, &motion)).0;
        close(apply(&p.map(&motion), here, w).unwrap(), there);
        let clip_to_clip = multiply_4x4(
            &multiply_4x4(
                &rsf_game_sys::camera_math::inverse_4x4(&clip).unwrap(),
                &motion,
            ),
            &clip,
        );
        close(apply(&p.clip_map(&clip_to_clip), here, w).unwrap(), there);
    }

    #[test]
    fn a_turn_to_the_right_uncovers_the_right_edge_and_the_band_hides_it() {
        let p = Projection::of(&projection()).unwrap();
        let newest = turned(3f64.to_radians(), [0.0; 3]);
        let sides = uncovered(&p.map(&rigid_inverse(&newest))).unwrap();
        assert!(sides[0] > 0.05 && sides[1] == 0.0, "{sides:?}");
        let e = sides[0];
        assert!((pull_in(1.0 + e, e) - 1.0).abs() < 1e-12);
        assert_eq!(pull_in(1.0 - 3.0 * e, e), 1.0 - 3.0 * e);
        let mut before = -1.0;
        for i in 0..=100 {
            let x = -1.0 + (2.0 + e) * f64::from(i) / 100.0;
            let pulled = pull_in(x, e);
            assert!(pulled >= before && pulled <= 1.0 + 1e-12);
            assert!((push_out(pulled, e) - x).abs() < 1e-6);
            before = pulled;
        }
    }

    #[test]
    fn a_turn_that_cannot_be_hidden_is_refused() {
        let p = Projection::of(&projection()).unwrap();
        let at = |degrees: f64| {
            uncovered(&p.map(&rigid_inverse(&turned(degrees.to_radians(), [0.0; 3]))))
        };
        assert!(at(6.0).is_some());
        assert!(at(25.0).is_none());
        assert!(at(170.0).is_none());
    }

    #[test]
    fn the_way_to_the_last_clip_space_goes_through_both_newest_views() {
        let to_clip = projection();
        let from_clip = rsf_game_sys::camera_math::inverse_4x4(&to_clip).unwrap();
        // The camera turned by 2 degrees from the last frame to this one; each was shown half a
        // degree and a degree further.
        let step = turned(-2f64.to_radians(), [0.0; 3]);
        let rendered = multiply_4x4(&multiply_4x4(&from_clip, &step), &to_clip);
        let [now, last] = [1f64, 0.5].map(|d| turned(d.to_radians(), [0.0; 3]));
        let whole = clip_to_previous(
            &to_clip,
            &from_clip,
            &now,
            &rendered,
            Some((&from_clip, &last, &to_clip)),
        );
        let expected = multiply_4x4(
            &multiply_4x4(&from_clip, &turned(-2.5f64.to_radians(), [0.0; 3])),
            &to_clip,
        );
        for (a, b) in whole.iter().zip(&expected) {
            assert!((a - b).abs() < 1e-6, "{whole:?} {expected:?}");
        }
        let still = clip_to_previous(&to_clip, &from_clip, &IDENTITY, &rendered, None);
        for (a, b) in still.iter().zip(&rendered) {
            assert!((a - b).abs() < 1e-9);
        }
    }

    #[test]
    fn only_perspective_projections_and_rigid_motions_are_taken() {
        assert!(Projection::of(&IDENTITY).is_none());
        let mut jittered = projection();
        (jittered[8], jittered[9]) = (0.01, -0.02);
        assert!(Projection::of(&jittered).is_some());
        assert!(is_rigid(&turned(0.3, [1.0, 2.0, 3.0])));
        let mut scaled = IDENTITY;
        scaled[0] = 1.1;
        assert!(!is_rigid(&scaled));
        assert!(!is_rigid(&[f64::NAN; 16]));
        let moved = turned(0.3, [1.0, 2.0, 3.0]);
        let there_and_back = multiply_4x4(&moved, &rigid_inverse(&moved));
        assert!(
            there_and_back
                .iter()
                .zip(&IDENTITY)
                .all(|(a, b)| (a - b).abs() < 1e-12)
        );
    }
}
