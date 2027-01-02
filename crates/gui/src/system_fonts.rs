//! Windows のフォントフォルダから日本語フォントを読み込む。
//!
//! 日本語フォントは exe に同梱せず、実行時に読み込む。使えるものが 1 つも無ければ、
//! egui の既定フォントだけで起動する。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{CloseHandle, MAX_PATH};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY,
    UnmapViewOfFile,
};
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

/// 1 ファイルの大きさの上限。これを超えるファイルは使わない。
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

/// 読み込みを試す日本語フォント。
pub struct Candidate {
    /// egui に登録する名前。
    pub name: &'static str,
    /// フォントフォルダ内のファイル名。
    pub file: &'static str,
    /// TTC 内の face の番号（TTF は 0）。
    pub index: u32,
    /// 可変フォントに指定する太さ（`wght`）。
    pub weight: Option<f32>,
    /// 収録字数が少なく、後ろの候補で補う必要がある。
    pub needs_supplement: bool,
}

/// 優先順に並べた候補。
pub const CANDIDATES: [Candidate; 4] = [
    // 可変フォントで既定の太さは Thin（wght 100）なので、Regular を指定する（DP-UI-12）。
    Candidate {
        name: "NotoSansJP",
        file: "NotoSansJP-VF.ttf",
        index: 0,
        weight: Some(400.0),
        needs_supplement: false,
    },
    // 収録字数は約 11,600。
    Candidate {
        name: "BIZUDPGothic",
        file: "BIZ-UDGothicR.ttc",
        index: 1,
        weight: None,
        needs_supplement: true,
    },
    Candidate {
        name: "YuGothicUI",
        file: "YuGothM.ttc",
        index: 1,
        weight: None,
        needs_supplement: false,
    },
    Candidate {
        name: "MSPGothic",
        file: "msgothic.ttc",
        index: 2,
        weight: None,
        needs_supplement: false,
    },
];

impl Candidate {
    /// ファイルの中身に、この候補の face の番号と太さを指定する。
    pub fn font_data(&self, mut data: egui::FontData) -> egui::FontData {
        data.index = self.index;
        if let Some(weight) = self.weight {
            data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
        }
        data
    }
}

/// Windows のフォントフォルダ。
///
/// 環境変数 `windir`・`SystemRoot` は第三者が差し替えられるので、Win32 API で求める。
pub fn windows_fonts_dir() -> Option<PathBuf> {
    let mut buffer = [0u16; MAX_PATH as usize];
    // SAFETY: 書き込み先と、その要素数を渡している。
    let len = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), MAX_PATH) } as usize;
    // 0 は失敗。バッファが足りないときは、必要な長さ（バッファ以上の値）が返る。
    if len == 0 || len >= buffer.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..len])).join("Fonts"))
}

/// `dir` から、使える候補を優先順に読み込む。戻り値は `(登録名, フォント)`。
///
/// ファイルはメモリにマップしたまま使うので、`dir` には、一般ユーザーが中身を
/// 書き換えられないフォルダを渡す（DP-UI-18）。
///
/// 候補を全部登録する必要はないので、補完が要らない候補を 1 つ読んだら打ち切る。
pub fn load(dir: &Path, candidates: &[Candidate]) -> Vec<(String, egui::FontData)> {
    let mut loaded = Vec::new();
    for candidate in candidates {
        let Some(file) = MappedFile::open(&dir.join(candidate.file)) else {
            continue;
        };
        let data = candidate.font_data(egui::FontData::from_blob(Arc::new(file), 0));
        if !has_glyphs(data.clone(), &['あ', '漢']) {
            continue;
        }
        loaded.push((candidate.name.to_owned(), data));
        if !candidate.needs_supplement {
            break;
        }
    }
    loaded
}

/// 読み取り専用でメモリにマップしたファイル。
///
/// フォントは起動中ずっと使うので、丸ごと読むとその大きさだけメモリを占める。マップすると、
/// 使った部分だけが読み込まれ、メモリが足りないときは OS が捨てられる。
struct MappedFile {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// SAFETY: マップした範囲は読み取り専用で、`MappedFile` を破棄するまで有効。
unsafe impl Send for MappedFile {}
// SAFETY: 同上。
unsafe impl Sync for MappedFile {}

impl MappedFile {
    /// マップできないとき、空のとき、[`MAX_FONT_BYTES`] を超えるときは `None`。
    fn open(path: &Path) -> Option<Self> {
        let file = std::fs::File::open(path).ok()?;
        let size = file.metadata().ok()?.len();
        if size == 0 || size > MAX_FONT_BYTES {
            return None;
        }
        let len = usize::try_from(size).ok()?;
        // SAFETY: `file` は開いたまま。大きさ 0 の指定は、ファイル全体を表す。
        let mapping = unsafe {
            CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            )
        };
        if mapping.is_null() {
            return None;
        }
        // SAFETY: `mapping` は有効なハンドル。ファイルが `len` より短くなっていれば失敗する。
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len) };
        // SAFETY: 有効なハンドルを 1 回だけ閉じる。マップした範囲は、閉じた後も有効。
        unsafe { CloseHandle(mapping) };
        (!view.Value.is_null()).then_some(Self { view, len })
    }
}

impl AsRef<[u8]> for MappedFile {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `len` バイトのマップに成功している。マップ中のファイルは Windows が
        // 短くさせないので、範囲は有効なまま。フォントフォルダのファイルを書き換えるには
        // 管理者の権限が要るので、起動中に中身が変わることは想定しない。
        unsafe { std::slice::from_raw_parts(self.view.Value.cast::<u8>(), self.len) }
    }
}

impl Drop for MappedFile {
    fn drop(&mut self) {
        // SAFETY: `MapViewOfFile` が返したアドレスを 1 回だけ解放する。
        unsafe { UnmapViewOfFile(self.view) };
    }
}

/// `chars` のすべてに字形があるか。解析できないフォントは false。
///
/// epaint は解析できないフォントを登録すると panic するので、本番の登録より前に、
/// そのフォントだけを入れた `Fonts` で実際にレイアウトして確かめる。
fn has_glyphs(data: egui::FontData, chars: &[char]) -> bool {
    use egui::epaint::text::{Fonts, TextOptions};
    catch_unwind(AssertUnwindSafe(|| {
        let mut definitions = egui::FontDefinitions::empty();
        definitions
            .font_data
            .insert("probe".to_owned(), data.into());
        definitions
            .families
            .insert(egui::FontFamily::Proportional, vec!["probe".to_owned()]);
        let mut fonts = Fonts::new(TextOptions::default(), definitions);
        let mut view = fonts.with_pixels_per_point(1.0);
        let mut uv_rect = |c: char| {
            let galley = view.layout_no_wrap(
                c.to_string(),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            galley.rows[0].glyphs[0].uv_rect
        };
        // 字形が無い字は、どのフォントにも無い U+FFFF と同じ字形になる。
        // 輪郭のデータが壊れていて何も描かれない字も、使えないものとして扱う。
        let tofu = uv_rect('\u{FFFF}');
        chars.iter().all(|&c| {
            let rect = uv_rect(c);
            !rect.is_nothing() && rect != tofu
        })
    }))
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// マップした中身がファイルと同じで、破棄するとファイルを手放すこと。
    /// マップ中のファイルは短くできないことを、手放したかどうかの判定に使う。
    #[test]
    fn mapped_file_has_the_same_bytes_and_is_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("font.bin");
        let content: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &content).unwrap();
        let shorten = || {
            let file = std::fs::OpenOptions::new().write(true).open(&path)?;
            file.set_len(1)
        };
        let mapped = MappedFile::open(&path).unwrap();
        assert_eq!(mapped.as_ref(), content);
        assert!(shorten().is_err(), "マップ中なのに短くできた");
        drop(mapped);
        shorten().unwrap();
    }

    /// テストで正常なフォントとして使うデータ。
    const NOTO: &[u8] = include_bytes!("../../../assets/NotoSansJP.ttf");

    const fn candidate(file: &'static str, index: u32, needs_supplement: bool) -> Candidate {
        Candidate {
            name: file,
            file,
            index,
            weight: None,
            needs_supplement,
        }
    }

    fn names(loaded: &[(String, egui::FontData)]) -> Vec<&str> {
        loaded.iter().map(|(name, _)| name.as_str()).collect()
    }

    #[test]
    fn candidates_are_listed_in_priority_order() {
        let table: Vec<_> = CANDIDATES
            .iter()
            .map(|c| (c.file, c.index, c.weight, c.needs_supplement))
            .collect();
        assert_eq!(
            table,
            [
                ("NotoSansJP-VF.ttf", 0, Some(400.0), false),
                ("BIZ-UDGothicR.ttc", 1, None, true),
                ("YuGothM.ttc", 1, None, false),
                ("msgothic.ttc", 2, None, false),
            ]
        );
    }

    #[test]
    fn windows_fonts_dir_is_the_fonts_folder() {
        let dir = windows_fonts_dir().expect("フォントフォルダを求められない");
        assert!(dir.ends_with("Fonts") && dir.is_dir(), "{dir:?}");
    }

    #[test]
    fn loading_stops_after_a_font_that_needs_no_supplement() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["full", "partial", "next", "last"] {
            std::fs::write(dir.path().join(file), NOTO).unwrap();
        }
        let full = [
            candidate("full", 0, false),
            candidate("partial", 0, true),
            candidate("next", 0, false),
        ];
        assert_eq!(names(&load(dir.path(), &full)), ["full"]);
        let partial = [
            candidate("absent", 0, false),
            candidate("partial", 0, true),
            candidate("next", 0, false),
            candidate("last", 0, false),
        ];
        assert_eq!(names(&load(dir.path(), &partial)), ["partial", "next"]);
    }

    /// cmap から `c` の対応を取り除いたフォントを作る（同じ区間の `c` より後ろの字も消える）。
    fn without_char(font: &[u8], c: char) -> Vec<u8> {
        let mut out = font.to_vec();
        let u16_at = |d: &[u8], at: usize| usize::from(u16::from_be_bytes([d[at], d[at + 1]]));
        let u32_at =
            |d: &[u8], at: usize| u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
        let code = u32::from(c);
        let record = (0..u16_at(font, 4))
            .map(|i| 12 + 16 * i)
            .find(|&at| &font[at..at + 4] == b"cmap")
            .unwrap();
        let cmap = u32_at(font, record + 8) as usize;
        for i in 0..u16_at(font, cmap + 2) {
            let table = cmap + u32_at(font, cmap + 4 + 8 * i + 4) as usize;
            match u16_at(font, table) {
                4 => {
                    let size = u16_at(font, table + 6);
                    for segment in (0..size).step_by(2) {
                        let end = table + 14 + segment;
                        let start = end + size + 2;
                        let (first, last) = (u16_at(&out, start), u16_at(&out, end));
                        if (first..=last).contains(&(code as usize)) {
                            let (at, value) = if first < code as usize {
                                (end, code - 1)
                            } else {
                                (start, code + 1)
                            };
                            out[at..at + 2].copy_from_slice(&(value as u16).to_be_bytes());
                        }
                    }
                }
                12 => {
                    for group in 0..u32_at(font, table + 12) as usize {
                        let at = table + 16 + 12 * group;
                        let (first, last) = (u32_at(&out, at), u32_at(&out, at + 4));
                        if (first..=last).contains(&code) {
                            if first < code {
                                out[at + 4..at + 8].copy_from_slice(&(code - 1).to_be_bytes());
                            } else {
                                let glyph = u32_at(&out, at + 8) + 1;
                                out[at..at + 4].copy_from_slice(&(code + 1).to_be_bytes());
                                out[at + 8..at + 12].copy_from_slice(&glyph.to_be_bytes());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// .notdef（0 番の字形）だけを残し、ほかの字形の輪郭を空にしたフォントを作る。
    /// 字と字形の対応（cmap）は残るので、字形はあるのに何も描かれない。
    fn without_outlines(font: &[u8]) -> Vec<u8> {
        let mut out = font.to_vec();
        let u16_at = |at: usize| usize::from(u16::from_be_bytes([font[at], font[at + 1]]));
        let table = |tag: &[u8]| {
            let record = (0..u16_at(4))
                .map(|i| 12 + 16 * i)
                .find(|&at| &font[at..at + 4] == tag)
                .unwrap();
            let field = |at: usize| (u16_at(at) << 16) | u16_at(at + 2);
            (field(record + 8), field(record + 12))
        };
        // 字形の開始位置の表の 1 項目の長さは head の indexToLocFormat で決まる。
        let width = if u16_at(table(b"head").0 + 50) == 0 {
            2
        } else {
            4
        };
        let (glyph_offsets, length) = table(b"loca");
        // 2 番目以降の開始位置をすべて 1 番目に揃えると、その字形の長さが 0 になる。
        for entry in 2..length / width {
            out.copy_within(
                glyph_offsets + width..glyph_offsets + 2 * width,
                glyph_offsets + width * entry,
            );
        }
        out
    }

    /// `path` に、正常なフォントを `len` バイトまで 0 で伸ばしたファイルを作る。
    fn write_padded(path: &Path, len: u64) {
        std::fs::write(path, NOTO).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_len(len).unwrap();
    }

    #[test]
    fn unusable_fonts_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, data: &[u8]| std::fs::write(dir.path().join(file), data).unwrap();
        write("good", NOTO);
        write("empty", b"");
        write("garbage", &[0x5a; 4096]);
        write("header-only", &NOTO[..1000]);
        write("half", &NOTO[..NOTO.len() / 2]);
        // egui の欧文フォントは日本語の字形を持たない。
        write(
            "latin-only",
            egui::FontDefinitions::default().font_data["Ubuntu-Light"].bytes(),
        );
        for (file, removed, kept) in [("no-hiragana", 'あ', '漢'), ("no-kanji", '漢', 'あ')] {
            let data = without_char(NOTO, removed);
            let font = egui::FontData::from_owned(data.clone());
            assert!(
                has_glyphs(font.clone(), &[kept]),
                "{file}: {kept} まで消えた"
            );
            assert!(
                !has_glyphs(font, &[removed]),
                "{file}: {removed} が残っている"
            );
            write(file, &data);
        }
        write("no-outlines", &without_outlines(NOTO));
        // ディレクトリはファイルとして読めない。
        std::fs::create_dir(dir.path().join("unreadable")).unwrap();
        write_padded(&dir.path().join("too-large"), MAX_FONT_BYTES + 1);

        let bad = [
            ("missing", 0),
            ("unreadable", 0),
            ("too-large", 0),
            ("empty", 0),
            ("garbage", 0),
            ("header-only", 0),
            ("half", 0),
            // TTF には face が 1 つしかない。
            ("good", 1),
            ("latin-only", 0),
            ("no-hiragana", 0),
            ("no-kanji", 0),
            ("no-outlines", 0),
        ];
        for (file, index) in bad {
            let candidates = [candidate(file, index, false), candidate("good", 0, false)];
            let loaded = load(dir.path(), &candidates);
            assert_eq!(names(&loaded), ["good"], "{file} (face {index})");
            assert_eq!(loaded[0].1.index, 0, "{file} (face {index}) が登録された");
        }

        let all_bad: Vec<Candidate> = bad
            .iter()
            .map(|&(file, index)| candidate(file, index, false))
            .collect();
        assert!(load(dir.path(), &all_bad).is_empty());
    }

    #[test]
    fn a_font_of_exactly_the_size_limit_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        write_padded(&dir.path().join("limit"), MAX_FONT_BYTES);
        let loaded = load(dir.path(), &[candidate("limit", 0, false)]);
        assert_eq!(names(&loaded), ["limit"]);
    }
}
