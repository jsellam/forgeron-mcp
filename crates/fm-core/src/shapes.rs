//! Shaped primitives: tapered / beveled boxes, beveled cylinders, tubes, tori,
//! lathe (surface of revolution) and sweep (a profile along a path).
//!
//! Geometry is built in the primitive's own space, then placed with `xf`.

use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::idlist::EdgeRef;
use crate::mesh::{FaceId, Mesh, VertId, edge_key};
use crate::primitives::{Builder, Roles, count, create_box, create_frustum, positive};
use crate::topology::Topology;
use glam::{Mat4, Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;

/// Extra shaping of a box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShape {
    /// Size factors of the top face relative to the bottom, along X and Z.
    pub taper: [f32; 2],
    /// Offset of the top face relative to the bottom, along X and Z (meters).
    pub shear: [f32; 2],
    /// Bevel width of the box's outline edges (0 = none).
    pub bevel: f32,
    pub bevel_segments: u32,
}

impl Default for BoxShape {
    fn default() -> Self {
        BoxShape {
            taper: [1.0, 1.0],
            shear: [0.0, 0.0],
            bevel: 0.0,
            bevel_segments: 1,
        }
    }
}

/// Move every vertex created since `from` by `xf`.
fn place_new(mesh: &mut Mesh, from: VertId, xf: Mat4) {
    let ids: Vec<(VertId, Vec3)> = mesh.vertices().filter(|(v, _)| *v >= from).collect();
    for (v, p) in ids {
        mesh.set_pos(v, xf.transform_point3(p));
    }
}

fn bevel_err(e: ToolError, what: &str, width: f32) -> ToolError {
    if e.code == ErrorCode::GeometryError {
        ToolError::new(
            ErrorCode::GeometryError,
            format!("bevel {width} is too large for this {what}"),
        )
        .hint("use a bevel smaller than half the shortest edge it touches (segments shorten edges)")
    } else {
        e
    }
}

fn check_bevel(width: f32, segments: u32) -> ToolResult<()> {
    if !(width.is_finite() && width >= 0.0) {
        return Err(ToolError::invalid("bevel must be a non-negative number"));
    }
    count("bevel_segments", segments, 1, 16)
}

/// Bevel the edges between faces of different roles (the primitive's outline).
fn bevel_outline(
    mesh: &mut Mesh,
    roles: &Roles,
    width: f32,
    segments: u32,
    what: &str,
) -> ToolResult<Vec<FaceId>> {
    let mut role_of: BTreeMap<FaceId, &str> = BTreeMap::new();
    for (r, faces) in roles.iter() {
        for &f in faces {
            role_of.insert(f, r);
        }
    }
    let topo = Topology::new(mesh);
    let mut edges = BTreeSet::new();
    for (&f, &r) in &role_of {
        for (a, b) in mesh.face(f).unwrap().half_edges() {
            for g in topo.edge_faces(a, b) {
                if let Some(&rg) = role_of.get(&g)
                    && rg != r
                {
                    edges.insert(edge_key(a, b));
                }
            }
        }
    }
    let refs: Vec<EdgeRef> = edges
        .into_iter()
        .map(|(a, b)| EdgeRef::Pair([a, b]))
        .collect();
    let r =
        crate::ops::bevel(mesh, &refs, width, segments).map_err(|e| bevel_err(e, what, width))?;
    Ok(r.strips.into_iter().chain(r.caps).collect())
}

/// Box with optional taper, shear and beveled outline. Roles as [`create_box`],
/// plus `bevel` when beveled.
pub fn create_box_shaped(
    mesh: &mut Mesh,
    xf: Mat4,
    size: [f32; 3],
    segments: [u32; 3],
    shape: BoxShape,
) -> ToolResult<Roles> {
    check_bevel(shape.bevel, shape.bevel_segments)?;
    for (i, t) in shape.taper.iter().enumerate() {
        if !(t.is_finite() && *t >= 0.01) {
            return Err(ToolError::invalid(format!(
                "taper[{i}] must be at least 0.01 (1 = no taper, got {t})"
            )));
        }
    }
    if !Vec2::from(shape.shear).is_finite() {
        return Err(ToolError::invalid("shear must contain finite numbers"));
    }
    if shape == BoxShape::default() {
        return create_box(mesh, xf, size, segments);
    }
    let from = mesh.counters().vertices;
    let mut roles = create_box(mesh, Mat4::IDENTITY, size, segments)?;
    let h = size[1] * 0.5;
    let ids: Vec<(VertId, Vec3)> = mesh.vertices().filter(|(v, _)| *v >= from).collect();
    for (v, p) in ids {
        let t = (p.y + h) / size[1];
        let fx = 1.0 + (shape.taper[0] - 1.0) * t;
        let fz = 1.0 + (shape.taper[1] - 1.0) * t;
        mesh.set_pos(
            v,
            Vec3::new(
                p.x * fx + shape.shear[0] * t,
                p.y,
                p.z * fz + shape.shear[1] * t,
            ),
        );
    }
    if shape.bevel > 0.0 {
        let created = bevel_outline(mesh, &roles, shape.bevel, shape.bevel_segments, "box")?;
        roles.insert("bevel", created);
    }
    place_new(mesh, from, xf);
    Ok(roles)
}

/// Cylinder along Y whose cap edges may be beveled. Roles: top_cap, bottom_cap,
/// sides, and `bevel` when beveled.
pub fn create_cylinder_beveled(
    mesh: &mut Mesh,
    xf: Mat4,
    radius: f32,
    height: f32,
    segments: u32,
    caps: bool,
    bevel: f32,
    bevel_segments: u32,
) -> ToolResult<Roles> {
    positive("radius", radius)?;
    check_bevel(bevel, bevel_segments)?;
    if bevel == 0.0 {
        return create_frustum(mesh, xf, radius, radius, height, segments, caps);
    }
    if !caps {
        return Err(ToolError::invalid(
            "bevel needs caps (the bevel rounds the cap edges)",
        ));
    }
    let from = mesh.counters().vertices;
    let mut roles = create_frustum(mesh, Mat4::IDENTITY, radius, radius, height, segments, true)?;
    let created = bevel_outline(mesh, &roles, bevel, bevel_segments, "cylinder")?;
    roles.insert("bevel", created);
    place_new(mesh, from, xf);
    Ok(roles)
}

/// Faces of a lathe: per profile segment, the faces it produced (in angle order).
struct LatheOut {
    per_segment: Vec<Vec<FaceId>>,
    start_cap: Option<FaceId>,
    end_cap: Option<FaceId>,
}

fn signed_volume(mesh: &Mesh, faces: &[FaceId]) -> f32 {
    let pts: Vec<Vec3> = faces
        .iter()
        .flat_map(|&f| mesh.face_points(mesh.face(f).unwrap()))
        .collect();
    let c = pts.iter().copied().sum::<Vec3>() / pts.len().max(1) as f32;
    let mut vol = 0.0;
    for &f in faces {
        let p: Vec<Vec3> = mesh.face_points(mesh.face(f).unwrap());
        for t in crate::triangulate::triangulate(&p) {
            vol += (p[t[0]] - c).dot((p[t[1]] - c).cross(p[t[2]] - c));
        }
    }
    vol / 6.0
}

fn is_closed(mesh: &Mesh, faces: &[FaceId]) -> bool {
    let mut uses: BTreeMap<(VertId, VertId), u32> = BTreeMap::new();
    for &f in faces {
        for (a, b) in mesh.face(f).unwrap().half_edges() {
            *uses.entry(edge_key(a, b)).or_default() += 1;
        }
    }
    uses.values().all(|&n| n == 2)
}

fn flip_all(mesh: &mut Mesh, faces: &[FaceId]) -> ToolResult<()> {
    let set: BTreeSet<FaceId> = faces.iter().copied().collect();
    crate::ops::flip_normals(mesh, &set).map(|_| ())
}

fn lathe_impl(
    mesh: &mut Mesh,
    profile: &[[f32; 2]],
    segments: u32,
    angle_deg: f32,
    closed: bool,
    caps: bool,
) -> ToolResult<LatheOut> {
    count("segments", segments, 3, 256)?;
    let min_pts = if closed { 3 } else { 2 };
    if profile.len() < min_pts || profile.len() > 512 {
        return Err(ToolError::invalid(format!(
            "profile needs {min_pts} to 512 points [radius, y]"
        )));
    }
    for (i, p) in profile.iter().enumerate() {
        if !(p[0].is_finite() && p[1].is_finite()) || p[0] < 0.0 {
            return Err(ToolError::invalid(format!(
                "profile[{i}] must be [radius, y] with radius >= 0"
            )));
        }
        if i > 0 && Vec2::from(*p).distance(Vec2::from(profile[i - 1])) < 1e-6 {
            return Err(ToolError::invalid(format!(
                "profile[{i}] repeats the previous point"
            )));
        }
    }
    if !(angle_deg.is_finite() && angle_deg > 0.0 && angle_deg <= 360.0) {
        return Err(ToolError::invalid("angle_deg must be in (0, 360]"));
    }
    let full = angle_deg >= 360.0 - 1e-4;
    let n_ang = if full { segments } else { segments + 1 } as usize;
    let mut b = Builder::new(mesh, Mat4::IDENTITY);
    // rings[k] = vertices of profile point k (one vertex for points on the axis)
    let rings: Vec<Vec<VertId>> = profile
        .iter()
        .map(|&[r, y]| {
            if r < 1e-6 {
                vec![b.vert(Vec3::new(0.0, y, 0.0))]
            } else {
                (0..n_ang)
                    .map(|i| {
                        let a = (i as f32 / segments as f32) * angle_deg.to_radians();
                        b.vert(Vec3::new(r * a.cos(), y, -r * a.sin()))
                    })
                    .collect()
            }
        })
        .collect();
    let at = |ring: &Vec<VertId>, j: usize| -> VertId {
        if ring.len() == 1 {
            ring[0]
        } else {
            ring[j % ring.len()]
        }
    };
    let n_seg = if closed {
        profile.len()
    } else {
        profile.len() - 1
    };
    let steps = segments as usize;
    let mut per_segment = Vec::new();
    for k in 0..n_seg {
        let (r0, r1) = (&rings[k], &rings[(k + 1) % profile.len()]);
        let mut faces = Vec::new();
        if r0.len() == 1 && r1.len() == 1 {
            per_segment.push(faces);
            continue;
        }
        for j in 0..steps {
            let mut f = vec![at(r0, j), at(r0, j + 1), at(r1, j + 1), at(r1, j)];
            f.dedup();
            if f.first() == f.last() {
                f.pop();
            }
            faces.push(b.face(f)?);
        }
        per_segment.push(faces);
    }
    let (mut start_cap, mut end_cap) = (None, None);
    if caps && full && !closed {
        let first = &rings[0];
        if first.len() > 1 {
            let mut v = first.clone();
            v.reverse();
            start_cap = Some(b.face(v)?);
        }
        let last = rings.last().unwrap();
        if last.len() > 1 {
            end_cap = Some(b.face(last.clone())?);
        }
    }
    let all: Vec<FaceId> = per_segment
        .iter()
        .flatten()
        .copied()
        .chain(start_cap)
        .chain(end_cap)
        .collect();
    // Orient outward: by volume when closed, else away from the axis.
    let flip = if is_closed(mesh, &all) {
        signed_volume(mesh, &all) < 0.0
    } else {
        let (mut s, mut total) = (0.0, 0.0);
        for &f in &all {
            let face = mesh.face(f).unwrap();
            let c = mesh.face_centroid(face);
            let radial = Vec3::new(c.x, 0.0, c.z).normalize_or_zero();
            let n = mesh.face_normal_raw(face);
            s += n.dot(radial);
            total += n.length();
        }
        if s.abs() > total * 1e-3 {
            s < 0.0
        } else {
            // Flat profiles (discs, washers): faces point to the left of the
            // profile's direction in the (radius, y) plane, so a profile drawn
            // outward faces +Y and one drawn inward faces -Y.
            let mut t = 0.0;
            for (k, faces) in per_segment.iter().enumerate() {
                let (a, b) = (profile[k], profile[(k + 1) % profile.len()]);
                let left = Vec2::new(-(b[1] - a[1]), b[0] - a[0]);
                for &f in faces {
                    let face = mesh.face(f).unwrap();
                    let c = mesh.face_centroid(face);
                    let radial = Vec3::new(c.x, 0.0, c.z).normalize_or_zero();
                    let n = mesh.face_normal_raw(face);
                    t += n.dot(radial) * left.x + n.y * left.y;
                }
            }
            t < 0.0
        }
    };
    if flip {
        flip_all(mesh, &all)?;
    }
    Ok(LatheOut {
        per_segment,
        start_cap,
        end_cap,
    })
}

/// Revolve a profile of `[radius, y]` points around local Y. Roles: sides, and
/// start_cap / end_cap when an open profile is capped.
pub fn lathe(
    mesh: &mut Mesh,
    xf: Mat4,
    profile: &[[f32; 2]],
    segments: u32,
    angle_deg: f32,
    closed: bool,
    caps: bool,
) -> ToolResult<Roles> {
    let from = mesh.counters().vertices;
    let out = lathe_impl(mesh, profile, segments, angle_deg, closed, caps)?;
    let mut roles = Roles::new();
    roles.insert("sides", out.per_segment.into_iter().flatten().collect());
    if let Some(f) = out.start_cap {
        roles.insert("start_cap", vec![f]);
    }
    if let Some(f) = out.end_cap {
        roles.insert("end_cap", vec![f]);
    }
    place_new(mesh, from, xf);
    Ok(roles)
}

/// Hollow cylinder along Y. Roles: outer, inner, top, bottom.
pub fn create_tube(
    mesh: &mut Mesh,
    xf: Mat4,
    outer_radius: f32,
    inner_radius: f32,
    height: f32,
    segments: u32,
) -> ToolResult<Roles> {
    positive("outer_radius", outer_radius)?;
    positive("inner_radius", inner_radius)?;
    positive("height", height)?;
    if inner_radius >= outer_radius {
        return Err(ToolError::invalid(
            "inner_radius must be smaller than outer_radius",
        ));
    }
    let h = height * 0.5;
    let from = mesh.counters().vertices;
    let profile = [
        [inner_radius, -h],
        [outer_radius, -h],
        [outer_radius, h],
        [inner_radius, h],
    ];
    let out = lathe_impl(mesh, &profile, segments, 360.0, true, false)?;
    let mut s = out.per_segment.into_iter();
    let mut roles = Roles::new();
    roles.insert("bottom", s.next().unwrap());
    roles.insert("outer", s.next().unwrap());
    roles.insert("top", s.next().unwrap());
    roles.insert("inner", s.next().unwrap());
    place_new(mesh, from, xf);
    Ok(roles)
}

/// Torus around local Y. Roles: faces.
pub fn create_torus(
    mesh: &mut Mesh,
    xf: Mat4,
    major_radius: f32,
    minor_radius: f32,
    segments: u32,
    sides: u32,
) -> ToolResult<Roles> {
    positive("major_radius", major_radius)?;
    positive("minor_radius", minor_radius)?;
    if minor_radius >= major_radius {
        return Err(ToolError::invalid(
            "minor_radius must be smaller than major_radius",
        ));
    }
    count("sides", sides, 3, 128)?;
    let profile: Vec<[f32; 2]> = (0..sides)
        .map(|i| {
            let a = i as f32 / sides as f32 * TAU;
            [
                major_radius + minor_radius * a.cos(),
                minor_radius * a.sin(),
            ]
        })
        .collect();
    let from = mesh.counters().vertices;
    let out = lathe_impl(mesh, &profile, segments, 360.0, true, false)?;
    place_new(mesh, from, xf);
    Ok(Roles::from([(
        "faces",
        out.per_segment.into_iter().flatten().collect(),
    )]))
}

/// Result of [`sweep`].
pub struct SweepOut {
    pub roles: Roles,
    /// The `up` vector used to orient the profile.
    pub up: Vec3,
}

/// Sweep a closed 2D profile (x along the path's side, y along its normal) along
/// a path of 3D points. Roles: sides, start_cap / end_cap (open paths with caps).
pub fn sweep(
    mesh: &mut Mesh,
    xf: Mat4,
    profile: &[[f32; 2]],
    path: &[[f32; 3]],
    closed: bool,
    up: Option<Vec3>,
    scales: Option<&[f32]>,
    caps: bool,
) -> ToolResult<SweepOut> {
    if profile.len() < 3 || profile.len() > 256 {
        return Err(ToolError::invalid("profile needs 3 to 256 points [x, y]"));
    }
    let min_path = if closed { 3 } else { 2 };
    if path.len() < min_path || path.len() > 2048 {
        return Err(ToolError::invalid(format!(
            "path needs {min_path} to 2048 points [x, y, z]"
        )));
    }
    let mut prof: Vec<Vec2> = profile.iter().map(|&p| Vec2::from(p)).collect();
    if prof.iter().any(|p| !p.is_finite()) {
        return Err(ToolError::invalid("profile must contain finite numbers"));
    }
    let area: f32 = (0..prof.len())
        .map(|i| prof[i].perp_dot(prof[(i + 1) % prof.len()]))
        .sum::<f32>()
        * 0.5;
    if area.abs() < 1e-10 {
        return Err(ToolError::invalid("profile has no area"));
    }
    if area < 0.0 {
        prof.reverse();
    }
    let pts: Vec<Vec3> = path.iter().map(|&p| Vec3::from(p)).collect();
    if pts.iter().any(|p| !p.is_finite()) {
        return Err(ToolError::invalid("path must contain finite numbers"));
    }
    if let Some(s) = scales {
        if s.len() != pts.len() {
            return Err(ToolError::invalid("scales needs one value per path point"));
        }
        if s.iter().any(|x| !(x.is_finite() && *x > 0.0)) {
            return Err(ToolError::invalid("scales must be positive numbers"));
        }
    }
    let n = pts.len();
    let seg_count = if closed { n } else { n - 1 };
    let mut dirs = Vec::with_capacity(seg_count);
    for i in 0..seg_count {
        let d = pts[(i + 1) % n] - pts[i];
        if d.length() < 1e-6 {
            return Err(ToolError::invalid(format!(
                "path points {i} and {} coincide",
                (i + 1) % n
            )));
        }
        dirs.push(d.normalize());
    }
    let up = match up {
        Some(u) => {
            let u = u.normalize_or_zero();
            if u == Vec3::ZERO || !u.is_finite() {
                return Err(ToolError::invalid("up must be a non-zero vector"));
            }
            u
        }
        None => default_up(&pts),
    };
    // Tangent and miter at each path point.
    let mut tangents = Vec::with_capacity(n);
    for i in 0..n {
        let (din, dout) = match (closed, i) {
            (false, 0) => (dirs[0], dirs[0]),
            (false, i) if i == n - 1 => (dirs[i - 1], dirs[i - 1]),
            (_, i) => (dirs[(i + seg_count - 1) % seg_count], dirs[i % seg_count]),
        };
        tangents.push((din, dout));
    }
    // Where the tangent is parallel to `up`, the side is carried from the nearest
    // point where it is not (backward for the leading points), so the profile does
    // not twist.
    let first_ok = tangents
        .iter()
        .position(|(a, b)| up.cross((*a + *b).normalize_or_zero()).length() >= 1e-4);
    let mut prev_side: Option<Vec3> = first_ok.map(|k| {
        let (a, b) = tangents[k];
        up.cross((a + b).normalize()).normalize()
    });
    let mut frames: Vec<(Vec3, Vec3, Vec3, f32, Vec3)> = Vec::with_capacity(n); // (t, side, nrm, miter, bend)
    for (i, &(din, dout)) in tangents.iter().enumerate() {
        let sum = din + dout;
        if sum.length() < 1e-4 {
            return Err(ToolError::invalid(format!(
                "the path turns back on itself at point {i}"
            )));
        }
        let t = sum.normalize();
        let cos_half = t.dot(dout).clamp(1e-3, 1.0);
        let miter = (1.0 / cos_half).min(4.0);
        let bend = (dout - din).normalize_or_zero();
        let mut side = up.cross(t);
        if side.length() < 1e-4 {
            side = match prev_side {
                Some(s) => s - t * t.dot(s),
                None => t.any_orthogonal_vector(),
            };
        }
        let side = side.normalize();
        prev_side = Some(side);
        let nrm = t.cross(side);
        frames.push((t, side, nrm, miter, bend));
    }
    let from = mesh.counters().vertices;
    let mut b = Builder::new(mesh, Mat4::IDENTITY);
    let mut rings: Vec<Vec<VertId>> = Vec::with_capacity(n);
    for (i, &(_, side, nrm, miter, bend)) in frames.iter().enumerate() {
        let s = scales.map(|s| s[i]).unwrap_or(1.0);
        let ring = prof
            .iter()
            .map(|p| {
                let mut o = (side * p.x + nrm * p.y) * s;
                if bend != Vec3::ZERO {
                    o += bend * o.dot(bend) * (miter - 1.0);
                }
                b.vert(pts[i] + o)
            })
            .collect();
        rings.push(ring);
    }
    let m = prof.len();
    let mut sides = Vec::new();
    for i in 0..seg_count {
        let (r0, r1) = (&rings[i], &rings[(i + 1) % n]);
        for j in 0..m {
            let k = (j + 1) % m;
            sides.push(b.face(vec![r0[j], r0[k], r1[k], r1[j]])?);
        }
    }
    let mut roles = Roles::new();
    roles.insert("sides", sides);
    if caps && !closed {
        let mut start = rings[0].clone();
        start.reverse();
        roles.insert("start_cap", vec![b.face(start)?]);
        roles.insert("end_cap", vec![b.face(rings[n - 1].clone())?]);
    }
    place_new(mesh, from, xf);
    Ok(SweepOut { roles, up })
}

/// `up` for a sweep: the normal of a planar path (pointing along its dominant
/// positive axis), else +Y (or +Z when the path runs along Y).
fn default_up(pts: &[Vec3]) -> Vec3 {
    let c = pts.iter().copied().sum::<Vec3>() / pts.len() as f32;
    let extent = pts
        .iter()
        .map(|p| p.distance(c))
        .fold(0.0, f32::max)
        .max(1e-6);
    // Plane normal: the largest cross product of spans from the first point.
    let mut best = Vec3::ZERO;
    for i in 1..pts.len() {
        for j in i + 1..pts.len() {
            let n = (pts[i] - pts[0]).cross(pts[j] - pts[0]);
            if n.length() > best.length() {
                best = n;
            }
        }
        if pts.len() > 64 && i > 64 {
            break;
        }
    }
    if best.length() > extent * extent * 1e-3 {
        let n = best.normalize();
        if pts.iter().all(|p| (*p - c).dot(n).abs() < extent * 1e-3) {
            let dom = (0..3)
                .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
                .unwrap();
            return if n[dom] < 0.0 { -n } else { n };
        }
    }
    let along = (pts[pts.len() - 1] - pts[0]).normalize_or_zero();
    if along.dot(Vec3::Y).abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    }
}

/// The plane an outline is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutlinePlane {
    /// Points are [x, y]; the front faces +Z.
    #[default]
    Xy,
    /// Points are [z, y] (a side view); the front faces +X.
    Zy,
    /// Points are [x, z] (a top view); the front faces +Y.
    Xz,
}

/// Whether segments `ab` and `cd` cross or touch.
fn segments_touch(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    let side = |p: Vec2, q: Vec2, r: Vec2| (q - p).perp_dot(r - p);
    let on = |p: Vec2, q: Vec2, r: Vec2| {
        side(p, q, r) == 0.0 && r.cmpge(p.min(q)).all() && r.cmple(p.max(q)).all()
    };
    let (d1, d2) = (side(c, d, a), side(c, d, b));
    let (d3, d4) = (side(a, b, c), side(a, b, d));
    (d1 * d2 < 0.0 && d3 * d4 < 0.0) || on(c, d, a) || on(c, d, b) || on(a, b, c) || on(a, b, d)
}

/// Extrude a closed 2D outline into a solid of thickness `depth`, centered on its plane.
/// The outline may be concave and drawn in either direction. `taper` scales the front face
/// around the center of the outline's bounds. Roles: front, back, sides (one face per
/// outline edge, in order) and `bevel` when beveled.
pub fn extrude_outline(
    mesh: &mut Mesh,
    xf: Mat4,
    outline: &[[f32; 2]],
    plane: OutlinePlane,
    depth: f32,
    taper: f32,
    bevel: f32,
    bevel_segments: u32,
) -> ToolResult<Roles> {
    positive("depth", depth)?;
    check_bevel(bevel, bevel_segments)?;
    if !(taper.is_finite() && (0.01..=100.0).contains(&taper)) {
        return Err(ToolError::invalid("taper must be between 0.01 and 100"));
    }
    let mut pts: Vec<Vec2> = outline.iter().map(|&p| Vec2::from(p)).collect();
    if pts.iter().any(|p| !p.is_finite()) {
        return Err(ToolError::invalid("outline must contain finite numbers"));
    }
    if pts.len() > 3 && pts[0].distance(pts[pts.len() - 1]) < 1e-6 {
        pts.pop(); // closed explicitly
    }
    let n = pts.len();
    if !(3..=256).contains(&n) {
        return Err(ToolError::invalid(
            "outline needs 3 to 256 different points",
        ));
    }
    for i in 0..n {
        if pts[i].distance(pts[(i + 1) % n]) < 1e-6 {
            return Err(ToolError::invalid(format!(
                "outline points {i} and {} coincide",
                (i + 1) % n
            )));
        }
        for j in i + 2..n {
            if (j + 1) % n != i && segments_touch(pts[i], pts[i + 1], pts[j], pts[(j + 1) % n]) {
                return Err(ToolError::invalid(format!(
                    "the outline crosses itself: edge {i} meets edge {j} (edge i goes from point i to the next)"
                )));
            }
        }
    }
    let area: f32 = (0..n)
        .map(|i| pts[i].perp_dot(pts[(i + 1) % n]))
        .sum::<f32>()
        * 0.5;
    if area.abs() < 1e-10 {
        return Err(ToolError::invalid("outline has no area"));
    }
    // (z, y) and (x, z) are left-handed seen from the front.
    let (u, v, normal, flip) = match plane {
        OutlinePlane::Xy => (Vec3::X, Vec3::Y, Vec3::Z, false),
        OutlinePlane::Zy => (Vec3::Z, Vec3::Y, Vec3::X, true),
        OutlinePlane::Xz => (Vec3::X, Vec3::Z, Vec3::Y, true),
    };
    let ccw = (area > 0.0) != flip;
    let (lo, hi) = pts
        .iter()
        .fold((pts[0], pts[0]), |(l, h), p| (l.min(*p), h.max(*p)));
    let c = (lo + hi) * 0.5;
    let from = mesh.counters().vertices;
    let mut b = Builder::new(mesh, Mat4::IDENTITY);
    let mut ring = |scale: f32, w: f32| -> Vec<VertId> {
        pts.iter()
            .map(|p| {
                let q = c + (*p - c) * scale;
                b.vert(u * q.x + v * q.y + normal * w)
            })
            .collect()
    };
    let back = ring(1.0, -depth * 0.5);
    let front = ring(taper, depth * 0.5);
    let wind = |mut f: Vec<VertId>| {
        if !ccw {
            f.reverse();
        }
        f
    };
    let mut roles = Roles::new();
    roles.insert("front", vec![b.face(wind(front.clone()))?]);
    let mut rev = back.clone();
    rev.reverse();
    roles.insert("back", vec![b.face(wind(rev))?]);
    let sides = (0..n)
        .map(|i| {
            let k = (i + 1) % n;
            b.face(wind(vec![back[i], back[k], front[k], front[i]]))
        })
        .collect::<ToolResult<Vec<_>>>()?;
    roles.insert("sides", sides);
    if bevel > 0.0 {
        let created = bevel_outline(mesh, &roles, bevel, bevel_segments, "outline")?;
        roles.insert("bevel", created);
    }
    place_new(mesh, from, xf);
    Ok(roles)
}

/// A rectangle profile `[w, h]` centered on the path.
pub fn rect_profile(w: f32, h: f32) -> Vec<[f32; 2]> {
    let (x, y) = (w * 0.5, h * 0.5);
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

/// A regular polygon profile.
pub fn circle_profile(r: f32, segments: u32) -> Vec<[f32; 2]> {
    (0..segments)
        .map(|i| {
            let a = i as f32 / segments as f32 * TAU;
            [r * a.cos(), r * a.sin()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed_outward(m: &Mesh) {
        m.check_invariants().unwrap();
        let faces = m.face_ids();
        assert!(is_closed(m, &faces), "not closed");
        let t = Topology::new(m);
        for (a, b) in t.edge_use.keys() {
            assert_eq!(
                t.half_faces(*a, *b).len(),
                1,
                "inconsistent winding at {a}-{b}"
            );
        }
        assert!(signed_volume(m, &faces) > 0.0, "inside out");
        let rep = crate::ops::validate(m);
        assert!(rep.valid, "{rep:?}");
    }

    /// Angles between the bevel faces and an axis, in degrees.
    fn bevel_angles(m: &Mesh, roles: &Roles, axis: Vec3) -> Vec<f32> {
        roles["bevel"]
            .iter()
            .map(|&f| {
                let n = m.face_normal(m.face(f).unwrap());
                n.dot(axis).abs().clamp(0.0, 1.0).acos().to_degrees()
            })
            .collect()
    }

    #[test]
    fn chamfers_are_even_whatever_the_corner_angles() {
        // obtuse corners: every chamfer of a many-sided cylinder is at 45 degrees
        for sides in [6, 16, 48] {
            let mut m = Mesh::new();
            let r = create_cylinder_beveled(&mut m, Mat4::IDENTITY, 0.5, 1.0, sides, true, 0.02, 1)
                .unwrap();
            for a in bevel_angles(&m, &r, Vec3::Y) {
                assert!((a - 45.0).abs() < 0.5, "{sides} sides: {a}");
            }
        }
        // right, reflex and nearly straight corners of an outline
        let outline = [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [0.95, 2.0],
            [0.92, 3.0],
            [0.0, 3.0],
        ];
        let mut m = Mesh::new();
        let r = extrude_outline(
            &mut m,
            Mat4::IDENTITY,
            &outline,
            OutlinePlane::Xy,
            0.5,
            1.0,
            0.05,
            1,
        )
        .unwrap();
        for a in bevel_angles(&m, &r, Vec3::Z) {
            assert!((a - 45.0).abs() < 1.0, "{a}");
        }
        let v = crate::ops::validate(&m);
        assert!(v.closed && v.issues.is_empty() && !v.inside_out, "{v:?}");
    }

    #[test]
    fn tapered_beveled_box() {
        let mut m = Mesh::new();
        let shape = BoxShape {
            taper: [0.5, 0.8],
            shear: [0.0, 0.2],
            bevel: 0.05,
            bevel_segments: 2,
        };
        let r =
            create_box_shaped(&mut m, Mat4::IDENTITY, [2.0, 1.0, 1.0], [1, 1, 1], shape).unwrap();
        closed_outward(&m);
        assert_eq!(r["bevel"].len(), 12 * 2 + 8);
        let top = m.face(r["top"][0]).unwrap();
        let (lo, hi) = m
            .face_points(top)
            .iter()
            .fold((Vec3::MAX, Vec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        assert!(
            (hi.x - lo.x) < 1.05 && (hi.x - lo.x) > 0.8,
            "top shrank along X"
        );
        assert!(m.face_normal(top).y > 0.99);
    }

    #[test]
    fn too_large_bevel_is_explained() {
        let mut m = Mesh::new();
        let shape = BoxShape {
            bevel: 0.6,
            ..Default::default()
        };
        let e = create_box_shaped(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1], shape).unwrap_err();
        assert!(
            e.message.contains("too large for this box"),
            "{}",
            e.message
        );
    }

    #[test]
    fn beveled_cylinder_tube_torus() {
        let mut m = Mesh::new();
        create_cylinder_beveled(&mut m, Mat4::IDENTITY, 0.5, 0.4, 12, true, 0.05, 1).unwrap();
        closed_outward(&m);
        let mut m = Mesh::new();
        let r = create_tube(&mut m, Mat4::IDENTITY, 0.5, 0.3, 0.2, 8).unwrap();
        closed_outward(&m);
        let inner = m.face(r["inner"][0]).unwrap();
        let c = m.face_centroid(inner);
        assert!(
            m.face_normal(inner).dot(Vec3::new(c.x, 0.0, c.z)) < 0.0,
            "inner faces the axis"
        );
        let mut m = Mesh::new();
        create_torus(&mut m, Mat4::IDENTITY, 1.0, 0.25, 12, 6).unwrap();
        closed_outward(&m);
    }

    #[test]
    fn lathe_with_poles_and_caps() {
        // a spinning top: pole, bulge, pole
        let mut m = Mesh::new();
        lathe(
            &mut m,
            Mat4::IDENTITY,
            &[[0.0, 0.0], [0.5, 0.3], [0.2, 0.8], [0.0, 1.0]],
            10,
            360.0,
            false,
            true,
        )
        .unwrap();
        closed_outward(&m);
        // a capped cup drawn top to bottom (reverse order) still faces out
        let mut m = Mesh::new();
        let r = lathe(
            &mut m,
            Mat4::IDENTITY,
            &[[0.4, 1.0], [0.3, 0.0]],
            8,
            360.0,
            false,
            true,
        )
        .unwrap();
        closed_outward(&m);
        assert!(r.contains_key("start_cap") && r.contains_key("end_cap"));
        // flat profiles follow the drawing direction: outward faces +Y, inward -Y
        for (profile, up) in [
            ([[0.0, 0.0], [0.5, 0.0]], true),
            ([[0.5, 0.0], [0.2, 0.0]], false),
        ] {
            let mut m = Mesh::new();
            lathe(&mut m, Mat4::IDENTITY, &profile, 8, 360.0, false, false).unwrap();
            for (_, f) in m.faces() {
                assert_eq!(m.face_normal(f).y > 0.99, up, "{profile:?}");
            }
        }
        // a half turn is open
        let mut m = Mesh::new();
        lathe(
            &mut m,
            Mat4::IDENTITY,
            &[[0.4, 0.0], [0.4, 1.0]],
            4,
            180.0,
            false,
            true,
        )
        .unwrap();
        m.check_invariants().unwrap();
        assert_eq!(m.face_count(), 4);
    }

    #[test]
    fn sweep_open_and_closed() {
        // an arch band in the XY plane
        let path: Vec<[f32; 3]> = (0..=8)
            .map(|i| {
                let a = i as f32 / 8.0 * std::f32::consts::PI;
                [a.cos(), a.sin(), 0.0]
            })
            .collect();
        let mut m = Mesh::new();
        let out = sweep(
            &mut m,
            Mat4::IDENTITY,
            &rect_profile(0.05, 0.2),
            &path,
            false,
            None,
            None,
            true,
        )
        .unwrap();
        closed_outward(&m);
        assert_eq!(out.up, Vec3::Z);
        // band thickness stays 0.05 radially at the top of the arch (miters keep width)
        let (lo, hi) = m.bounds().unwrap();
        assert!((hi.z - lo.z - 0.2).abs() < 1e-4, "profile y follows up");
        // a closed square loop in the YZ plane
        let mut m = Mesh::new();
        let lp = [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 2.0],
            [0.0, 1.0, 2.0],
            [0.0, 1.0, 0.0],
        ];
        sweep(
            &mut m,
            Mat4::IDENTITY,
            &circle_profile(0.1, 6),
            &lp,
            true,
            None,
            None,
            false,
        )
        .unwrap();
        closed_outward(&m);
        // mitered corners keep the tube's radius: corners stick out by r*sqrt(2)
        let (lo, _) = m.bounds().unwrap();
        assert!(lo.y < -0.09, "{lo}");
        // a non-planar path starting along `up` (+Y): the first ring is not twisted
        let mut m = Mesh::new();
        let bent = [
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 1.0, 1.0],
        ];
        let out = sweep(
            &mut m,
            Mat4::IDENTITY,
            &rect_profile(0.4, 0.1),
            &bent,
            false,
            None,
            None,
            true,
        )
        .unwrap();
        assert_eq!(out.up, Vec3::Y);
        closed_outward(&m);
        // the start cap is the 0.4-wide side along -Z (up x +X, carried down the vertical leg)
        let start = m.face(out.roles["start_cap"][0]).unwrap();
        let (lo, hi) = m
            .face_points(start)
            .iter()
            .fold((Vec3::MAX, Vec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        assert!(
            (hi.z - lo.z - 0.4).abs() < 1e-4 && (hi.x - lo.x - 0.1).abs() < 1e-4,
            "{lo} {hi}"
        );
        // a clockwise profile is accepted and reoriented
        let mut cw = rect_profile(0.1, 0.1);
        cw.reverse();
        let mut m = Mesh::new();
        sweep(
            &mut m,
            Mat4::IDENTITY,
            &cw,
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            false,
            None,
            Some(&[1.0, 0.5]),
            true,
        )
        .unwrap();
        closed_outward(&m);
    }
}
