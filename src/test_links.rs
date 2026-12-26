//! リンクと、Windows が読み替える名前を扱うテストの共通部品。

use std::path::{Path, PathBuf};

/// `\\?\` を付けて、末尾の `.` や予約名が読み替えられないパスにする。
pub(crate) fn verbatim(path: &Path) -> PathBuf {
    PathBuf::from(format!(r"\\?\{}", path.display()))
}

/// 読み替えられる名前のファイルを含んでいても消せる一時フォルダ。
pub(crate) struct VerbatimTempDir(tempfile::TempDir);

impl VerbatimTempDir {
    pub(crate) fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for VerbatimTempDir {
    fn drop(&mut self) {
        let removed = std::fs::remove_dir_all(verbatim(self.0.path()));
        if !std::thread::panicking() {
            removed.expect("一時フォルダを消せない");
        }
    }
}

/// ジャンクションを作る（管理者権限は要らない）。
pub(crate) fn junction(link: &Path, target: &Path) {
    let out = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(out.status.success(), "mklink /J に失敗: {out:?}");
}

/// シンボリックリンクの作成結果を調べる。権限がない（os error 1314）ときだけ `false` を返す。
fn created(result: std::io::Result<()>) -> bool {
    match result {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(1314) => {
            eprintln!("シンボリックリンクを作る権限がないので、このテストは終える: {e}");
            false
        }
        Err(e) => panic!("シンボリックリンクを作れない: {e}"),
    }
}

pub(crate) fn symlink_dir(link: &Path, target: &Path) -> bool {
    created(std::os::windows::fs::symlink_dir(target, link))
}

pub(crate) fn symlink_file(link: &Path, target: &Path) -> bool {
    created(std::os::windows::fs::symlink_file(target, link))
}

/// テスト用に作ったフォルダやリンクに、`icacls` で Everyone の拒否を設定する。
/// 破棄するとき（テストが失敗したときも）に解除する。
///
/// 一時フォルダより後に宣言して、先に破棄されるようにする。
#[derive(Default)]
pub(crate) struct Denied(Vec<(PathBuf, bool)>);

impl Denied {
    fn icacls(path: &Path, link: bool, args: &[&str]) -> bool {
        let mut command = std::process::Command::new("icacls");
        command.arg(path).args(args);
        // `/L` はリンクの行き先でなく、リンク自体に設定する
        if link {
            command.arg("/L");
        }
        command.output().is_ok_and(|out| out.status.success())
    }

    fn deny(&mut self, path: &Path, link: bool, rights: &str) {
        self.0.push((path.to_path_buf(), link));
        let ace = format!("*S-1-1-0:({rights})");
        assert!(
            Self::icacls(path, link, &["/deny", &ace]),
            "icacls に失敗: {path:?}"
        );
    }

    /// `link` の属性を読めなくする。親フォルダの一覧の権限があると属性は読めるので、両方を拒否する。
    pub(crate) fn hide_attributes(&mut self, link: &Path) {
        self.deny(link, true, "RA");
        self.deny(link.parent().unwrap(), false, "RD");
        let error = std::fs::symlink_metadata(link).expect_err("属性が読めてしまう");
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::PermissionDenied,
            "{error}"
        );
    }
}

impl Drop for Denied {
    fn drop(&mut self) {
        // 親の拒否を先に外す
        for (path, link) in self.0.iter().rev() {
            let removed = Self::icacls(path, *link, &["/remove:d", "*S-1-1-0"]);
            if !std::thread::panicking() {
                assert!(removed, "拒否を解除できない: {path:?}");
            }
        }
    }
}
