// SPDX-License-Identifier: LGPL-2.1-or-later
//! Shading normals for display meshes: repairs singular points such as a
//! cone's tip.
//!
//! **The problem (field test 2026-11-24, fix F6).** Kernels hand the
//! viewer one normal per mesh vertex. Where the surface is smooth that is
//! right. At a *singular* point, where the surface has no single normal,
//! it is wrong: at a cone's tip every triangle of the fan meets one vertex,
//! and the kernel can only give that vertex one direction. SolidCraft gives
//! it the side normal at the seam (measured: a 40 mm cone's tip vertex
//! carries (0.894, 0, 0.447) for all 63 triangles that use it). The GPU
//! then blends every tip triangle towards that one direction, so the tip
//! is lit as if it faced one side: a dark patch on the far side of the
//! tip, and the sharp point looks rounded over.
//!
//! **The repair.** For each triangle corner, compare the vertex normal with
//! the triangle's own flat (geometric) normal. On a smooth surface meshed
//! at the display tolerance (15° between facets, `MeshTolerance::display`)
//! they differ by about half that, under 8°. If *any* triangle of a face
//! disagrees with a vertex by more than [`SINGULAR_ANGLE_DEG`], that vertex
//! is singular on that face, and *every* corner of it on that face gets its
//! own normal. (Judging corner by corner is not enough: at SolidCraft's tip
//! the triangles next to the seam agree with the seam normal to within the
//! limit and would keep it, leaving a wedge of wrong shading.) The new
//! normal is:
//!
//! - preferably the mean of the triangle's other two corners, when that
//!   mean agrees with the flat normal (on a cone every normal along a
//!   generator line is the same, so this is the exact side normal, and
//!   shading runs on smoothly from the base to the tip);
//! - otherwise the flat normal itself (always a plausible answer).
//!
//! Vertices that are not singular keep the kernel's normal, so smooth
//! shading elsewhere is untouched, and nothing changes for a mesh without
//! singular points. The kernel's mesh, the B-rep and picking are not
//! affected: this only decides how a triangle is lit.
//!
//! **Must never.** Change positions, triangles or face ids; return a
//! non-unit or NaN normal (degenerate triangles keep the kernel's normal).

/// Angle between a corner's vertex normal and its triangle's flat normal
/// above which the corner is treated as singular. Three times the largest
/// deviation a smooth surface shows at the display tolerance, and well
/// below the 64° of a 26° half-angle cone's tip.
pub const SINGULAR_ANGLE_DEG: f32 = 25.0;

/// For every triangle corner (3 per triangle, in triangle order): `Some`
/// with the normal to light that corner with when its vertex is singular
/// on the triangle's face, `None` to keep the shared vertex normal.
///
/// `positions` and `normals` are per vertex; `triangles` index them;
/// `tri_face` gives each triangle's B-rep face (a vertex shared by two
/// faces is judged separately on each, since the viewer already gives it
/// one GPU vertex per face). Missing or out-of-range data leaves a corner
/// at `None`.
#[must_use]
pub fn corner_overrides(
    positions: &[[f64; 3]],
    normals: &[[f32; 3]],
    triangles: &[[u32; 3]],
    tri_face: &[u32],
) -> Vec<Option<[f32; 3]>> {
    let cos_limit = SINGULAR_ANGLE_DEG.to_radians().cos();
    let flats: Vec<Option<[f32; 3]>> = triangles
        .iter()
        .map(
            |tri| match tri.map(|v| positions.get(v as usize).copied()) {
                [Some(a), Some(b), Some(c)] => flat_normal(a, b, c),
                _ => None,
            },
        )
        .collect();
    let face_of = |t: usize| tri_face.get(t).copied().unwrap_or(0);

    // Pass 1: which (vertex, face) pairs are singular. One disagreeing
    // corner condemns the vertex on that face.
    let mut singular: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    for (t, tri) in triangles.iter().enumerate() {
        let Some(g) = flats.get(t).copied().flatten() else {
            continue;
        };
        for &v in tri {
            if let Some(n) = normals.get(v as usize).copied()
                && dot(n, g) < cos_limit
            {
                singular.insert((v, face_of(t)));
            }
        }
    }

    // Pass 2: a normal of its own for every corner of a singular vertex.
    let mut out = Vec::with_capacity(triangles.len() * 3);
    for (t, tri) in triangles.iter().enumerate() {
        let flat = flats.get(t).copied().flatten();
        let nor = tri.map(|v| normals.get(v as usize).copied());
        for corner in 0..3 {
            let v = tri.get(corner).copied().unwrap_or(u32::MAX);
            let decided = match flat {
                Some(g) if singular.contains(&(v, face_of(t))) => {
                    // Prefer the mean of the other two corners (exact on a
                    // cone), if it agrees with this triangle's plane.
                    let others =
                        [(corner + 1) % 3, (corner + 2) % 3].map(|k| nor.get(k).copied().flatten());
                    let mean = match others {
                        [Some(p), Some(q)] => unit([p[0] + q[0], p[1] + q[1], p[2] + q[2]]),
                        _ => None,
                    };
                    Some(match mean {
                        Some(m) if dot(m, g) >= cos_limit => m,
                        _ => g,
                    })
                }
                _ => None,
            };
            out.push(decided);
        }
    }
    out
}

/// Unit normal of triangle `a b c` (counter-clockwise from outside), or
/// `None` for a degenerate (zero-area) triangle. Computed in f64 because
/// tip triangles are long and thin.
fn flat_normal(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3]) -> Option<[f32; 3]> {
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let cross = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    let len = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    // `!is_finite` also catches NaN, which `<=` would let through.
    if len <= 0.0 || !len.is_finite() {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)] // display normals: f32 is plenty
    Some([
        (cross[0] / len) as f32,
        (cross[1] / len) as f32,
        (cross[2] / len) as f32,
    ])
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `v` scaled to unit length, or `None` if it is (close to) zero or NaN.
fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let len = dot(v, v).sqrt();
    (len > 1e-6 && len.is_finite()).then(|| [v[0] / len, v[1] / len, v[2] / len])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use std::f64::consts::TAU;

    /// How a kernel may set the tip vertex's single normal.
    #[derive(Clone, Copy)]
    enum Tip {
        /// The cone's axis.
        Axis,
        /// The side normal at the seam (angle 0): what SolidCraft does.
        SeamSideNormal,
    }

    /// A display mesh as a kernel hands it over (per-vertex data).
    struct TestMesh {
        positions: Vec<[f64; 3]>,
        normals: Vec<[f32; 3]>,
        triangles: Vec<[u32; 3]>,
    }

    /// The side of a cone as a kernel meshes it: a fan of `segments`
    /// triangles from one shared tip vertex, with exact side normals on the
    /// rim vertices and one normal for the tip (what makes the tip look
    /// round). Tip on +z.
    fn cone_side(segments: u32, radius: f64, height: f64, tip: Tip) -> TestMesh {
        // Side normal at angle t: (h cos t, h sin t, r) / sqrt(h² + r²).
        let slant = (height * height + radius * radius).sqrt();
        let mut positions = vec![[0.0, 0.0, height]];
        #[allow(clippy::cast_possible_truncation)]
        let mut normals = vec![match tip {
            Tip::Axis => [0.0, 0.0, 1.0_f32],
            Tip::SeamSideNormal => [(height / slant) as f32, 0.0, (radius / slant) as f32],
        }];
        for i in 0..segments {
            let angle = TAU * f64::from(i) / f64::from(segments);
            positions.push([radius * angle.cos(), radius * angle.sin(), 0.0]);
            #[allow(clippy::cast_possible_truncation)]
            normals.push([
                (height * angle.cos() / slant) as f32,
                (height * angle.sin() / slant) as f32,
                (radius / slant) as f32,
            ]);
        }
        let triangles = (0..segments)
            .map(|i| [0, 1 + i, 1 + (i + 1) % segments])
            .collect();
        TestMesh {
            positions,
            normals,
            triangles,
        }
    }

    fn angle_deg(a: [f32; 3], b: [f32; 3]) -> f32 {
        dot(a, b).clamp(-1.0, 1.0).acos().to_degrees()
    }

    #[test]
    fn a_cone_tip_gets_the_side_normal_of_each_triangle() {
        // 64 triangles round, the 40 mm cone the probe measured (63 + 1 at
        // the seam there), with both ways a kernel may set the tip normal.
        for tip in [Tip::Axis, Tip::SeamSideNormal] {
            check_cone_tip(64, 20.0, 40.0, tip);
        }
        // A slender cone too.
        check_cone_tip(32, 3.0, 50.0, Tip::SeamSideNormal);
    }

    fn check_cone_tip(segments: u32, radius: f64, height: f64, tip: Tip) {
        let mesh = cone_side(segments, radius, height, tip);
        let faces = vec![0; mesh.triangles.len()];
        let over = corner_overrides(&mesh.positions, &mesh.normals, &mesh.triangles, &faces);
        assert_eq!(over.len(), mesh.triangles.len() * 3);
        for (i, tri) in mesh.triangles.iter().enumerate() {
            // The tip corner is overridden with the mean of its two rim
            // corners: the exact side normal halfway round the wedge.
            let got = over[3 * i].expect("tip corner must be overridden");
            let rim1 = mesh.normals[tri[1] as usize];
            let rim2 = mesh.normals[tri[2] as usize];
            let want = unit([rim1[0] + rim2[0], rim1[1] + rim2[1], rim1[2] + rim2[2]]).unwrap();
            // Every tip corner, including those next to the seam whose
            // kernel normal was nearly right. (0.5°: f32 `acos` cannot
            // resolve much finer near 1; the error being fixed is 20-60°.)
            let err = angle_deg(got, want);
            assert!(err < 0.5, "triangle {i}: {err}°");
            // Rim corners keep the kernel's normals.
            assert_eq!(over[3 * i + 1], None);
            assert_eq!(over[3 * i + 2], None);
        }
    }

    #[test]
    fn a_smooth_cylinder_is_left_alone() {
        // 24 facets round (15°, the display tolerance), exact normals.
        let k = 24_u32;
        let mut p = Vec::new();
        let mut n = Vec::new();
        for i in 0..k {
            let a = TAU * f64::from(i) / f64::from(k);
            for z in [0.0, 50.0] {
                p.push([10.0 * a.cos(), 10.0 * a.sin(), z]);
                #[allow(clippy::cast_possible_truncation)]
                n.push([a.cos() as f32, a.sin() as f32, 0.0]);
            }
        }
        let mut t = Vec::new();
        for i in 0..k {
            let (b0, t0) = (2 * i, 2 * i + 1);
            let (b1, t1) = (2 * ((i + 1) % k), 2 * ((i + 1) % k) + 1);
            t.push([b0, b1, t1]);
            t.push([b0, t1, t0]);
        }
        let faces = vec![0; t.len()];
        assert!(
            corner_overrides(&p, &n, &t, &faces)
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn a_flat_face_with_correct_normals_is_left_alone() {
        let p = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let n = vec![[0.0, 0.0, 1.0_f32]; 4];
        let t = vec![[0, 1, 2], [0, 2, 3]];
        assert!(
            corner_overrides(&p, &n, &t, &[0, 0])
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn bad_neighbours_fall_back_to_the_flat_normal() {
        // A flat triangle (+z) whose corners all carry a normal tilted 60°:
        // the neighbours' mean disagrees too, so the flat normal is used.
        let p = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let tilt = [60f32.to_radians().sin(), 0.0, 60f32.to_radians().cos()];
        let n = vec![tilt; 3];
        let o = corner_overrides(&p, &n, &[[0, 1, 2]], &[0]);
        for c in o {
            assert!(angle_deg(c.unwrap(), [0.0, 0.0, 1.0]) < 1e-4);
        }
    }

    #[test]
    fn a_vertex_is_judged_separately_on_each_face() {
        // One vertex shared by two faces (a block's edge): its normal is
        // right for face 0 and wrong for face 1. Only face 1's corners of it
        // change; face 0 keeps the shared normal.
        let p = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, -1.0],
        ];
        let n = vec![[0.0, 0.0, 1.0_f32]; 4];
        // Face 0 in the z = 0 plane (+z); face 1 in the y = 0 plane (-y).
        let t = vec![[0, 1, 2], [0, 3, 1]];
        let o = corner_overrides(&p, &n, &t, &[0, 1]);
        assert!(o[..3].iter().all(Option::is_none), "face 0 untouched");
        for c in &o[3..] {
            assert!(angle_deg(c.unwrap(), [0.0, -1.0, 0.0]) < 1e-4);
        }
    }

    #[test]
    fn degenerate_and_out_of_range_triangles_are_skipped() {
        let p = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let n = vec![[0.0, 0.0, 1.0_f32]; 3];
        // Collinear points (zero area) and an index past the end.
        let o = corner_overrides(&p, &n, &[[0, 1, 2], [0, 1, 9]], &[0, 0]);
        assert!(o.iter().all(Option::is_none));
    }
}
