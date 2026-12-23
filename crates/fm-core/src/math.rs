//! Math helpers and conventions (§5).

use glam::{EulerRot, Mat4, Quat, Vec3};

/// Rotation from Euler angles in degrees, XYZ order: rotate about X, then Y,
/// then Z, all around the fixed parent axes (same as Blender's "XYZ Euler").
pub fn euler_xyz_deg(deg: [f32; 3]) -> Quat {
    let [x, y, z] = deg.map(f32::to_radians);
    Quat::from_rotation_z(z) * Quat::from_rotation_y(y) * Quat::from_rotation_x(x)
}

/// Inverse of [`euler_xyz_deg`] (angles in degrees, rounded to 1e-4).
pub fn quat_to_euler_xyz_deg(q: Quat) -> [f32; 3] {
    // Qz*Qy*Qx corresponds to glam's intrinsic ZYX.
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    [x, y, z].map(|a| round4(a.to_degrees()) as f32)
}

/// Round to 4 decimals for JSON output. Returns f64 so that values like 0.1
/// serialize as `0.1` rather than the widened f32 `0.10000000149011612`.
pub fn round4(v: f32) -> f64 {
    let r = (v as f64 * 10000.0).round() / 10000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Euler XYZ degrees of a rotation, rounded for JSON output.
pub fn rotation_out(q: Quat) -> [f64; 3] {
    let [x, y, z] = quat_to_euler_xyz_deg(q);
    [round4(x), round4(y), round4(z)]
}

pub fn round_vec(v: Vec3) -> [f64; 3] {
    [round4(v.x), round4(v.y), round4(v.z)]
}

/// Placement of generated geometry: rotation then translation.
pub fn placement(center: Option<[f32; 3]>, rotation_deg: Option<[f32; 3]>) -> Mat4 {
    let t = Vec3::from(center.unwrap_or([0.0; 3]));
    let r = euler_xyz_deg(rotation_deg.unwrap_or([0.0; 3]));
    Mat4::from_rotation_translation(r, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn euler_roundtrip() {
        let e = [10.0, -35.0, 70.0];
        let q = euler_xyz_deg(e);
        let back = quat_to_euler_xyz_deg(q);
        for i in 0..3 {
            assert!((back[i] - e[i]).abs() < 1e-2, "{back:?}");
        }
    }

    #[test]
    fn x_then_y_order() {
        // Rotating +Y by 90° about X gives +Z; then 90° about Y gives +X.
        let q = euler_xyz_deg([90.0, 90.0, 0.0]);
        let v = q * Vec3::Y;
        assert!((v - Vec3::X).length() < 1e-5, "{v}");
    }
}
