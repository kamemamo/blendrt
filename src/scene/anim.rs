//! キーフレームの動き（段階 122）。モーションブラーのために、オブジェクトの位置・回転・スケールの F カーブを読み、
//! 露光の間の時刻の値を求める（Blender の BKE_fcurve_evaluate と同じ計算）。
//!
//! 対応するのは、オブジェクトのアクションのキーフレーム（ベジエ・直線・一定・決まった形の緩急の一部）と、その親子。
//! ドライバー・NLA・F カーブのモディファイアは読まない（F12 では Blender が計算するので、すべて効く）。
use super::*;

/// F カーブのキー 1 つ: 左のハンドル・点・右のハンドル（フレーム, 値）と、次のキーまでのつなぎ方
#[derive(Clone, Copy, Debug)]
pub(super) struct Key {
    h: [[f64; 2]; 3],
    ipo: i32,
    easing: i32,
}

#[derive(Debug)]
pub(super) struct FCurve {
    /// Object の値の名前（DNA）と、その何番目か
    field: &'static str,
    index: usize,
    keys: Vec<Key>,
    /// 端の外を直線でのばす
    linear: bool,
}

/// 1 つのオブジェクトの F カーブ
#[derive(Debug, Default)]
pub(super) struct ObjectAnim {
    curves: Vec<FCurve>,
}

const FCURVE_MUTED: i32 = 1 << 4;

impl ObjectAnim {
    /// アクションを読む。読めない種類の動きがあれば、その名前を返す
    pub fn read(ob: &View) -> (ObjectAnim, Option<&'static str>) {
        let mut out = ObjectAnim::default();
        let Some(adt) = ob.deref("adt") else { return (out, None) };
        let mut skip = None;
        if !adt.listbase("nla_tracks").is_empty() {
            skip = Some("NLA");
        }
        if !adt.listbase("drivers").is_empty() {
            skip = Some("ドライバー");
        }
        let Some(act) = adt.deref("action") else { return (out, skip) };
        for fc in fcurves(&act, adt.i32_or("slot_handle", 0)) {
            if fc.i32_or("flag", 0) & FCURVE_MUTED != 0 {
                continue;
            }
            let Some(field) = fc.deref_cstr("rna_path").as_deref().and_then(field) else { continue };
            if !fc.listbase("modifiers").is_empty() {
                skip = Some("F カーブのモディファイア");
            }
            let ptr = fc.ptr("bezt");
            let n = fc.i32_or("totvert", 0).max(0) as usize;
            let keys: Vec<Key> = (0..n)
                .filter_map(|i| fc.array_elem(ptr, "BezTriple", i))
                .filter_map(|b| {
                    let v = b.f32s::<9>("vec")?;
                    Some(Key { h: std::array::from_fn(|k| [v[3 * k] as f64, v[3 * k + 1] as f64]), ipo: b.i32_or("ipo", 2), easing: b.i32_or("easing", 0) })
                })
                .collect();
            if keys.iter().any(|k| matches!(k.ipo, 3 | 4 | 7)) {
                skip = Some("Back・Bounce・Elastic の緩急");
            }
            if !keys.is_empty() {
                out.curves.push(FCurve { field, index: fc.i32_or("array_index", 0).max(0) as usize, keys, linear: fc.i32_or("extend", 0) == 1 });
            }
        }
        (out, skip)
    }

    /// 動くカーブがあるか
    pub fn is_empty(&self) -> bool {
        self.curves.is_empty()
    }

    /// 時刻 t の値を、保存されている値 v に重ねる
    pub fn apply(&self, field: &str, t: f64, v: &mut [f32]) {
        for c in self.curves.iter().filter(|c| c.field == field) {
            if let Some(x) = v.get_mut(c.index) {
                *x = c.eval(t) as f32;
            }
        }
    }
}

/// アクションの中の、このスロットの F カーブ（Blender 4.4 からのレイヤーの形と、それより前の形）
fn fcurves<'a>(act: &View<'a>, slot: i32) -> Vec<View<'a>> {
    let list = |v: &View<'a>, name: &str, num: &str, ty: &str| -> Vec<View<'a>> {
        let n = v.i32_or(num, 0).max(0) as usize;
        let Some(b) = v.deref_bytes(name) else { return vec![] };
        b.chunks_exact(8).take(n).filter_map(|p| v.ptr_as(u64::from_le_bytes(p.try_into().unwrap()), ty)).collect()
    };
    let layers = list(act, "layer_array", "layer_array_num", "ActionLayer");
    if layers.is_empty() {
        return act.listbase("curves");
    }
    let data = list(act, "strip_keyframe_data_array", "strip_keyframe_data_array_num", "ActionStripKeyframeData");
    // Blender も今のところ、レイヤーとストリップは 1 つだけ
    let Some(strip) = layers.first().and_then(|l| list(l, "strip_array", "strip_array_num", "ActionStrip").into_iter().next()) else { return vec![] };
    let Some(d) = data.get(strip.i32_or("data_index", 0).max(0) as usize) else { return vec![] };
    list(d, "channelbag_array", "channelbag_array_num", "ActionChannelBag")
        .iter()
        .find(|b| b.i32_or("slot_handle", 0) == slot)
        .map(|b| list(b, "fcurve_array", "fcurve_array_num", "FCurve"))
        .unwrap_or_default()
}

fn field(path: &str) -> Option<&'static str> {
    Some(match path {
        "location" => "loc",
        "scale" => "size",
        "rotation_euler" => "rot",
        "rotation_quaternion" => "quat",
        // 0 = 角度、1〜3 = 軸
        "rotation_axis_angle" => "axis_angle",
        "delta_location" => "dloc",
        "delta_scale" => "dscale",
        "delta_rotation_euler" => "drot",
        "delta_rotation_quaternion" => "dquat",
        _ => return None,
    })
}

impl FCurve {
    fn eval(&self, t: f64) -> f64 {
        let k = &self.keys;
        let (first, last) = (&k[0], &k[k.len() - 1]);
        if t <= first.h[1][0] {
            return self.outside(first, k.get(1), 0, t);
        }
        if t >= last.h[1][0] {
            return self.outside(last, k.len().checked_sub(2).map(|i| &k[i]), 2, t);
        }
        let i = k.partition_point(|b| b.h[1][0] <= t);
        between(&k[i - 1], &k[i], t)
    }

    /// 端の外。next は内側のとなりのキー、side は外へ向くハンドル
    fn outside(&self, e: &Key, next: Option<&Key>, side: usize, t: f64) -> f64 {
        let p = e.h[1];
        // つなぎ方は、左端ならそのキー、右端なら最後の区間の持ち主でなく、端のキー自身を見る（Blender と同じ）
        if !self.linear || e.ipo == 0 {
            return p[1];
        }
        let q = if e.ipo == 1 {
            match next {
                Some(n) => n.h[1],
                None => return p[1],
            }
        } else {
            e.h[side]
        };
        let d = p[0] - q[0];
        if d == 0.0 { p[1] } else { p[1] + (p[1] - q[1]) / d * (t - p[0]) }
    }
}

/// となり合うキーの間の値
fn between(a: &Key, b: &Key, t: f64) -> f64 {
    let (p, q) = (a.h[1], b.h[1]);
    let dur = q[0] - p[0];
    if a.ipo == 0 || dur <= 0.0 {
        return p[1];
    }
    if a.ipo == 2 {
        return bezier(a, b, t);
    }
    let x = (t - p[0]) / dur;
    p[1] + (q[1] - p[1]) * ease(a.ipo, a.easing, x)
}

/// 決まった形の緩急（BLI_easing）。既定（AUTO）は、終わりへゆるめない EASE_IN（BACK・BOUNCE・ELASTIC は EASE_OUT だが、
/// これらは直線で代える）
fn ease(ipo: i32, easing: i32, x: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, LN_2};
    // だんだん速くなる形
    let f = |x: f64| match ipo {
        5 => 1.0 - (1.0 - x * x).max(0.0).sqrt(),
        6 => x * x * x,
        8 => ((10.0 * LN_2 * (x - 1.0)).exp() - 0.0009765625) / (1.0 - 0.0009765625),
        9 => x * x,
        10 => x.powi(4),
        11 => x.powi(5),
        12 => 1.0 - (x * FRAC_PI_2).cos(),
        _ => x,
    };
    match easing {
        // 2 = EASE_OUT, 3 = EASE_IN_OUT
        2 => 1.0 - f(1.0 - x),
        3 if x < 0.5 => 0.5 * f(2.0 * x),
        3 => 1.0 - 0.5 * f(2.0 - 2.0 * x),
        _ => f(x),
    }
}

/// ベジエの区間。ハンドルが区間より長いときは、時刻が戻らないように縮める（BKE_fcurve_correct_bezpart）
fn bezier(a: &Key, b: &Key, t: f64) -> f64 {
    let (p0, mut p1, mut p2, p3) = (a.h[1], a.h[2], b.h[0], b.h[1]);
    let len = p3[0] - p0[0];
    let (l1, l2) = ((p0[0] - p1[0]).abs(), (p3[0] - p2[0]).abs());
    if l1 > 0.0 && l1 > len {
        let f = len / l1;
        p1 = [p0[0] - f * (p0[0] - p1[0]), p0[1] - f * (p0[1] - p1[1])];
    }
    if l2 > 0.0 && l2 > len {
        let f = len / l2;
        p2 = [p3[0] - f * (p3[0] - p2[0]), p3[1] - f * (p3[1] - p2[1])];
    }
    let at = |k: usize, u: f64| {
        let v = 1.0 - u;
        v * v * v * p0[k] + 3.0 * v * v * u * p1[k] + 3.0 * v * u * u * p2[k] + u * u * u * p3[k]
    };
    // 時刻は単調なので、半分ずつせばめる
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..50 {
        let m = 0.5 * (lo + hi);
        if at(0, m) < t { lo = m } else { hi = m }
    }
    at(1, 0.5 * (lo + hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(t: f64, v: f64, w: f64, ipo: i32) -> Key {
        Key { h: [[t - w, v], [t, v], [t + w, v]], ipo, easing: 0 }
    }

    /// つなぎ方ごとの、分かっている値
    #[test]
    fn fcurve_values() {
        // 平らなハンドルのベジエ: 真ん中は半分、対称
        let mut c = FCurve { field: "loc", index: 0, keys: vec![key(0.0, 0.0, 4.0, 2), key(10.0, 2.0, 4.0, 2)], linear: false };
        assert!((c.eval(5.0) - 1.0).abs() < 1e-9 && (c.eval(2.0) + c.eval(8.0) - 2.0).abs() < 1e-9);
        assert_eq!((c.eval(-3.0), c.eval(12.0)), (0.0, 2.0));
        // 長すぎるハンドルは、区間の長さに縮める（時刻が戻らない）
        c.keys = vec![key(0.0, 0.0, 30.0, 2), key(10.0, 2.0, 30.0, 2)];
        let v: Vec<f64> = (0..=100).map(|i| c.eval(i as f64 * 0.1)).collect();
        assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-9));
        // 直線と、端の外をのばす設定
        c.keys = vec![key(0.0, 0.0, 1.0, 1), key(10.0, 2.0, 1.0, 1)];
        c.linear = true;
        assert!((c.eval(2.5) - 0.5).abs() < 1e-12 && (c.eval(15.0) - 3.0).abs() < 1e-12 && (c.eval(-5.0) + 1.0).abs() < 1e-12);
        // 一定
        c.keys[0].ipo = 0;
        assert_eq!(c.eval(9.9), 0.0);
        // 緩急は両端で合う
        for ipo in [5, 6, 8, 9, 10, 11, 12] {
            for e in 0..4 {
                assert!(ease(ipo, e, 0.0).abs() < 1e-9 && (ease(ipo, e, 1.0) - 1.0).abs() < 1e-9, "{ipo} {e}");
            }
        }
    }
}
