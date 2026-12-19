//! Minimal column-major 4x4 matrix and vector helpers (Z-up world -> Y-up `[0, 1]` NDC clip).

pub type Mat4 = [[f32; 4]; 4];

pub const MAT4_IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

#[inline]
pub fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let l = dot3(v, v).sqrt().max(1e-6);
    [v[0] / l, v[1] / l, v[2] / l]
}

#[inline]
pub fn mul_mat4(a: Mat4, b: Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            out[c][r] =
                a[0][r] * b[c][0] + a[1][r] * b[c][1] + a[2][r] * b[c][2] + a[3][r] * b[c][3];
        }
    }
    out
}

pub fn translation(p: [f32; 3]) -> Mat4 {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [p[0], p[1], p[2], 1.0],
    ]
}

pub fn from_quat_pos_scale(q: [f32; 4], pos: [f32; 3], scale: f32) -> Mat4 {
    let qlen = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let (x, y, z, w) = if qlen > 1e-6 {
        (q[0] / qlen, q[1] / qlen, q[2] / qlen, q[3] / qlen)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    [
        [
            (1.0 - 2.0 * (yy + zz)) * scale,
            (2.0 * (xy + wz)) * scale,
            (2.0 * (xz - wy)) * scale,
            0.0,
        ],
        [
            (2.0 * (xy - wz)) * scale,
            (1.0 - 2.0 * (xx + zz)) * scale,
            (2.0 * (yz + wx)) * scale,
            0.0,
        ],
        [
            (2.0 * (xz + wy)) * scale,
            (2.0 * (yz - wx)) * scale,
            (1.0 - 2.0 * (xx + yy)) * scale,
            0.0,
        ],
        [pos[0], pos[1], pos[2], 1.0],
    ]
}

pub fn rotation_z(yaw: f32) -> [f32; 4] {
    let h = yaw * 0.5;
    [0.0, 0.0, h.sin(), h.cos()]
}

/// Planar shadow projection matrix flattening world-space vertices along `-sun_dir` onto the
/// horizontal ground plane `z = ground_z + 0.09` (clamping `sun_dir.z >= 0.52` so shadows never
/// stretch excessively, with a tiny `0.0015` height slope to avoid self-Z-fighting).
pub fn shadow_projection_matrix(sun_dir: [f32; 3], ground_z: f32) -> Mat4 {
    let lz = sun_dir[2].max(0.52);
    let kx = -sun_dir[0] / lz;
    let ky = -sun_dir[1] / lz;
    let kz = 0.0015_f32;
    let g = ground_z + 0.09;
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [kx, ky, kz, 0.0],
        [-kx * g, -ky * g, g * (1.0 - kz), 1.0],
    ]
}

pub fn look_at_rh(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Mat4 {
    let f = normalize3(sub3(target, eye));
    let s = normalize3(cross3(f, up));
    let u = cross3(s, f);
    [
        [s[0], u[0], -f[0], 0.0],
        [s[1], u[1], -f[1], 0.0],
        [s[2], u[2], -f[2], 0.0],
        [-dot3(s, eye), -dot3(u, eye), dot3(f, eye), 1.0],
    ]
}

pub fn perspective_rh_z01(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let fy = 1.0 / (fov_y_rad * 0.5).tan();
    let fx = fy / aspect.max(1e-4);
    let a = far / (near - far);
    let b = (far * near) / (near - far);
    [
        [fx, 0.0, 0.0, 0.0],
        [0.0, fy, 0.0, 0.0],
        [0.0, 0.0, a, -1.0],
        [0.0, 0.0, b, 0.0],
    ]
}

/// Six inward-facing clip planes (`ax + by + cz + d >= 0` is inside) extracted via
/// Gribb-Hartmann from a column-major view-projection matrix targeting `Z ∈ [0, 1]` NDC.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    planes: [[f32; 4]; 6],
}

impl Frustum {
    pub fn from_view_proj_z01(m: &Mat4) -> Self {
        let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
        let norm = |p: [f32; 4]| {
            let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-8);
            [p[0] / l, p[1] / l, p[2] / l, p[3] / l]
        };
        Self {
            planes: [
                norm(add(r3, r0)), // left:   x >= -w
                norm(sub(r3, r0)), // right:  x <=  w
                norm(add(r3, r1)), // bottom: y >= -w
                norm(sub(r3, r1)), // top:    y <=  w
                norm(r2),          // near:   z >=  0
                norm(sub(r3, r2)), // far:    z <=  w
            ],
        }
    }

    /// Exact AABB-vs-frustum test using the plane positive vertex (no false negatives).
    #[inline]
    pub fn intersects_aabb(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        for p in &self.planes {
            let px = if p[0] >= 0.0 { max[0] } else { min[0] };
            let py = if p[1] >= 0.0 { max[1] } else { min[1] };
            let pz = if p[2] >= 0.0 { max[2] } else { min[2] };
            if p[0] * px + p[1] * py + p[2] * pz + p[3] < 0.0 {
                return false;
            }
        }
        true
    }
}

/// Transform a local-space AABB into a tight world-space AABB (Arvo's method).
#[inline]
pub fn transform_aabb(m: &Mat4, min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let mut wmin = [m[3][0], m[3][1], m[3][2]];
    let mut wmax = wmin;
    for c in 0..3 {
        for r in 0..3 {
            let e = m[c][r] * min[c];
            let f = m[c][r] * max[c];
            if e < f {
                wmin[r] += e;
                wmax[r] += f;
            } else {
                wmin[r] += f;
                wmax[r] += e;
            }
        }
    }
    (wmin, wmax)
}

/// Project a world-space point into top-left screen pixels `(x, y)` (returns `None` behind camera).
#[inline]
pub fn project_to_screen(vp: &Mat4, p: [f32; 3], sw: u32, sh: u32) -> Option<[f32; 2]> {
    let cx = vp[0][0] * p[0] + vp[1][0] * p[1] + vp[2][0] * p[2] + vp[3][0];
    let cy = vp[0][1] * p[0] + vp[1][1] * p[1] + vp[2][1] * p[2] + vp[3][1];
    let cz = vp[0][2] * p[0] + vp[1][2] * p[1] + vp[2][2] * p[2] + vp[3][2];
    let cw = vp[0][3] * p[0] + vp[1][3] * p[1] + vp[2][3] * p[2] + vp[3][3];
    if cw <= 1e-4 || cz < 0.0 || cz > cw {
        return None;
    }
    let inv_w = 1.0 / cw;
    let ndc_x = cx * inv_w;
    let ndc_y = cy * inv_w;
    Some([
        (ndc_x * 0.5 + 0.5) * sw as f32,
        (0.5 - ndc_y * 0.5) * sh as f32,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frustum_accepts_center_and_rejects_behind_or_far_side() {
        let view = look_at_rh([10.0, 10.0, 10.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let proj = perspective_rh_z01(45.0_f32.to_radians(), 4.0 / 3.0, 1.0, 100.0);
        let vp = mul_mat4(proj, view);
        let f = Frustum::from_view_proj_z01(&vp);
        assert!(f.intersects_aabb([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]));
        // Behind camera
        assert!(!f.intersects_aabb([20.0, 20.0, 20.0], [22.0, 22.0, 22.0]));
        // Far to the side
        assert!(!f.intersects_aabb([80.0, -80.0, 0.0], [82.0, -78.0, 2.0]));
    }

    #[test]
    fn shadow_projection_flattens_along_sun_dir() {
        let m = shadow_projection_matrix(normalize3([0.55, 0.40, 0.73]), 10.0);
        // Point 5 units above ground_z = 10.0
        let p = [4.0_f32, -2.0, 15.0];
        let ox = m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0];
        let oy = m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1];
        let oz = m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2];
        assert!(ox < p[0] - 2.0, "shadow must project opposite sun.x");
        assert!(oy < p[1] - 1.5, "shadow must project opposite sun.y");
        assert!(
            (oz - 10.09).abs() < 0.05,
            "shadow must land just above ground_z, got {oz}"
        );
    }
}
