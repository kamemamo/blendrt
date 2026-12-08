//! ライトリンク・シャドウリンク（段階 9）。Cycles と同じく、受け手（遮る側）のオブジェクトを
//! 「どの光源に照らされるか（影を落とすか）」の組み合わせごとにセット（0〜63）に分け、
//! 光源には照らすセットのビットを持たせる。セット 0 はどのリンクのコレクションにも入っていないもの。

use std::collections::HashMap;

/// 光源（ライトか発光するオブジェクト）1 つのリンクの指定。コレクションの中身は
/// 子コレクションまでたどった（オブジェクト名, 含める）の並び。None = リンクなし（すべて）
#[derive(Clone, Debug, Default)]
pub struct LinkDef {
    pub emitter: String,
    pub receivers: Option<Vec<(String, bool)>>,
    pub blockers: Option<Vec<(String, bool)>>,
}

/// オブジェクト（とライト）のリンクの情報
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjLink {
    /// 受け手としてのライトセット
    pub receiver_set: u32,
    /// 遮る側としてのシャドウセット
    pub blocker_set: u32,
    /// ライトグループ（0 = なし、1 から）
    pub lightgroup: u32,
    /// 光源として照らすライトセット（bit k = セット k）
    pub light_mask: u64,
    /// 光源として影を落とさせるシャドウセット
    pub shadow_mask: u64,
}

impl Default for ObjLink {
    fn default() -> Self {
        ObjLink { receiver_set: 0, blocker_set: 0, lightgroup: 0, light_mask: u64::MAX, shadow_mask: u64::MAX }
    }
}

/// 1 種類（受け手か遮る側）のセットを決める。戻り値は（オブジェクト名 → セット, 光源名 → マスク, セットが足りなかった）
fn assign(
    defs: &[(&str, &Vec<(String, bool)>)],
    names: &[&str],
) -> (HashMap<String, u32>, HashMap<String, u64>, bool) {
    // 光源ごと: オブジェクト名 → 含める（除くが含めるより強い）、含めるものがあるか
    let tables: Vec<(HashMap<&str, bool>, bool)> = defs
        .iter()
        .map(|(_, list)| {
            let mut m: HashMap<&str, bool> = HashMap::new();
            for (n, inc) in list.iter() {
                let e = m.entry(n.as_str()).or_insert(*inc);
                *e = *e && *inc;
            }
            let has_inc = m.values().any(|&v| v);
            (m, has_inc)
        })
        .collect();
    // どれにも入っていないオブジェクトの組み合わせ（セット 0）
    let default_sig: Vec<bool> = tables.iter().map(|(_, has_inc)| !has_inc).collect();
    let mut sigs: Vec<Vec<bool>> = vec![default_sig];
    let mut sets: HashMap<String, u32> = HashMap::new();
    let mut overflow = false;
    for &n in names {
        let sig: Vec<bool> = tables.iter().map(|(m, has_inc)| m.get(n).copied().unwrap_or(!has_inc)).collect();
        let k = match sigs.iter().position(|s| *s == sig) {
            Some(k) => k,
            None if sigs.len() < 64 => {
                sigs.push(sig);
                sigs.len() - 1
            }
            None => {
                overflow = true;
                0
            }
        };
        if k != 0 {
            sets.insert(n.to_string(), k as u32);
        }
    }
    let mut masks = HashMap::new();
    for (j, (emitter, _)) in defs.iter().enumerate() {
        let mut m = 0u64;
        for (k, s) in sigs.iter().enumerate() {
            if s[j] {
                m |= 1 << k;
            }
        }
        masks.insert(emitter.to_string(), m);
    }
    (sets, masks, overflow)
}

/// リンクの指定とシーンのオブジェクト名（受け手・遮る側になりうるもの）から、名前ごとの ObjLink を作る。
/// 戻り値の表に無い名前は既定（セット 0、すべてを照らす）
pub fn resolve(defs: &[LinkDef], names: &[&str], warnings: &mut Vec<String>) -> HashMap<String, ObjLink> {
    let recv: Vec<(&str, &Vec<(String, bool)>)> =
        defs.iter().filter_map(|d| d.receivers.as_ref().map(|r| (d.emitter.as_str(), r))).collect();
    let block: Vec<(&str, &Vec<(String, bool)>)> =
        defs.iter().filter_map(|d| d.blockers.as_ref().map(|r| (d.emitter.as_str(), r))).collect();
    let mut out: HashMap<String, ObjLink> = HashMap::new();
    if !recv.is_empty() {
        let (sets, masks, over) = assign(&recv, names);
        if over {
            warnings.push("ライトリンクの組み合わせが 64 を超えたので、超えた分はリンクなしとして扱います".into());
        }
        for (n, s) in sets {
            out.entry(n).or_default().receiver_set = s;
        }
        for (n, m) in masks {
            out.entry(n).or_default().light_mask = m;
        }
    }
    if !block.is_empty() {
        let (sets, masks, over) = assign(&block, names);
        if over {
            warnings.push("シャドウリンクの組み合わせが 64 を超えたので、超えた分はリンクなしとして扱います".into());
        }
        for (n, s) in sets {
            out.entry(n).or_default().blocker_set = s;
        }
        for (n, m) in masks {
            out.entry(n).or_default().shadow_mask = m;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(t: &HashMap<String, ObjLink>, emitter: &str, recv: &str) -> bool {
        let m = t.get(emitter).map(|l| l.light_mask).unwrap_or(u64::MAX);
        let s = t.get(recv).map(|l| l.receiver_set).unwrap_or(0);
        m >> s & 1 != 0
    }

    #[test]
    fn include_exclude() {
        let defs = vec![
            LinkDef { emitter: "Rim".into(), receivers: Some(vec![("A".into(), true)]), blockers: None },
            LinkDef { emitter: "Glow".into(), receivers: Some(vec![("B".into(), false)]), blockers: None },
        ];
        let names = ["A", "B", "C", "Floor"];
        let mut w = Vec::new();
        let t = resolve(&defs, &names, &mut w);
        assert!(lit(&t, "Rim", "A"));
        assert!(!lit(&t, "Rim", "B"));
        assert!(!lit(&t, "Rim", "Floor"));
        assert!(lit(&t, "Glow", "A"));
        assert!(!lit(&t, "Glow", "B"));
        assert!(lit(&t, "Glow", "Floor"));
        assert!(lit(&t, "Key", "B"));
        // 含めると除くの両方: 含めたものから除いたものを引く
        let defs = vec![LinkDef { emitter: "L".into(), receivers: Some(vec![("A".into(), true), ("B".into(), true), ("B".into(), false)]), blockers: None }];
        let t = resolve(&defs, &names, &mut w);
        assert!(lit(&t, "L", "A") && !lit(&t, "L", "B") && !lit(&t, "L", "C"));
    }
}
