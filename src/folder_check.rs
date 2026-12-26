//! 検索フォルダのパスが、リンク経由でネットワーク上を指していないかを調べる。

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, Prefix};

/// たどるリンクの数の上限。これを超えたら（リンクの輪を含む）断る。
const MAX_LINKS: usize = 40;

/// 名前の末尾が `.` か空白か。Windows は、パスの中の位置によってはこれを落として別の名前として扱う。
pub(crate) fn ends_with_dot_or_space(name: &str) -> bool {
    name.ends_with(['.', ' '])
}

/// 名前に使えない文字があるか。`:` は代替データストリームの指定（`link:s`）になる。
/// リンク `link` にストリーム `s` がないと、調べたときは「存在しない」になるが、開くとリンクをたどる。
fn has_forbidden_char(name: &str) -> bool {
    name.contains(['<', '>', ':', '"', '|', '?', '*'])
}

/// `path` に、使えない文字を含む名前の要素があるか（ドライブ文字の `:` は含めない）。
pub fn has_forbidden_name(path: &Path) -> bool {
    path.components().any(
        |c| matches!(c, Component::Normal(name) if has_forbidden_char(&name.to_string_lossy())),
    )
}

/// `path` に、末尾が `.` か空白の名前の要素があるか。
pub fn has_dot_or_space_suffix(path: &Path) -> bool {
    path.components().any(
        |c| matches!(c, Component::Normal(name) if ends_with_dot_or_space(&name.to_string_lossy())),
    )
}

/// `path` の途中のリンク（ジャンクションを含む）をたどると、ローカル以外に出るか。
/// 行き先を確かめられないときと、リンクが [`MAX_LINKS`] を超えて続くときも `true`。
///
/// `path` は `std::path::absolute` で正規化し、UNC でないことを確かめたもの。
///
/// 行き先を開くとそれだけで接続になるので、`symlink_metadata` と `read_link` だけを使い、
/// 上の要素から 1 段ずつ調べる。要素が存在しなければ、そこで調べるのをやめる。
/// Windows の解釈を確定できない形は、通さずに `true` にする。
pub fn leads_to_network(path: &Path) -> bool {
    if !cfg!(windows) || path.as_os_str().is_empty() {
        return false;
    }
    // 調べる要素が最後になっても名前が読み替えられないように、`\\?\` を付けて調べる
    let Some(mut path) = to_verbatim(path) else {
        return true;
    };
    let mut followed = 0;
    'restart: loop {
        let mut current = PathBuf::new();
        let mut components = path.components();
        while let Some(component) = components.next() {
            let parent = current.clone();
            current.push(component);
            if !matches!(component, Component::Normal(_)) {
                continue;
            }
            let meta = match std::fs::symlink_metadata(&current) {
                Ok(meta) => meta,
                Err(err) => return err.kind() != ErrorKind::NotFound,
            };
            if !meta.file_type().is_symlink() {
                continue;
            }
            if followed == MAX_LINKS {
                return true;
            }
            let Ok(target) = std::fs::read_link(&current) else {
                return true;
            };
            let Some(mut next) = resolve_target(&parent, &target, followed > 0) else {
                return true;
            };
            followed += 1;
            next.extend(components);
            path = next;
            continue 'restart;
        }
        return false;
    }
}

/// ローカルのドライブかボリュームの絶対パスを、名前を変えずに `\\?\` 付きにする。
fn to_verbatim(path: &Path) -> Option<PathBuf> {
    if has_forbidden_name(path) {
        return None;
    }
    let mut verbatim = local_root(path)?;
    for component in path.components() {
        match component {
            Component::Normal(name) => verbatim.push(name),
            Component::ParentDir => return None,
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
        }
    }
    Some(verbatim)
}

/// `parent` にあるリンクの行き先 `target` を、`\\?\` 付きのパスにする。`after_link` は、
/// ここまでにほかのリンクをたどったか。
///
/// ローカルのドライブかボリュームと確定できなければ `None`。次の形も `None` にする。
///
/// - ドライブなどがなく `\` で始まる行き先。`\Device\Mup\...` などの NT のパスと区別できない
/// - 使えない文字を含む名前（[`has_forbidden_name`]）
/// - `..` を含む絶対パス
/// - リンクをたどった後の、`..` を含む相対パス。Windows はたどる前のパスから数える
///
/// リンクの行き先は、末尾の `.` などを読み替えずにたどられる。同じ名前で調べられるように
/// `\\?\` を付ける。
fn resolve_target(parent: &Path, target: &Path, after_link: bool) -> Option<PathBuf> {
    let has_prefix = matches!(target.components().next(), Some(Component::Prefix(_)));
    // 絶対パスは接頭辞とルートの両方を持ち、相対パスはどちらも持たない
    if has_prefix != target.has_root() || has_forbidden_name(target) {
        return None;
    }
    let has_parent_dir = target.components().any(|c| c == Component::ParentDir);
    if has_parent_dir && (has_prefix || after_link) {
        return None;
    }
    let mut resolved = local_root(if has_prefix { target } else { parent })?;
    // 相対の行き先は、リンクのあるフォルダに続ける
    let base = (!has_prefix).then_some(parent);
    for component in base
        .into_iter()
        .flat_map(Path::components)
        .chain(target.components())
    {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
        }
    }
    Some(resolved)
}

/// `path` がローカルのドライブかボリュームのパスなら、そのルートを `\\?\` 付きで返す。
fn local_root(path: &Path) -> Option<PathBuf> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            Some(PathBuf::from(format!(r"\\?\{}:\", char::from(drive))))
        }
        Prefix::Verbatim(name) if name.to_string_lossy().starts_with("Volume{") => {
            Some(PathBuf::from(format!(r"\\?\{}\", name.to_string_lossy())))
        }
        _ => None,
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::test_links::{junction, symlink_dir, verbatim};
    use std::path::PathBuf;

    /// 検査が壊れても外に出ないよう、ループバックにする。
    const UNC: &str = r"\\127.0.0.1\og-no-such-share";

    /// `dir` の下に、UNC を指すシンボリックリンクを作る。権限がなければ `None`。
    fn unc_link(dir: &Path) -> Option<PathBuf> {
        let link = dir.join("unc");
        symlink_dir(&link, Path::new(UNC)).then_some(link)
    }

    #[test]
    fn unc_link_is_found_as_the_folder_itself_or_as_a_parent() {
        let dir = tempfile::tempdir().unwrap();
        let Some(link) = unc_link(dir.path()) else {
            return;
        };
        assert!(leads_to_network(&link));
        assert!(leads_to_network(&link.join("sub").join("deeper")));
    }

    #[test]
    fn unc_link_is_found_behind_a_local_link() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let Some(_) = unc_link(&real) else {
            return;
        };
        let hop = dir.path().join("hop");
        junction(&hop, &real);
        assert!(leads_to_network(&hop.join("unc")));
        let direct = dir.path().join("direct");
        junction(&direct, &real.join("unc"));
        assert!(leads_to_network(&direct));
    }

    /// 相対パスの行き先は、リンクのある親フォルダから数える。
    #[test]
    fn relative_link_targets_are_followed_from_the_parent() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("real")).unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        if !symlink_dir(&dir.path().join("a").join("local"), Path::new(r"..\real")) {
            return;
        }
        assert!(!leads_to_network(&dir.path().join("a").join("local")));

        unc_link(dir.path()).unwrap();
        assert!(symlink_dir(
            &dir.path().join("a").join("remote"),
            Path::new(r"..\unc")
        ));
        assert!(leads_to_network(&dir.path().join("a").join("remote")));
    }

    /// 行き先の末尾の `.` は、そのままの名前として調べる（`dir.` を `dir` と読まない）。
    #[test]
    fn link_target_names_are_not_reinterpreted() {
        let tmp = crate::test_links::VerbatimTempDir::new();
        std::fs::create_dir(tmp.path().join("dir")).unwrap();
        let dotted = tmp.path().join("dir.");
        std::fs::create_dir(verbatim(&dotted)).unwrap();
        if unc_link(&verbatim(&dotted)).is_none() {
            return;
        }
        let hop = tmp.path().join("hop");
        assert!(symlink_dir(&hop, &verbatim(&dotted).join("unc")));
        assert!(leads_to_network(&hop));
    }

    /// 末尾が空白や `.` の名前は、最後の要素として調べると別の名前に読み替えられる。
    #[test]
    fn names_ending_with_dot_or_space_are_checked_as_they_are() {
        let tmp = crate::test_links::VerbatimTempDir::new();
        for name in ["foo ", "bar.."] {
            let plain = name.trim_end_matches([' ', '.']);
            std::fs::create_dir(tmp.path().join(plain)).unwrap();
            if !symlink_dir(&verbatim(&tmp.path().join(name)), Path::new(UNC)) {
                return;
            }
            assert!(
                leads_to_network(&tmp.path().join(name).join("sub")),
                "{name:?}"
            );
        }
    }

    /// ジャンクションを通った後の相対リンクの `..` は、Windows では通る前のパスから数える。
    #[test]
    fn parent_dir_in_a_link_behind_another_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let deep = dir.path().join("real").join("deep");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir(dir.path().join("real").join("x")).unwrap();
        junction(&a.join("hop"), &deep);
        // Windows は `a\hop\link` を `a\x` とたどる
        if !symlink_dir(&deep.join("link"), Path::new(r"..\x")) {
            return;
        }
        assert!(symlink_dir(&a.join("x"), Path::new(UNC)));
        assert!(leads_to_network(&a.join("hop").join("link")));
    }

    /// 属性を読めないリンクは、行き先を確かめられないので断る。
    #[test]
    fn a_link_whose_attributes_cannot_be_read_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let real = tempfile::tempdir().unwrap();
        std::fs::create_dir(real.path().join("sub")).unwrap();
        let link = dir.path().join("link");
        junction(&link, real.path());
        let mut denied = crate::test_links::Denied::default();
        denied.hide_attributes(&link);

        assert!(leads_to_network(&link.join("sub")));
    }

    #[test]
    fn dot_or_space_suffix_is_found_in_any_component() {
        for (path, expected) in [
            (r"C:\work\sub", false),
            (r"C:\a.b\c d", false),
            (r"C:\foo \sub", true),
            (r"C:\foo..\sub", true),
            (r"C:\sub\foo.", true),
        ] {
            assert_eq!(has_dot_or_space_suffix(Path::new(path)), expected, "{path}");
        }
    }

    /// `link:s` はリンクのストリームを調べると「存在しない」になるが、開くとリンクをたどる。
    #[test]
    fn stream_names_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        if !symlink_dir(&link, Path::new(UNC)) {
            return;
        }
        assert!(leads_to_network(&dir.path().join("link:s")));
        assert!(leads_to_network(&dir.path().join("link:s").join("sub")));
        let hop = dir.path().join("hop");
        assert!(symlink_dir(&hop, &dir.path().join("link:s")));
        assert!(leads_to_network(&hop));
        for target in [r"link:s", r"C:\link:s"] {
            assert_eq!(
                resolve_target(dir.path(), Path::new(target), false),
                None,
                "{target}"
            );
        }
    }

    /// 空欄は「フォルダが存在しません」と知らせるため、ここでは断らない。
    #[test]
    fn an_empty_path_passes() {
        assert!(!leads_to_network(Path::new("")));
    }

    #[test]
    fn absolute_symlinks_to_local_folders_pass() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        if !symlink_dir(&link, &real) {
            return;
        }
        assert!(!leads_to_network(&link));
    }

    #[test]
    fn local_folders_and_links_pass() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        let link = dir.path().join("link");
        junction(&link, &real);
        for path in [
            real.clone(),
            link.clone(),
            link.join("sub"),
            verbatim(&link).join("sub"),
            dir.path().join("missing").join("x"),
        ] {
            assert!(!leads_to_network(&path), "{path:?}");
        }
    }

    #[test]
    fn link_loop_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        junction(&a, &b);
        junction(&b, &a);
        assert!(leads_to_network(&a));
        assert!(leads_to_network(&a.join("sub")));
    }

    /// たどる回数の上限は 40 回。
    #[test]
    fn link_chain_is_refused_after_forty_links() {
        let dir = tempfile::tempdir().unwrap();
        let mut last = dir.path().join("real");
        std::fs::create_dir(&last).unwrap();
        let mut chain = Vec::new();
        for i in 1..=41 {
            let link = dir.path().join(format!("c{i}"));
            junction(&link, &last);
            chain.push(link.clone());
            last = link;
        }
        assert!(!leads_to_network(&chain[39]));
        assert!(leads_to_network(&chain[40]));
    }

    #[test]
    fn link_targets_are_local_only_for_drives_and_volumes() {
        let parent = Path::new(r"C:\base\dir");
        for (target, expected) in [
            (r"D:\x", r"\\?\D:\x"),
            (r"\\?\D:\x\dir.", r"\\?\D:\x\dir."),
            (
                r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\x",
                r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\x",
            ),
            (r"..\other", r"\\?\C:\base\other"),
            (r"sub\.\leaf", r"\\?\C:\base\dir\sub\leaf"),
            (r"..\..\..\..\top", r"\\?\C:\top"),
        ] {
            assert_eq!(
                resolve_target(parent, Path::new(target), false),
                Some(PathBuf::from(expected)),
                "{target}"
            );
        }
        for target in [
            r"\rooted",
            r"\Device\Mup\127.0.0.1\og-no-such-share",
            r"\GLOBAL??\UNC\127.0.0.1\og-no-such-share",
            r"\DosDevices\UNC\127.0.0.1\og-no-such-share",
            r"D:relative",
            r"D:\x\..\y",
            UNC,
            r"\\?\UNC\127.0.0.1\share",
            r"\\.\C:\x",
            r"\\?\GLOBALROOT\Device\Mup\127.0.0.1\share",
        ] {
            assert_eq!(
                resolve_target(parent, Path::new(target), false),
                None,
                "{target}"
            );
        }
        // リンクをたどった後の `..` は、どこから数えるか確定できないので解決しない
        assert_eq!(resolve_target(parent, Path::new(r"..\other"), true), None);
        assert!(resolve_target(parent, Path::new(r"sub\leaf"), true).is_some());
    }
}
