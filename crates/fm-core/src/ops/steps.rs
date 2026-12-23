//! `extrude_steps`: grow a limb out of a surface, one section after the other.

use super::edit::{merge_vertices, transform_verts, verts_of_faces};
use super::extrude::{Direction, extrude, inset, region_normal};
use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh, VertId};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};

/// One step, in the frame of the current end face: x right, y up (as when looking at
/// it) and its normal. Fields apply in the order they are declared.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// Shrink into the face by this width, leaving a flat rim (0 = none).
    pub inset: f32,
    /// Move out along the normal, creating side faces (0 = reshape the end only).
    pub extrude: f32,
    /// Slide the end sideways.
    pub offset: Vec2,
    pub scale: Vec2,
    /// 0-1: press the section onto the plane across the normal.
    pub flat: f32,
    /// 0-1: pull the section toward the ellipse that fits in it.
    pub round: f32,
    /// Turn the end toward its right and its up (radians).
    pub tilt: Vec2,
    /// Turn the end around its normal, counter-clockwise (radians).
    pub twist: f32,
    /// Turn the end to face this direction (local space).
    pub aim: Option<Vec3>,
}

impl Default for Step {
    fn default() -> Self {
        Step {
            inset: 0.0,
            extrude: 0.0,
            offset: Vec2::ZERO,
            scale: Vec2::ONE,
            flat: 0.0,
            round: 0.0,
            tilt: Vec2::ZERO,
            twist: 0.0,
            aim: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepsResult {
    /// The faces at the end (the selected ones, moved); empty when it ends in a point.
    pub top: Vec<FaceId>,
    /// New side faces, one list per step (empty for steps that only reshape).
    pub rings: Vec<Vec<FaceId>>,
    /// Steps whose section crosses the previous one: too much turn for the length.
    pub folded: Vec<usize>,
}

struct Frame {
    u: Vec3,
    v: Vec3,
    n: Vec3,
}

impl Frame {
    fn new(mesh: &Mesh, region: &BTreeSet<FaceId>) -> ToolResult<Frame> {
        let n = region_normal(mesh, region);
        // How much the faces agree: 1 = same direction, 0 = they cancel out.
        let (mut sum, mut total) = (Vec3::ZERO, 0.0);
        for &f in region {
            let raw = mesh.face_normal_raw(mesh.get_face(f)?);
            sum += raw;
            total += raw.length();
        }
        if n == Vec3::ZERO || sum.length() < 0.3 * total {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                "the selected faces have no common direction",
            )
            .hint("select one face, or neighbouring faces that look the same way"));
        }
        let up = if n.y.abs() > 0.999 {
            Vec3::new(0.0, 0.0, -n.y.signum())
        } else {
            Vec3::Y
        };
        let v = (up - n * n.dot(up)).normalize();
        Ok(Frame {
            u: v.cross(n),
            v,
            n,
        })
    }

    fn turn(&mut self, q: Quat) {
        (self.u, self.v, self.n) = (
            (q * self.u).normalize(),
            (q * self.v).normalize(),
            (q * self.n).normalize(),
        );
    }

    /// Frame coordinates → local space, around `c`.
    fn matrix(&self, c: Vec3) -> Mat4 {
        Mat4::from_cols(
            self.u.extend(0.0),
            self.v.extend(0.0),
            self.n.extend(0.0),
            c.extend(1.0),
        )
    }
}

/// Middle of a section: center of its bounds in the frame.
fn center(mesh: &Mesh, verts: &BTreeSet<VertId>, f: &Frame) -> ToolResult<(Vec3, Vec2)> {
    let inv = f.matrix(Vec3::ZERO).inverse();
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for &v in verts {
        let p = inv.transform_point3(mesh.pos(v)?);
        (lo, hi) = (lo.min(p), hi.max(p));
    }
    let c = (lo + hi) * 0.5;
    let half = (hi - lo).truncate() * 0.5;
    Ok((f.matrix(Vec3::ZERO).transform_point3(c), half))
}

/// Run `steps` on a face region. With `point`, the end closes on one vertex.
pub fn extrude_steps(
    mesh: &mut Mesh,
    region: &BTreeSet<FaceId>,
    steps: &[Step],
    point: bool,
) -> ToolResult<StepsResult> {
    for &f in region {
        mesh.get_face(f)?;
    }
    let patches = patches(mesh, region);
    if patches > 1 {
        return Err(ToolError::new(
            ErrorCode::GeometryError,
            format!("the selected faces form {patches} separate patches: a limb grows from one"),
        )
        .hint(
            "narrow the selector (add a position range or a group), or make one call per patch",
        ));
    }
    let mut frame = Frame::new(mesh, region)?;
    let mut res = StepsResult::default();
    for (i, s) in steps.iter().enumerate() {
        let at = |mut e: ToolError| {
            e.message = format!("step {i}: {}", e.message);
            e
        };
        let mut ring = Vec::new();
        if s.inset > 0.0 {
            ring.extend(inset(mesh, region, s.inset, 0.0, false).map_err(at)?.rim);
        }
        let mut before = Vec::new();
        if s.extrude != 0.0 {
            // The end keeps its vertices' order, so the move of each one can be checked.
            before = section(mesh, region);
            let r = extrude(mesh, region, s.extrude, false, Direction::Vector(frame.n));
            ring.extend(r.map_err(at)?.sides);
        }
        let verts = verts_of_faces(mesh, region);
        let normal = frame.n;
        if s.round > 0.0 || s.flat > 0.0 {
            let (c, half) = center(mesh, &verts, &frame)?;
            let (m, inv) = (frame.matrix(c), frame.matrix(c).inverse());
            let half = half.max(Vec2::splat(1e-9));
            // In units of the bounds: the ellipse is the unit circle.
            let mut pts = BTreeMap::new();
            for &v in &verts {
                let p = inv.transform_point3(mesh.pos(v)?);
                pts.insert(v, (p.truncate() / half, p.z));
            }
            let border = border(mesh, region);
            for (&v, &(q, z)) in &pts {
                // The border goes to the circle, the inside follows in proportion.
                let reach = border
                    .iter()
                    .filter_map(|(a, b)| ray_hit(q, pts[a].0, pts[b].0))
                    .fold(0.0f32, f32::max);
                let k = if reach > 1e-6 { 1.0 / reach } else { 1.0 };
                let r = q.lerp(q * k, s.round) * half;
                mesh.set_pos(v, m.transform_point3(r.extend(z * (1.0 - s.flat))));
            }
        }
        let (c, _) = center(mesh, &verts, &frame)?;
        let old = frame.matrix(c);
        // Toward the right: around `v`; toward the up: around `-u`.
        let axis = frame.v * s.tilt.x - frame.u * s.tilt.y;
        let mut q = Quat::from_scaled_axis(axis);
        if let Some(d) = s.aim {
            q = Quat::from_rotation_arc((q * frame.n).normalize(), d.normalize()) * q;
        }
        frame.turn(q * Quat::from_axis_angle(frame.n, s.twist));
        let to = c + old.transform_vector3(s.offset.extend(0.0));
        let m = frame.matrix(to) * Mat4::from_scale(s.scale.extend(1.0)) * old.inverse();
        transform_verts(mesh, &verts, m)?;
        if s.extrude != 0.0 {
            let way = normal * s.extrude.signum();
            let moved = section(mesh, region);
            if before
                .iter()
                .zip(&moved)
                .any(|(a, b)| (*b - *a).dot(way) <= 0.0)
            {
                res.folded.push(i);
            }
        }
        res.rings.push(ring);
    }
    if point {
        let verts = verts_of_faces(mesh, region);
        merge_vertices(mesh, Some(&verts), 0.0, true)?;
    }
    res.top = region
        .iter()
        .copied()
        .filter(|&f| mesh.has_face(f))
        .collect();
    Ok(res)
}

/// Number of parts of a region that share no vertex.
fn patches(mesh: &Mesh, region: &BTreeSet<FaceId>) -> usize {
    let mut groups: Vec<BTreeSet<VertId>> = Vec::new();
    for &f in region {
        let mut g: BTreeSet<VertId> = mesh.face(f).unwrap().verts.iter().copied().collect();
        groups.retain(|o| {
            let joined = !o.is_disjoint(&g);
            if joined {
                g.extend(o);
            }
            !joined
        });
        groups.push(g);
    }
    groups.len()
}

/// Edges around a region.
fn border(mesh: &Mesh, region: &BTreeSet<FaceId>) -> Vec<(VertId, VertId)> {
    let all: BTreeSet<(VertId, VertId)> = region
        .iter()
        .flat_map(|&f| mesh.face(f).unwrap().half_edges().collect::<Vec<_>>())
        .collect();
    all.iter()
        .copied()
        .filter(|&(a, b)| !all.contains(&(b, a)))
        .collect()
}

/// Distance from the origin to segment `a b` along the direction of `q`.
fn ray_hit(q: Vec2, a: Vec2, b: Vec2) -> Option<f32> {
    let d = q.try_normalize()?;
    let e = b - a;
    let den = d.perp_dot(e);
    if den.abs() < 1e-9 {
        return None;
    }
    let (t, along) = (a.perp_dot(e) / den, a.perp_dot(d) / den);
    (t > 0.0 && (-1e-4..=1.0001).contains(&along)).then_some(t)
}

/// Positions of the region's corners, in face order.
fn section(mesh: &Mesh, region: &BTreeSet<FaceId>) -> Vec<Vec3> {
    region
        .iter()
        .flat_map(|&f| mesh.face_points(mesh.face(f).unwrap()))
        .collect()
}
