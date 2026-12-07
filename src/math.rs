//! 最小限の線形代数。行列は Blender と同じ m[列][行]（m[3] が平行移動）。

pub type V3 = [f32; 3];
pub type M4 = [[f32; 4]; 4];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}
pub fn normalize(a: V3) -> V3 {
    let l = length(a);
    if l > 0.0 { mul(a, 1.0 / l) } else { [0.0, 0.0, 1.0] }
}

pub fn identity() -> M4 {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

pub fn mat_mul(a: &M4, b: &M4) -> M4 {
    let mut r = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for row in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[k][row] * b[c][k];
            }
            r[c][row] = s;
        }
    }
    r
}

pub fn xform_point(m: &M4, p: V3) -> V3 {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

pub fn xform_dir(m: &M4, d: V3) -> V3 {
    [
        m[0][0] * d[0] + m[1][0] * d[1] + m[2][0] * d[2],
        m[0][1] * d[0] + m[1][1] * d[1] + m[2][1] * d[2],
        m[0][2] * d[0] + m[1][2] * d[1] + m[2][2] * d[2],
    ]
}

pub fn determinant3(m: &M4) -> f32 {
    let a = [m[0][0], m[0][1], m[0][2]];
    let b = [m[1][0], m[1][1], m[1][2]];
    let c = [m[2][0], m[2][1], m[2][2]];
    dot(a, cross(b, c))
}

fn rot_axis(axis: usize, ang: f32) -> M4 {
    let (s, c) = ang.sin_cos();
    let mut m = identity();
    match axis {
        0 => {
            m[1][1] = c;
            m[1][2] = s;
            m[2][1] = -s;
            m[2][2] = c;
        }
        1 => {
            m[0][0] = c;
            m[0][2] = -s;
            m[2][0] = s;
            m[2][2] = c;
        }
        _ => {
            m[0][0] = c;
            m[0][1] = s;
            m[1][0] = -s;
            m[1][1] = c;
        }
    }
    m
}

/// Blender の rotmode に従った回転行列。
/// 1..=6 はオイラー (XYZ, XZY, YXZ, YZX, ZXY, ZYX)、0 はクォータニオン、-1 は軸角。
pub fn rotation(rotmode: i32, eul: V3, quat: [f32; 4], axis: V3, angle: f32) -> M4 {
    match rotmode {
        0 => quat_to_mat(quat),
        -1 => {
            let a = normalize(axis);
            let (s, c) = (angle * 0.5).sin_cos();
            quat_to_mat([c, a[0] * s, a[1] * s, a[2] * s])
        }
        m => {
            // "XYZ" は X が最初に適用される: R = Rz * Ry * Rx
            let order: [usize; 3] = match m {
                2 => [0, 2, 1],
                3 => [1, 0, 2],
                4 => [1, 2, 0],
                5 => [2, 0, 1],
                6 => [2, 1, 0],
                _ => [0, 1, 2],
            };
            let mut r = identity();
            for &ax in &order {
                r = mat_mul(&rot_axis(ax, eul[ax]), &r);
            }
            r
        }
    }
}

pub fn quat_to_mat(q: [f32; 4]) -> M4 {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let (w, x, y, z) = if l > 0.0 { (q[0] / l, q[1] / l, q[2] / l, q[3] / l) } else { (1.0, 0.0, 0.0, 0.0) };
    let mut m = identity();
    m[0][0] = 1.0 - 2.0 * (y * y + z * z);
    m[0][1] = 2.0 * (x * y + w * z);
    m[0][2] = 2.0 * (x * z - w * y);
    m[1][0] = 2.0 * (x * y - w * z);
    m[1][1] = 1.0 - 2.0 * (x * x + z * z);
    m[1][2] = 2.0 * (y * z + w * x);
    m[2][0] = 2.0 * (x * z + w * y);
    m[2][1] = 2.0 * (y * z - w * x);
    m[2][2] = 1.0 - 2.0 * (x * x + y * y);
    m
}

pub fn translation(t: V3) -> M4 {
    let mut m = identity();
    m[3][0] = t[0];
    m[3][1] = t[1];
    m[3][2] = t[2];
    m
}

pub fn scale(s: V3) -> M4 {
    let mut m = identity();
    m[0][0] = s[0];
    m[1][1] = s[1];
    m[2][2] = s[2];
    m
}

pub fn luminance(c: V3) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
