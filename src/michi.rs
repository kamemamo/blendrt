//! Mac どうしがどの道（Thunderbolt・有線・USB・Wi-Fi）でつながるかを調べる（share.rs が使う）。
//!
//! Thunderbolt のケーブルでつなぐと、macOS は同じケーブルの中に USB 2.0 の遅い道も作る。名前（○○.local）を引くと全部の道のアドレスが
//! 返るので、つなぐ前に、この Mac のどの口を通るかを見て速い順に並べる。口の種類は ifconfig -v の「type:」で分かる。
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 道の種類。速い順
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Michi {
    /// 同じ Mac の中
    Local,
    Thunderbolt,
    Ethernet,
    Usb,
    Wifi,
    Unknown,
}

impl Michi {
    pub fn name(self) -> &'static str {
        match self {
            Michi::Local => "この Mac の中",
            Michi::Thunderbolt => "Thunderbolt",
            Michi::Ethernet => "有線 LAN",
            Michi::Usb => "USB",
            Michi::Wifi => "Wi-Fi",
            Michi::Unknown => "分からない道",
        }
    }
}

/// 口 1 つ
#[derive(Debug, PartialEq)]
struct Iface {
    name: String,
    kind: Michi,
    addrs: Vec<IpAddr>,
    /// IPv6 のリンクローカルのアドレスに付く番号
    scope: u32,
}

/// ifconfig -v の出力を読む
fn parse(text: &str) -> Vec<Iface> {
    let mut v: Vec<Iface> = Vec::new();
    let mut members: Vec<(usize, String)> = Vec::new();
    for l in text.lines() {
        if !l.starts_with([' ', '\t']) {
            let Some((name, _)) = l.split_once(": ") else { continue };
            let kind = if name.starts_with("lo") { Michi::Local } else { Michi::Unknown };
            v.push(Iface { name: name.into(), kind, addrs: Vec::new(), scope: 0 });
            continue;
        }
        let at = v.len();
        let Some(f) = v.last_mut() else { continue };
        let w: Vec<&str> = l.split_whitespace().collect();
        match w[..] {
            ["type:", ..] => {
                f.kind = match l.trim()[5..].trim() {
                    "IP over Thunderbolt" => Michi::Thunderbolt,
                    "Wi-Fi" => Michi::Wifi,
                    "USB Ethernet" => Michi::Usb,
                    "Ethernet" => Michi::Ethernet,
                    _ => f.kind,
                }
            }
            ["member:", m, ..] => members.push((at - 1, m.into())),
            ["inet", a, ..] => f.addrs.extend(a.parse::<Ipv4Addr>().map(IpAddr::V4)),
            ["inet6", a, ..] => {
                f.addrs.extend(a.split('%').next().unwrap_or("").parse::<Ipv6Addr>().map(IpAddr::V6));
                if let Some(s) = w.iter().position(|&x| x == "scopeid").and_then(|i| w.get(i + 1)) {
                    f.scope = u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    // Thunderbolt の口は、まとめて 1 つのブリッジ（bridge0）になっている
    for (i, m) in members {
        if v.iter().any(|f| f.name == m && f.kind == Michi::Thunderbolt) {
            v[i].kind = Michi::Thunderbolt;
        }
    }
    v
}

/// この Mac の側のアドレスが、どの口のものか
fn find(v: &[Iface], a: &SocketAddr) -> Michi {
    let scope = if let SocketAddr::V6(a) = a { a.scope_id() } else { 0 };
    let ip = a.ip().to_canonical();
    if ip.is_loopback() {
        return Michi::Local;
    }
    let hit = v.iter().find(|f| if scope != 0 { f.scope == scope } else { f.addrs.contains(&ip) });
    hit.map_or(Michi::Unknown, |f| f.kind)
}

/// 口の一覧を使って f を動かす。一覧は 10 秒のあいだ使い回す
fn with<R>(f: impl FnOnce(&[Iface]) -> R) -> R {
    static TABLE: Mutex<Option<(Instant, Vec<Iface>)>> = Mutex::new(None);
    let mut t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    if t.as_ref().is_none_or(|t| t.0.elapsed() > Duration::from_secs(10)) {
        let o = std::process::Command::new("/sbin/ifconfig").arg("-v").output();
        let text = o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        *t = Some((Instant::now(), parse(&text)));
    }
    f(&t.as_ref().unwrap().1)
}

/// つながった接続の、この Mac の側のアドレスから道を見る
pub fn of(local: &SocketAddr) -> Michi {
    with(|v| find(v, local))
}

/// to へつなぐとき、この Mac のどのアドレスから出ていくか（UDP の connect は行き先を決めるだけで、何も送らない）
fn leaves_from(to: &SocketAddr) -> Option<SocketAddr> {
    let any: IpAddr = if to.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    let s = UdpSocket::bind((any, 0)).ok()?;
    s.connect(to).ok()?;
    s.local_addr().ok()
}

/// 相手のアドレスを、速い道から順に並べる。同じ道の中では元の順のまま
pub fn sort(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut v = addrs.to_vec();
    if v.len() > 1 {
        with(|t| v.sort_by_cached_key(|a| leaves_from(a).map_or(Michi::Unknown, |l| find(t, &l))));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
lo0: flags=8049<UP,LOOPBACK> mtu 16384 index 1
\tinet 127.0.0.1 netmask 0xff000000
\tinet6 fe80::1%lo0 prefixlen 64 scopeid 0x1
en1: flags=8963<UP,BROADCAST> mtu 1500 index 11
\ttype: IP over Thunderbolt
\tagent domain:Skywalk type:NetIf flags:0xa443
en0: flags=8863<UP,BROADCAST> mtu 1500 index 15
\tinet6 fe80::c:1%en0 prefixlen 64 secured scopeid 0xf
\tinet 192.0.2.7 netmask 0xffffff00 broadcast 192.0.2.255
\tinet6 2001:db8::5 prefixlen 64 autoconf secured
\ttype: Wi-Fi
bridge0: flags=8863<UP,BROADCAST> mtu 1500 index 14
\tmember: en1 flags=3<LEARNING,DISCOVER>
\tinet 169.254.1.2 netmask 0xffff0000
\tinet6 fe80::b:1%bridge0 prefixlen 64 scopeid 0xe
en21: flags=8863<UP,BROADCAST> mtu 1500 index 35
\tinet 169.254.3.4 netmask 0xffff0000
\ttype: USB Ethernet
bridge100: flags=8863<UP,BROADCAST> mtu 1500 index 40
\tmember: vmenet0 flags=3<LEARNING,DISCOVER>
\tinet 192.0.2.99 netmask 0xffffff00
";

    #[test]
    fn finds_the_kind() {
        let v = parse(TEXT);
        for (a, k) in [
            ("127.0.0.1:1", Michi::Local),
            ("192.0.2.7:1", Michi::Wifi),
            ("[::ffff:192.0.2.7]:1", Michi::Wifi),
            ("[2001:db8::5]:1", Michi::Wifi),
            ("[fe80::c:1%15]:1", Michi::Wifi),
            ("169.254.1.2:1", Michi::Thunderbolt),
            ("[fe80::b:1%14]:1", Michi::Thunderbolt),
            ("169.254.3.4:1", Michi::Usb),
            ("192.0.2.99:1", Michi::Unknown),
            ("198.51.100.1:1", Michi::Unknown),
        ] {
            assert_eq!(find(&v, &a.parse().unwrap()), k, "{a}");
        }
        assert!(Michi::Thunderbolt < Michi::Usb && Michi::Usb < Michi::Wifi);
    }

    #[test]
    fn local_first() {
        // 送り先のない番地（文書用）より、この Mac の中を先にする
        let a: Vec<SocketAddr> = ["192.0.2.1:9", "127.0.0.1:9"].iter().map(|a| a.parse().unwrap()).collect();
        assert_eq!(sort(&a)[0], a[1]);
    }
}
