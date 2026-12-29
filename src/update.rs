//! 手伝う Mac の blendrt を、描いている Mac と同じ版に自動で入れ替える（段階 118）。
//!
//! 描く Mac は、addon/tetsudai.sh が版の印ごとにしまった、署名と公証の済んだ blendrt を送る（share.rs）。手伝う Mac は、今動いている
//! 自分と同じ開発元（Team ID）の署名があるものだけを受け入れる。署名と版を確かめてから入れ替えるので、だめなときは今の版がそのまま残る。
use anyhow::{Context, Result, bail, ensure};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Utsuroi が合言葉などをしまう場所
pub fn home() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var("HOME").context("HOME がありません")?).join("Library/Application Support/blendrt"))
}

/// この版の、手伝う Mac へ送る blendrt（用意があれば）
pub fn bundle() -> Option<PathBuf> {
    let p = home().ok()?.join(format!("haifu/blendrt-{}", crate::share::build_key()));
    p.is_file().then_some(p)
}

/// 署名の開発元（Team ID）
fn team(exe: &Path) -> Result<String> {
    let o = Command::new("/usr/bin/codesign").args(["-d", "--verbose=2"]).arg(exe).output().context("codesign を動かせません")?;
    let text = String::from_utf8_lossy(&o.stderr);
    let id = text.lines().find_map(|l| l.strip_prefix("TeamIdentifier=")).unwrap_or("").trim();
    ensure!(
        id.len() == 10 && id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
        "この Mac の blendrt に開発元の署名がないので、相手を確かめられません（out/tetsudai.zip のものを使ってください）"
    );
    Ok(id.into())
}

/// Apple が発行した Developer ID で、開発元が team の、blendrt という名前の署名か
fn verify(file: &Path, team: &str) -> Result<()> {
    let req = format!(
        "=identifier \"blendrt\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{team}\""
    );
    let o = Command::new("/usr/bin/codesign").args(["--verify", "--strict", "-R", &req]).arg(file).output()?;
    ensure!(o.status.success(), "届いた blendrt の署名が、今の版と同じ開発元のものではありません");
    Ok(())
}

/// 届いた blendrt を確かめて、exe と入れ替える。build は、描いている Mac の版の印
pub fn install(exe: &Path, body: &[u8], build: u64) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let team = team(exe)?;
    let tmp = exe.with_file_name(format!(".blendrt-new-{}", std::process::id()));
    let res = (|| {
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o755).open(&tmp).context("blendrt のあるフォルダに書けません")?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        verify(&tmp, &team)?;
        // 署名を確かめた後で動かして、この Mac で動くことと、版が合うことを見る
        let o = Command::new(&tmp).arg("--build-key").output().context("届いた blendrt を動かせません")?;
        ensure!(
            o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == build.to_string(),
            "届いた blendrt の版が、描いている Mac と違います"
        );
        // 動いているファイルに上書きすると落ちるので、名前を付け替える
        std::fs::rename(&tmp, exe).context("blendrt を入れ替えられません")
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// 今動いている blendrt のファイル
pub fn current() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize()?)
}

/// 同じ引数で動かし直す（うまくいけば戻らない）
pub fn restart(exe: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    let e = Command::new(exe).args(std::env::args_os().skip(1)).exec();
    bail!("新しい blendrt を動かせません: {e}")
}
