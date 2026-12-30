//! 画素ごとのノイズの大きさ（CLI の --noise。段階 125）。
//!
//! シェーダーは、サンプルごとの輝度の二乗の和を法線の累積の w に入れる。ここでは、それと色の和から輝度の平均の標準誤差を出し、
//! 明るさに対する相対誤差の絵と要約にする。サンプルどうしが独立だとみなすので、低食い違い列で描く実際の誤差より大きめに出る。
//! まれに明るい点が出る場面では、その点がまだ出ていない画素の値が小さすぎる。

/// 相対誤差の分母の下限（露出をかけた後のリニアの輝度）。これより暗い画素は、この明るさとみなす（18% グレーの約 4 段下）
pub const FLOOR: f32 = 0.01;
/// 要約で数える、相対誤差のしきい値
const THRESHOLDS: [f64; 5] = [0.01, 0.02, 0.05, 0.1, 0.2];
/// 色分けの範囲（対数で、この間を塗り分ける）
const RANGE: [f64; 2] = [0.001, 1.0];
/// 色分け（暗い紫 → 赤 → 黄。matplotlib の inferno を 9 点で近似）
const COLORS: [[f64; 3]; 9] = [
    [0.0, 0.0, 4.0],
    [31.0, 12.0, 72.0],
    [85.0, 15.0, 109.0],
    [136.0, 34.0, 106.0],
    [186.0, 54.0, 85.0],
    [227.0, 89.0, 51.0],
    [249.0, 140.0, 10.0],
    [249.0, 201.0, 50.0],
    [252.0, 255.0, 164.0],
];

pub fn luminance(c: [f64; 3]) -> f64 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// 色の和（w はサンプルの数）と輝度の二乗の和 → 輝度の平均の標準誤差。2 サンプルないと分からないので NaN
pub fn std_error(sum: &[f32; 4], sum2: f32) -> f32 {
    let n = sum[3] as f64;
    if n < 2.0 {
        return f32::NAN;
    }
    let mean = luminance([sum[0], sum[1], sum[2]].map(f64::from)) / n;
    ((sum2 as f64 / n - mean * mean).max(0.0) / (n - 1.0)).sqrt() as f32
}

/// 画素ごとに [標準誤差, 相対誤差, 平均の輝度, 1]。color は平均の色、exposure は表示の露出（EV）
pub fn map(se: &[f32], color: &[[f32; 4]], exposure: f32) -> Vec<[f32; 4]> {
    let floor = FLOOR * 2f32.powf(-exposure);
    se.iter()
        .zip(color)
        .map(|(&e, c)| {
            let y = luminance([c[0], c[1], c[2]].map(f64::from)) as f32;
            [e, e / y.max(floor), y, 1.0]
        })
        .collect()
}

/// 相対誤差の要約（中央値・90%・99% と、しきい値を超える画素の割合）
pub fn summary(map: &[[f32; 4]]) -> String {
    let mut v: Vec<f64> = map.iter().map(|m| m[1] as f64).filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return "ノイズ: 測れた画素がありません".into();
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize] * 100.0;
    let over: Vec<String> =
        THRESHOLDS.iter().map(|&t| format!("{:.0}% 超 {:.1}%", t * 100.0, (v.len() - v.partition_point(|&x| x <= t)) as f64 / v.len() as f64 * 100.0)).collect();
    format!(
        "ノイズ（輝度の標準誤差 ÷ 明るさ）: 中央値 {:.2}%、90 パーセンタイル {:.2}%、99 パーセンタイル {:.2}%\n  画素の割合: {}",
        at(0.5),
        at(0.9),
        at(0.99),
        over.join("、")
    )
}

/// 相対誤差を対数の目盛りで色分けした絵（RGB8）
pub fn heat(map: &[[f32; 4]]) -> Vec<u8> {
    let (lo, hi) = (RANGE[0].ln(), RANGE[1].ln());
    map.iter()
        .flat_map(|m| {
            let x = m[1] as f64;
            // 測れなかった画素は灰色
            if !x.is_finite() {
                return [128u8; 3];
            }
            let t = ((x.max(1e-12).ln() - lo) / (hi - lo)).clamp(0.0, 1.0) * (COLORS.len() - 1) as f64;
            let i = (t as usize).min(COLORS.len() - 2);
            let f = t - i as f64;
            std::array::from_fn(|k| (COLORS[i][k] * (1.0 - f) + COLORS[i + 1][k] * f).round() as u8)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 式どおりの標準誤差になる: 輝度 1, 2, 3, 4 の灰色 → 不偏分散 5/3、平均の標準誤差 √(5/12)
    #[test]
    fn std_error_of_known_samples() {
        let e = std_error(&[10.0, 10.0, 10.0, 4.0], 30.0);
        assert!((e - (5.0f32 / 12.0).sqrt()).abs() < 1e-5, "{e}");
        assert_eq!(std_error(&[8.0, 8.0, 8.0, 4.0], 16.0), 0.0);
        assert!(std_error(&[1.0, 1.0, 1.0, 1.0], 1.0).is_nan());
    }

    /// 暗い所は下限の明るさで割り、下限は露出に合わせて動く
    #[test]
    fn relative_error_has_floor() {
        let m = map(&[0.01, 0.01], &[[1.0; 4], [0.0; 4]], 0.0);
        assert!((m[0][1] - 0.01).abs() < 1e-6 && (m[1][1] - 1.0).abs() < 1e-6, "{m:?}");
        let m = map(&[0.01], &[[0.0; 4]], 2.0);
        assert!((m[0][1] - 4.0).abs() < 1e-5, "{m:?}");
    }

    #[test]
    fn heat_covers_range() {
        let h = heat(&[[0.0, 0.0, 0.0, 1.0], [0.0, 9.0, 0.0, 1.0], [0.0, f32::NAN, 0.0, 1.0]]);
        assert_eq!(h, [0, 0, 4, 252, 255, 164, 128, 128, 128]);
    }
}
