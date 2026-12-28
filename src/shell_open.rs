//! ファイル・フォルダを OS の関連付けで開く。
//!
//! パスの文字列を `ShellExecuteExW` に渡すと、拡張子のない `README` やフォルダ `docs` を
//! 開いたときに、隣の `README.bat` / `docs.bat` が起動される。そこで `SHParseDisplayName` で
//! 対象そのものの PIDL を取得し、PIDL を `ShellExecuteExW` に渡す。

use std::path::Path;

/// `path` を OS の関連付けで開く。`Err` は利用者に見せる理由（パスを含む）。
///
/// UI を出さない指定で開くが、呼び出し先の都合で戻らないことがあるので、UI スレッドからは呼ばない。
#[cfg(windows)]
pub fn open_path(path: &Path) -> Result<(), String> {
    imp::open_path_with(path, imp::shell_execute)
}

#[cfg(not(windows))]
pub fn open_path(path: &Path) -> Result<(), String> {
    Err(format!(
        "この OS ではファイルを開けません: {}",
        path.display()
    ))
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, PathBuf, Prefix};
    use std::sync::Once;

    use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_NO_ASSOCIATION, GetLastError};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoIncrementMTAUsage, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
        SHParseDisplayName, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /// COM を、プロセスが終わるまで有効なままにする。
    ///
    /// COM を保持し続けるスレッドが無いまま、複数のスレッドが初期化と解放を並行して行うと、まれに Windows の
    /// DLL が `CO_E_SERVER_STOPPING` の例外を処理できず、プロセスごと異常終了する（`ARCHITECTURE.md` DP-UI-14）。
    fn keep_com_alive() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let mut cookie = std::ptr::null_mut();
            // SAFETY: 出力先は有効なローカル変数。解放しないので、受け取った値は使わない。
            // 失敗しても、スレッドごとの初期化だけで開けるので、結果は見ない。
            unsafe { CoIncrementMTAUsage(&mut cookie) };
        });
    }

    /// このスレッドの COM の初期化。初期化できたときだけ、破棄するときに対で解放する。
    struct Com {
        initialized: bool,
    }

    impl Com {
        fn new() -> Self {
            keep_com_alive();
            // SAFETY: 予約引数は NULL。成功した呼び出しは `drop` の `CoUninitialize` と対にする。
            let hr = unsafe {
                CoInitializeEx(
                    std::ptr::null(),
                    (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                )
            };
            Self {
                initialized: hr >= 0,
            }
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: 同じスレッドで成功した `CoInitializeEx` と対になる
                // （`Com` は `open_path_with` のローカル変数で、他のスレッドに渡さない）。
                unsafe { CoUninitialize() };
            }
        }
    }

    /// `SHParseDisplayName` が確保した PIDL。
    struct Pidl(*mut ITEMIDLIST);

    impl Drop for Pidl {
        fn drop(&mut self) {
            // SAFETY: `SHParseDisplayName` が確保したメモリで、解放するのはここだけ（NULL は許される）。
            unsafe { CoTaskMemFree(self.0.cast()) };
        }
    }

    /// NUL で終わる UTF-16 にする。途中に NUL があると Windows 側で切り詰められるので断る。
    pub(super) fn to_wide(path: &Path) -> Result<Vec<u16>, String> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(format!(
                "パスに使えない文字が含まれています: {}",
                path.display()
            ));
        }
        wide.push(0);
        Ok(wide)
    }

    /// 開いてよいパスか調べ、絶対パスにして返す。
    fn checked_path(path: &Path) -> Result<PathBuf, String> {
        // Windows は名前の末尾の `.` と空白を無視して別の名前に読み替える。
        // `absolute` が末尾の `.` を落とすので、その前に調べる。
        let renamed = path.components().any(|c| {
            matches!(c, Component::Normal(name)
                if matches!(name.as_encoded_bytes().last(), Some(b'.' | b' ')))
        });
        if renamed {
            return Err(format!(
                "末尾が「.」か空白の名前は開けません: {}",
                path.display()
            ));
        }
        let absolute = std::path::absolute(path)
            .map_err(|e| format!("パスを解釈できません（{e}）: {}", path.display()))?;
        // UNC などはつなぐだけで認証情報が外に出うる（S-9）。ネットワークに触れる前に断る。
        let local = matches!(
            absolute.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))
        );
        if !local {
            return Err(format!(
                "ローカルドライブ以外のパスは開けません: {}",
                path.display()
            ));
        }
        Ok(absolute)
    }

    pub(super) fn execute_info(pidl: *const ITEMIDLIST) -> SHELLEXECUTEINFOW {
        // SAFETY: 整数と生ポインタだけの C の構造体で、すべて 0 は有効な値（未指定）。
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        // `lpFile`・`lpVerb` は NULL のままにする。文字列を渡すと隣の `.bat` などに補完される。
        info.fMask = SEE_MASK_IDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpIDList = pidl.cast_mut().cast();
        info.nShow = SW_SHOWNORMAL;
        info
    }

    /// `Err` は `GetLastError` の値。
    pub(super) fn shell_execute(info: &mut SHELLEXECUTEINFOW) -> Result<(), u32> {
        // SAFETY: `info` は `execute_info` で組み立てたもので、`lpIDList` の PIDL は呼び出し元が保持している。
        if unsafe { ShellExecuteExW(info) } == 0 {
            // SAFETY: 引数なし。他の API を呼ぶ前に読む。
            return Err(unsafe { GetLastError() });
        }
        Ok(())
    }

    pub(super) fn launch_result(path: &Path, result: Result<(), u32>) -> Result<(), String> {
        match result {
            Ok(()) | Err(ERROR_CANCELLED) => Ok(()),
            Err(ERROR_NO_ASSOCIATION) => Err(format!(
                "この種類のファイルに関連付けられたアプリがありません: {}",
                path.display()
            )),
            Err(code) => Err(format!(
                "開けませんでした（{}）: {}",
                std::io::Error::from_raw_os_error(code as i32),
                path.display()
            )),
        }
    }

    /// Win32 のエラーを包んだ HRESULT（`0x8007xxxx`）は、下位 16 ビットのエラー番号に直す。
    pub(super) fn hresult_error(hr: i32) -> std::io::Error {
        let code = if hr as u32 & 0xFFFF_0000 == 0x8007_0000 {
            hr & 0xFFFF
        } else {
            hr
        };
        std::io::Error::from_raw_os_error(code)
    }

    /// `open_path` の本体。テストでは `launch` を差し替えて、実際には開かない。
    pub(super) fn open_path_with(
        path: &Path,
        launch: impl FnOnce(&mut SHELLEXECUTEINFOW) -> Result<(), u32>,
    ) -> Result<(), String> {
        let absolute = checked_path(path)?;
        let wide = to_wide(&absolute)?;
        // 後に宣言した `pidl` が先に破棄されるので、COM の解放は PIDL の解放より後になる。
        let _com = Com::new();
        let mut pidl = Pidl(std::ptr::null_mut());
        let mut attributes = 0;
        // SAFETY: `wide` は NUL で終わり、呼び出しの間有効。出力先は `pidl.0` と `attributes` で、
        // 使わないバインドコンテキストには NULL が許される。
        let hr = unsafe {
            SHParseDisplayName(
                wide.as_ptr(),
                std::ptr::null_mut(),
                &mut pidl.0,
                SFGAO_FOLDER | SFGAO_STREAM,
                &mut attributes,
            )
        };
        // 失敗しても文字列渡しには切り替えない（別のファイルに補完されて実行されうる）。
        if hr < 0 {
            return Err(format!(
                "開けませんでした（{}）: {}",
                hresult_error(hr),
                path.display()
            ));
        }
        // 呼び出し側の判定漏れに備える（S-15）。ディスクを見て調べると、PIDL を取得するまでの間に
        // 同名のファイルへ差し替えられうるので、取得した PIDL の属性で判定する。
        // `.library-ms` などのファイルは FOLDER と STREAM の両方が付くので、FOLDER だけのものをフォルダとみなす。
        let is_folder = attributes & (SFGAO_FOLDER | SFGAO_STREAM) == SFGAO_FOLDER;
        if !is_folder && crate::app_logic::is_executable_file(&absolute) {
            return Err(format!(
                "実行されうるファイルは開けません: {}",
                path.display()
            ));
        }
        let mut info = execute_info(pidl.0);
        launch_result(path, launch(&mut info))
    }
}

/// 実際に開く処理は呼ばない。`open_path_with` に記録用の関数を渡して、直前までを確かめる
/// （検査を壊したときにも、アプリが起動しないようにするため）。
#[cfg(all(test, windows))]
mod tests {
    use super::imp::*;
    use std::fs;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_NO_ASSOCIATION};
    use windows_sys::Win32::System::Com::{APTTYPE_MTA, CoGetApartmentType};
    use windows_sys::Win32::UI::Shell::{
        GPFIDL_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC,
        SHGetPathFromIDListEx,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /// 開く直前の PIDL をパスに戻して返す。
    fn target_of(path: &Path) -> Result<PathBuf, String> {
        let mut target = None;
        open_path_with(path, |info| {
            let mut buf = vec![0u16; 4096];
            // SAFETY: `lpIDList` はこの呼び出しの間有効な PIDL。`buf` の長さを渡している。
            let ok = unsafe {
                SHGetPathFromIDListEx(
                    info.lpIDList.cast(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    GPFIDL_DEFAULT,
                )
            };
            assert_ne!(ok, 0, "PIDL をパスに戻せない");
            let len = buf.iter().position(|&c| c == 0).expect("NUL がない");
            target = Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])));
            Ok(())
        })?;
        Ok(target.expect("開く処理まで進んでいない"))
    }

    fn assert_targets(path: &Path) {
        let target = target_of(path).expect("開けるはず");
        assert_eq!(target.file_name(), path.file_name(), "{target:?}");
        assert_eq!(
            fs::canonicalize(&target).unwrap(),
            fs::canonicalize(path).unwrap()
        );
    }

    /// 検査で断られ、開く処理まで進まないことを確かめて、理由を返す。
    fn rejected(path: &Path) -> String {
        let mut launched = false;
        let result = open_path_with(path, |_| {
            launched = true;
            Ok(())
        });
        assert!(!launched, "{path:?} が開く処理まで進んだ");
        result.expect_err("断るはず")
    }

    fn file(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, "").unwrap();
        p
    }

    #[test]
    fn extensionless_file_resolves_to_itself_not_sibling_bat() {
        let dir = tempfile::tempdir().unwrap();
        file(dir.path(), "README.bat");
        assert_targets(&file(dir.path(), "README"));
    }

    #[test]
    fn folder_resolves_to_itself_not_sibling_bat() {
        let dir = tempfile::tempdir().unwrap();
        file(dir.path(), "docs.bat");
        let docs = dir.path().join("docs");
        fs::create_dir(&docs).unwrap();
        assert_targets(&docs);
    }

    #[test]
    fn extension_with_space_resolves_to_itself() {
        let dir = tempfile::tempdir().unwrap();
        file(dir.path(), "memo 1. gaiyo.bat");
        assert_targets(&file(dir.path(), "memo 1. gaiyo"));
    }

    #[test]
    fn path_longer_than_260_chars_resolves_to_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut deep = dir.path().to_path_buf();
        while deep.as_os_str().len() <= 300 {
            deep.push("a".repeat(50));
        }
        fs::create_dir_all(&deep).unwrap();
        file(&deep, "README.bat");
        let readme = file(&deep, "README");
        assert!(readme.as_os_str().len() > 260);
        assert_targets(&readme);
    }

    #[test]
    fn missing_path_fails_without_falling_back_to_sibling_bat() {
        let dir = tempfile::tempdir().unwrap();
        file(dir.path(), "only.bat");
        let message = rejected(&dir.path().join("only"));
        assert!(message.contains("only"), "{message}");
    }

    /// `SHParseDisplayName` の HRESULT は、Win32 のエラー番号に直して示す。
    #[test]
    fn missing_path_error_shows_win32_error_number() {
        let dir = tempfile::tempdir().unwrap();
        let message = rejected(&dir.path().join("missing.txt"));
        assert!(message.contains("os error 2)"), "{message}");
    }

    #[test]
    fn only_wrapped_win32_hresults_are_unwrapped() {
        let code = |hr: u32| hresult_error(hr as i32).raw_os_error();
        assert_eq!(code(0x8007_0005), Some(5));
        // E_FAIL はそのまま
        assert_eq!(code(0x8000_4005), Some(0x8000_4005_u32 as i32));
    }

    #[test]
    fn execute_info_carries_pidl_and_no_file_name() {
        let pidl = std::ptr::without_provenance(0x1000);
        let info = execute_info(pidl);
        assert_eq!(info.lpIDList.cast_const(), pidl.cast());
        assert!(info.lpFile.is_null());
        assert!(info.lpVerb.is_null());
        assert_eq!(
            info.fMask,
            SEE_MASK_IDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI
        );
        assert_eq!(info.nShow, SW_SHOWNORMAL);
        assert_eq!(info.cbSize as usize, size_of_val(&info));
    }

    #[test]
    fn names_ending_with_dot_or_space_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        file(dir.path(), "run.bat");
        file(dir.path(), "note.txt");
        fs::create_dir(dir.path().join("link")).unwrap();
        file(&dir.path().join("link"), "a.txt");
        for name in [
            "run.bat.",
            "note.txt.",
            "note.txt ",
            r"link.\a.txt",
            r"link \a.txt",
        ] {
            let message = rejected(&dir.path().join(name));
            assert!(message.contains("末尾"), "{name:?}: {message}");
        }
    }

    #[test]
    fn parent_dir_components_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let note = file(dir.path(), "note.txt");
        fs::create_dir(dir.path().join("sub")).unwrap();
        let path = dir.path().join("sub").join("..").join("note.txt");
        assert_eq!(
            fs::canonicalize(target_of(&path).unwrap()).unwrap(),
            fs::canonicalize(note).unwrap()
        );
    }

    /// 検査が壊れても外に出ないよう、サーバー名はループバックにする。
    #[test]
    fn non_drive_paths_are_rejected_before_parsing() {
        for path in [
            r"\\127.0.0.1\share\a.txt",
            "//127.0.0.1/share/a.txt",
            r"\\?\C:\Windows",
            r"\\?\UNC\127.0.0.1\share",
            r"\\.\C:\Windows",
        ] {
            let message = rejected(Path::new(path));
            assert!(message.contains("ローカルドライブ"), "{path}: {message}");
        }
    }

    #[test]
    fn shell_namespace_names_are_not_opened() {
        rejected(Path::new("shell:startup"));
    }

    #[test]
    fn executable_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.exe", "a.bat", "a.sh", "a.ps1", "a.library-ms"] {
            let message = rejected(&file(dir.path(), name));
            assert!(message.contains("実行"), "{name}: {message}");
        }
    }

    #[test]
    fn folder_named_like_an_executable_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("x.sh");
        fs::create_dir(&folder).unwrap();
        assert_targets(&folder);
    }

    #[test]
    fn path_with_interior_nul_is_rejected() {
        assert!(to_wide(Path::new("C:\\a\0b")).is_err());
        assert_eq!(to_wide(Path::new("ab")).unwrap(), [97, 98, 0]);
    }

    #[test]
    fn user_cancel_is_not_an_error() {
        let path = Path::new(r"C:\a.txt");
        assert_eq!(launch_result(path, Ok(())), Ok(()));
        assert_eq!(launch_result(path, Err(ERROR_CANCELLED)), Ok(()));
    }

    #[test]
    fn failure_message_contains_reason_and_path() {
        let path = Path::new(r"C:\a.zzz");
        let no_app = launch_result(path, Err(ERROR_NO_ASSOCIATION)).unwrap_err();
        assert!(
            no_app.contains("関連付けられたアプリがありません"),
            "{no_app}"
        );
        assert!(no_app.contains(r"C:\a.zzz"), "{no_app}");
        let other = launch_result(path, Err(5)).unwrap_err();
        let os = std::io::Error::from_raw_os_error(5).to_string();
        assert!(other.contains(&os), "{other}");
        assert!(other.contains(r"C:\a.zzz"), "{other}");
    }

    /// COM を保持し続けるスレッドが無いと、`SHParseDisplayName` の並行実行中に、Windows の DLL の中で
    /// プロセスごと異常終了する（0xc0000409）。開き終わった後も COM が残っていることを確かめる。
    ///
    /// ほかのテストが COM を使っている間は、対策が無くても COM が残っているように見えるので、
    /// このテストだけを子プロセスで動かして判定する。
    #[test]
    fn com_stays_alive_after_the_opening_thread_ends() {
        const CHILD: &str = "OFFICE_GREP_TEST_COM_CHILD";
        const NAME: &str = "shell_open::tests::com_stays_alive_after_the_opening_thread_ends";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            // 名前が変わると 0 件の実行で成功してしまうので、件数も見る。
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{}\n{stdout}\n{stderr}",
                output.status
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let note = file(dir.path(), "note.txt");
        std::thread::spawn(move || open_path_with(&note, |_| Ok(())))
            .join()
            .unwrap()
            .unwrap();
        let (mut kind, mut qualifier) = (0, 0);
        // SAFETY: 出力先はどちらも有効なローカル変数。
        let hr = unsafe { CoGetApartmentType(&mut kind, &mut qualifier) };
        // このスレッドは COM を初期化していないので、プロセスに MTA が無ければ CO_E_NOTINITIALIZED になる。
        assert_eq!((hr, kind), (0, APTTYPE_MTA), "hr = {hr:#x}");
    }

    /// 構造体の大きさを 0 にして必ず失敗させるので、何も起動しない。
    #[test]
    fn shell_execute_reports_api_failure() {
        let mut info = execute_info(std::ptr::null());
        info.cbSize = 0;
        assert!(shell_execute(&mut info).is_err());
    }

    #[test]
    fn launch_failure_is_returned_to_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        let note = file(dir.path(), "note.txt");
        let result = open_path_with(&note, |_| Err(ERROR_NO_ASSOCIATION));
        assert!(result.unwrap_err().contains("note.txt"));
    }
}
