use calamine::{Data, Reader, Xls, XlsError, XlsOptions};
use regex::Regex;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use super::date_text::{cell_texts, first_match};
use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::result::{ItemType, MatchResult};

/// セルを照合用のテキストの候補にする。照合対象外のセルは `None`。
///
/// 数値は xlsx（`xlsx_xml.rs` のセル値確定）と同じく格納値で照合する。`f64` の `Display` は
/// 最短の往復表記なので `1001.0` は `"1001"` になる。
/// 日付・時刻の書式のセル（calamine の `Data::DateTime`。経過時間を除く）は、xlsx と同じ
/// 日付の書き方で照合する（`date_text::cell_texts`、DP-PARSER-14）。
fn cell_search_texts(cell: &Data, is_1904: bool) -> Option<Vec<String>> {
    let text = match cell {
        Data::String(s) => s.clone(),
        Data::Float(f) => f.to_string(),
        Data::Int(i) => i.to_string(),
        Data::DateTime(dt) => {
            let stored = dt.as_f64().to_string();
            let texts = cell_texts(&stored, dt.is_datetime(), is_1904);
            return Some(texts.into_iter().map(|t| t.into_owned()).collect());
        }
        _ => return None,
    };
    Some(vec![text])
}

/// ブック全体で配列にするセル数（空セルを含む、値と数式の合計）の上限。
///
/// calamine は開く時点で全シートを配列にするので、離れた位置にセルがある小さなファイルでも
/// メモリを大量に使う。calamine の既定（1 億）より下げる。値だけのシートなら、最大サイズの
/// .xls のシート（65536 行 × 256 列）2 枚分は通る。数式のある範囲は、値とは別に数える。
const MAX_XLS_CELLS: usize = 40_000_000;

fn open_xls(file_path: &Path) -> Result<Xls<BufReader<File>>, XlsError> {
    let reader = BufReader::new(File::open(file_path)?);
    let mut options = XlsOptions::default();
    options.max_cells = MAX_XLS_CELLS;
    Xls::new_with_options(reader, options)
}

/// .xls ファイルを検索する（セル値・シート名のみ、図形/コメント非対応）
pub fn search_xls_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_xls_file_with_warnings(file_path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_xls_file`] と同じ検索に加え、結果を省いたときの警告を返す。
pub fn search_xls_file_with_warnings(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_xls_with_limit(file_path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_xls_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように
/// 引数で受ける。
fn search_xls_with_limit(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut hits = HitList::new(file_path, limit);

    let mut wb = open_xls(file_path).map_err(|e| format!("XLSを開けませんでした: {}", e))?;

    let is_1904 = wb.has_1904_epoch();

    for sheet_name in wb.sheet_names().to_vec() {
        // 満杯の後は警告を出すものが残らないので、以降のシートは読まない
        if hits.is_full() {
            break;
        }
        let range = match wb.worksheet_range(&sheet_name) {
            Ok(r) => r,
            Err(_) => continue,
        };

        // シート名検索
        if let Some(h) = hits.highlight(&sheet_name, pattern, criteria.ignore_width()) {
            hits.push(
                sheet_name.as_str(),
                "(シート名)",
                ItemType::SheetName,
                h,
                sheet_name.as_str(),
            );
        }

        push_matching_cells(
            &range,
            is_1904,
            criteria.ignore_width(),
            pattern,
            &sheet_name,
            &mut hits,
        );
    }

    Ok(hits.into_results(Vec::new()))
}

/// シートの範囲を走査し、ヒットしたセルを 1 件ずつ `hits` に加える。
///
/// calamine の `Range` は、使われている最小の行・列（`start()`）から始まる。行・列の添字に
/// その始点を足さないと、最初のデータが B3 にあるシートの B3 が「A1」と表示される。
fn push_matching_cells(
    range: &calamine::Range<Data>,
    is_1904: bool,
    ignore_width: bool,
    pattern: &Regex,
    sheet_name: &str,
    hits: &mut HitList,
) {
    let Some((start_row, start_col)) = range.start() else {
        return; // 空のシート
    };
    for (row_idx, row) in range.rows().enumerate() {
        for (col_idx, cell) in row.iter().enumerate() {
            if hits.is_full() {
                return;
            }
            let Some(texts) = cell_search_texts(cell, is_1904) else {
                continue;
            };
            if texts.iter().all(|t| t.is_empty()) {
                continue;
            }
            if let Some((h, text)) = first_match(texts, pattern, ignore_width) {
                let col_letter = col_num_to_letter(start_col as usize + col_idx);
                let row_number = start_row as usize + row_idx + 1;
                hits.push(
                    sheet_name,
                    format!("{}{}", col_letter, row_number),
                    ItemType::Cell,
                    h,
                    text,
                );
            }
        }
    }
}

/// [`push_matching_cells`] の結果を（位置, ハイライト付きテキスト, 全文）で受け取る
/// （ユニットテスト用）
#[cfg(test)]
fn matching_cells(
    range: &calamine::Range<Data>,
    is_1904: bool,
    ignore_width: bool,
    pattern: &Regex,
) -> Vec<(String, String, String)> {
    let mut hits = HitList::new(Path::new(""), MAX_HIT_BYTES);
    push_matching_cells(range, is_1904, ignore_width, pattern, "", &mut hits);
    hits.into_results(Vec::new())
        .0
        .into_iter()
        .map(|r| (r.location, r.highlighted, r.full_value))
        .collect()
}

/// 列インデックス（0始まり）を Excel 列文字に変換する
pub(super) fn col_num_to_letter(col: usize) -> String {
    let mut result = String::new();
    let mut n = col;
    loop {
        result.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    result
}

pub(crate) struct ExcelXlsParser;

impl crate::parser_registry::FileSearcher for ExcelXlsParser {
    fn extensions(&self) -> &[&'static str] {
        &["xls"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Excel
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_xls_file_with_warnings(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::criteria::SearchCriteria;
    use crate::matcher::build_pattern;
    use crate::result::ItemType;
    use std::path::Path;

    /// 数値は xlsx と同じく格納値で、日付は xlsx と同じ日付の書き方（`date_text::date_texts`）で照合する。
    ///
    /// xlsx の `<v>` は Excel が最短の往復表記で書くため、整数値の Float に `.0` を付けない。
    /// 形式によって同じセルがヒットしたりしなかったりしてはならない（DP-PARSER-14）。
    #[test]
    fn numeric_cells_use_stored_value_and_date_cells_use_date_texts_like_xlsx() {
        use calamine::{ExcelDateTime, ExcelDateTimeType};
        let date = ExcelDateTime::new(46113.0, ExcelDateTimeType::DateTime, false);
        let elapsed = ExcelDateTime::new(1.5, ExcelDateTimeType::TimeDelta, false);
        let s = |v: &[&str]| Some(v.iter().map(|t| t.to_string()).collect::<Vec<_>>());
        let cases = [
            (Data::String("部品A".into()), s(&["部品A"])),
            (Data::Float(1001.0), s(&["1001"])),
            (Data::Float(0.5), s(&["0.5"])),
            (Data::Int(7), s(&["7"])),
            (
                Data::DateTime(date),
                s(&["2026/4/1", "2026/04/01", "2026年4月1日"]),
            ),
            // 経過時間（`[h]:mm:ss`）は日付ではないので格納値のまま
            (Data::DateTime(elapsed), s(&["1.5"])),
            (Data::Bool(true), None),
            (Data::Empty, None),
        ];
        for (cell, want) in cases {
            assert_eq!(cell_search_texts(&cell, false), want, "{cell:?}");
        }
    }

    #[test]
    fn date_cells_of_a_1904_workbook_use_the_1904_epoch() {
        use calamine::{ExcelDateTime, ExcelDateTimeType};
        let date = ExcelDateTime::new(46113.0, ExcelDateTimeType::DateTime, true);
        // 1904 年基準の 46113 は 1900 年基準より 1462 日後
        assert_eq!(
            cell_search_texts(&Data::DateTime(date), true).map(|t| t[0].clone()),
            Some("2030/4/2".to_string())
        );
    }

    #[test]
    fn search_xls_file_finds_cell_text() {
        // fixture は .gitignore の例外指定で git 管理されているため常に存在する前提。
        // 存在チェックで早期 return すると、fixture 欠落時にもテストが緑のまま
        // 通ってしまい検証が機能しない（2026-09-09 の監査で発覚し撤去）。
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test_sample.xls");
        let criteria = SearchCriteria {
            search_timeout_secs: 10,
            ..Default::default()
        };
        let pattern = build_pattern("target_cell", false, false, false).unwrap();
        let results = super::search_xls_file(&fixture, &criteria, &pattern).unwrap();
        assert!(!results.is_empty(), "target_cell が見つかるはず");
        assert!(results.iter().any(|r| r.item_type == ItemType::Cell));
        assert!(results.iter().any(|r| r.full_value == "target_cell"));
    }

    #[test]
    fn search_xls_file_sheet_name_matched() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test_sample.xls");
        let criteria = SearchCriteria {
            search_timeout_secs: 10,
            ..Default::default()
        };
        let pattern = build_pattern("TestSheet", false, false, false).unwrap();
        let results = super::search_xls_file(&fixture, &criteria, &pattern).unwrap();
        assert!(results.iter().any(|r| r.item_type == ItemType::SheetName));
    }

    #[test]
    fn search_xls_file_returns_error_on_invalid_file() {
        let criteria = SearchCriteria {
            ..Default::default()
        };
        let pattern = build_pattern("x", false, false, false).unwrap();
        let result =
            super::search_xls_file(Path::new("/nonexistent/file.xls"), &criteria, &pattern);
        assert!(result.is_err());
    }

    /// RUSTSEC-2026-0436: ディレクトリのセクタがファイル末尾で途切れた .xls を開いても、
    /// パニックせずエラーを返す（calamine 0.37 は短い断片を固定位置で読んでパニックした）。
    #[test]
    fn search_xls_file_returns_error_on_truncated_directory_sector() {
        const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
        const FATSECT: u32 = 0xFFFF_FFFD;
        const FREESECT: u32 = 0xFFFF_FFFF;

        // ヘッダー（512 バイト）。セクタ 0 が FAT、セクタ 1 がディレクトリ。
        let mut bytes = vec![0u8; 512];
        bytes[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        bytes[26..28].copy_from_slice(&3u16.to_le_bytes()); // メジャーバージョン
        bytes[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes()); // バイト順
        bytes[30..32].copy_from_slice(&9u16.to_le_bytes()); // セクタ 512 バイト
        bytes[32..34].copy_from_slice(&6u16.to_le_bytes()); // ミニセクタ 64 バイト
        bytes[44..48].copy_from_slice(&1u32.to_le_bytes()); // FAT のセクタ数
        bytes[48..52].copy_from_slice(&1u32.to_le_bytes()); // ディレクトリの開始セクタ
        bytes[56..60].copy_from_slice(&4096u32.to_le_bytes()); // ミニストリームの上限（規定値）
        bytes[60..64].copy_from_slice(&ENDOFCHAIN.to_le_bytes()); // ミニ FAT なし
        bytes[68..72].copy_from_slice(&ENDOFCHAIN.to_le_bytes()); // DIFAT の続きなし
        bytes[76..80].copy_from_slice(&0u32.to_le_bytes()); // DIFAT[0] = FAT はセクタ 0
        for slot in bytes[80..512].chunks_mut(4) {
            slot.copy_from_slice(&FREESECT.to_le_bytes());
        }
        // セクタ 0: FAT
        for entry in [FATSECT, ENDOFCHAIN] {
            bytes.extend_from_slice(&entry.to_le_bytes());
        }
        for _ in 2..128 {
            bytes.extend_from_slice(&FREESECT.to_le_bytes());
        }
        // セクタ 1: ディレクトリ。1 エントリ（128 バイト）に満たず途切れている。
        bytes.extend_from_slice(&[0u8; 100]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("truncated.xls");
        std::fs::write(&path, bytes).unwrap();

        let criteria = SearchCriteria {
            ..Default::default()
        };
        let pattern = build_pattern("x", false, false, false).unwrap();
        // エラーの種類まで見る（ヘッダーの組み立てを誤って手前の検証で弾かれても通らないように）。
        // ただしこの文言は std の UnexpectedEof に共通なので、どこで読み切れなかったかまでは
        // 区別しない。このフィクスチャで短いのはディレクトリ（100 バイト）だけにしてある。
        let err = super::search_xls_file(&path, &criteria, &pattern)
            .expect_err("途切れたディレクトリはエラーになる");
        assert!(
            err.contains("failed to fill whole buffer"),
            "想定外のエラー: {err}"
        );
    }

    /// CFB のヘッダー（512 バイト）。セクタは 512 バイトで、FAT は 1 セクタ。
    fn cfb_header(dir_start: u32, difat_start: u32, first_fat: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 512];
        bytes[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        bytes[26..28].copy_from_slice(&3u16.to_le_bytes()); // メジャーバージョン
        bytes[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes()); // バイト順
        bytes[30..32].copy_from_slice(&9u16.to_le_bytes()); // セクタ 512 バイト
        bytes[32..34].copy_from_slice(&6u16.to_le_bytes()); // ミニセクタ 64 バイト
        bytes[44..48].copy_from_slice(&1u32.to_le_bytes()); // FAT のセクタ数
        bytes[48..52].copy_from_slice(&dir_start.to_le_bytes());
        bytes[56..60].copy_from_slice(&4096u32.to_le_bytes()); // ミニストリームの上限（規定値）
        bytes[60..64].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes()); // ミニ FAT なし
        bytes[68..72].copy_from_slice(&difat_start.to_le_bytes());
        for slot in bytes[76..512].chunks_mut(4) {
            slot.copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // 未使用
        }
        bytes[76..80].copy_from_slice(&first_fat.to_le_bytes());
        bytes
    }

    /// BIFF のレコード（種類 2 バイト・長さ 2 バイト・本体）。
    fn biff_record(record_type: u16, data: &[u8]) -> Vec<u8> {
        let mut record = record_type.to_le_bytes().to_vec();
        record.extend_from_slice(&u16::try_from(data.len()).unwrap().to_le_bytes());
        record.extend_from_slice(data);
        record
    }

    /// コードページ 932 の BIFF5 ブック。シート名と A1 の LABEL の両方を `text` にする。
    /// `extra_cells`（行・列）にも、同じ `text` の LABEL を置く。
    fn biff5_cp932_stream(text: &[u8], extra_cells: &[(u16, u16)]) -> Vec<u8> {
        const CODEPAGE_932: u16 = 932;
        let boundsheet = |sheet_pos: u32| {
            let mut data = sheet_pos.to_le_bytes().to_vec();
            data.extend_from_slice(&[0, 0, u8::try_from(text.len()).unwrap()]);
            data.extend_from_slice(text);
            biff_record(0x0085, &data)
        };
        let eof = biff_record(0x000A, &[]);

        let mut stream = biff_record(0x0809, &[0, 5, 5, 0, 0, 0, 0, 0]); // BOF: ブック全体
        stream.extend(biff_record(0x0042, &CODEPAGE_932.to_le_bytes()));
        // 4096 バイト未満のストリームはミニストリームに置く決まりで、このファイルには
        // ミニ FAT が無い。通常のセクタから読ませるため、未知のレコードで長さを稼ぐ。
        stream.extend(biff_record(0x7777, &[0u8; 4200]));
        // BOUNDSHEET はシートの BOF の位置を持つので、自分の長さを含めて計算する。
        let sheet_pos = stream.len() + boundsheet(0).len() + eof.len();
        stream.extend(boundsheet(u32::try_from(sheet_pos).unwrap()));
        stream.extend_from_slice(&eof);

        stream.extend(biff_record(0x0809, &[0, 5, 0x10, 0, 0, 0, 0, 0])); // BOF: シート
        let mut label = vec![0u8; 6]; // 行 0・列 0・書式 0
        label.extend_from_slice(&u16::try_from(text.len()).unwrap().to_le_bytes());
        label.extend_from_slice(text);
        stream.extend(biff_record(0x0204, &label));
        for &(row, col) in extra_cells {
            label[..2].copy_from_slice(&row.to_le_bytes());
            label[2..4].copy_from_slice(&col.to_le_bytes());
            stream.extend(biff_record(0x0204, &label));
        }
        stream.extend_from_slice(&eof);
        stream
    }

    /// `stream` を 1 本だけ持つ CFB ファイル。
    /// セクタ 0 が FAT、セクタ 1 がディレクトリ、セクタ 2 以降がストリーム。
    fn cfb_with_one_stream(stream_name: &str, stream: &[u8]) -> Vec<u8> {
        const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
        const FATSECT: u32 = 0xFFFF_FFFD;
        const FREESECT: u32 = 0xFFFF_FFFF;

        const NOSTREAM: u32 = 0xFFFF_FFFF;
        const ROOT_STORAGE: u8 = 5;
        const STREAM: u8 = 2;

        // calamine 0.39 が使う cfb クレートは、エントリの種別と兄弟・子のリンクも検証する。
        // ルートの子が唯一のストリーム（エントリ 1）で、兄弟は無い。
        let directory_entry = |name: &str, object_type: u8, child: u32, start: u32, len: u32| {
            let mut entry = vec![0u8; 128];
            let mut utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            utf16.extend_from_slice(&[0, 0]); // 終端の NUL も名前の長さに含める
            entry[..utf16.len()].copy_from_slice(&utf16);
            entry[64..66].copy_from_slice(&u16::try_from(utf16.len()).unwrap().to_le_bytes());
            entry[66] = object_type;
            entry[67] = 1; // 黒
            entry[68..72].copy_from_slice(&NOSTREAM.to_le_bytes()); // 左の兄弟
            entry[72..76].copy_from_slice(&NOSTREAM.to_le_bytes()); // 右の兄弟
            entry[76..80].copy_from_slice(&child.to_le_bytes());
            entry[116..120].copy_from_slice(&start.to_le_bytes());
            entry[120..124].copy_from_slice(&len.to_le_bytes());
            entry
        };

        let stream_sectors = u32::try_from(stream.len().div_ceil(512)).unwrap();
        assert!(stream_sectors + 2 <= 128, "FAT が 1 セクタに収まらない");
        let mut bytes = cfb_header(1, ENDOFCHAIN, 0);
        // セクタ 0: FAT
        let mut fat = vec![FATSECT, ENDOFCHAIN];
        fat.extend((1..stream_sectors).map(|i| i + 2)); // セクタ 2 → 3 → … の鎖
        fat.push(ENDOFCHAIN);
        fat.resize(128, FREESECT);
        bytes.extend(fat.iter().flat_map(|entry| entry.to_le_bytes()));
        // セクタ 1: ディレクトリ
        bytes.extend(directory_entry(
            "Root Entry",
            ROOT_STORAGE,
            1,
            ENDOFCHAIN,
            0,
        ));
        bytes.extend(directory_entry(
            stream_name,
            STREAM,
            NOSTREAM,
            2,
            u32::try_from(stream.len()).unwrap(),
        ));
        bytes.resize(1536, 0);
        // セクタ 2 以降: ストリーム
        bytes.extend_from_slice(stream);
        bytes.resize(1536 + stream_sectors as usize * 512, 0);
        bytes
    }

    /// BIFF5 の文字列は、マルチバイトのコードページでも正しく復号されてヒットする。
    /// calamine 0.37 はバイトの間に NUL を挟んで復号するので、`日本abc` はヒットしなかった。
    /// セルは NUL が入ったままになり、シート名は NUL が除かれても 2 バイト文字が壊れる。
    #[test]
    fn search_xls_file_finds_cp932_sheet_name_and_cell_in_biff5_workbook() {
        // cp932 の「日本abc」
        const TEXT: &[u8] = &[0x93, 0xFA, 0x96, 0x7B, b'a', b'b', b'c'];
        let bytes = cfb_with_one_stream("Book", &biff5_cp932_stream(TEXT, &[]));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("biff5_cp932.xls");
        std::fs::write(&path, bytes).unwrap();

        let criteria = SearchCriteria {
            ..Default::default()
        };
        let pattern = build_pattern("日本abc", false, false, false).unwrap();
        let results = super::search_xls_file(&path, &criteria, &pattern).unwrap();

        let found: Vec<_> = results
            .iter()
            .map(|r| {
                (
                    r.item_type.clone(),
                    r.sheet_or_section.as_str(),
                    r.location.as_str(),
                    r.full_value.as_str(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (ItemType::SheetName, "日本abc", "(シート名)", "日本abc"),
                (ItemType::Cell, "日本abc", "A1", "日本abc"),
            ]
        );
    }

    /// 離れた位置のセルで配列が上限を超える .xls は、配列を確保する前にエラーにする。
    /// A1 と (65536 行, 701 列) で約 4,594 万セル。calamine の既定（1 億セル）では開けてしまう。
    #[test]
    fn search_xls_file_returns_error_when_cells_exceed_the_limit() {
        let stream = biff5_cp932_stream(b"abc", &[(65535, 700)]);
        let bytes = cfb_with_one_stream("Book", &stream);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("too_many_cells.xls");
        std::fs::write(&path, bytes).unwrap();

        let criteria = SearchCriteria {
            ..Default::default()
        };
        let pattern = build_pattern("abc", false, false, false).unwrap();
        let err = super::search_xls_file(&path, &criteria, &pattern)
            .expect_err("上限を超えるブックはエラーになる");
        assert!(err.contains("40000000"), "想定外のエラー: {err}");
    }

    /// RUSTSEC-2026-0436: DIFAT の鎖が循環する .xls を開いても、すぐにエラーを返す。
    ///
    /// calamine 0.37 は鎖を際限なくたどってメモリを確保し続けるので、このテストを 0.37 で
    /// 実行してはならない（失敗では済まず、マシンのメモリを使い尽くす）。
    #[test]
    fn search_xls_file_returns_error_on_cyclic_difat_chain() {
        // セクタ 0 が DIFAT の続きで、その末尾の「次のセクタ」が自分自身を指している。
        // ヘッダーの DIFAT に FAT は無く（FREESECT）、ディレクトリまでは進めない。
        let mut bytes = cfb_header(1, 0, 0xFFFF_FFFF);
        bytes.extend_from_slice(&[0xFFu8; 508]);
        bytes.extend_from_slice(&0u32.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cyclic_difat.xls");
        std::fs::write(&path, bytes).unwrap();

        let criteria = SearchCriteria {
            ..Default::default()
        };
        let pattern = build_pattern("x", false, false, false).unwrap();
        let err = super::search_xls_file(&path, &criteria, &pattern)
            .expect_err("循環する DIFAT はエラーになる");
        // 範囲外の読み取りや鎖の長さの上限ではなく、循環そのものとして検出される。
        assert!(
            err.contains("DIFAT chain includes duplicate sector index 0"),
            "想定外のエラー: {err}"
        );
    }

    /// 最初のデータが B3 にあるシートでは、`Range` の始点が (行 2, 列 1) になる。
    /// 位置は添字ではなく、始点を足した絶対位置（B3）で出す。
    #[test]
    fn matching_cells_reports_positions_from_the_range_start() {
        let mut range = calamine::Range::new((2, 1), (4, 3));
        range.set_value((2, 1), Data::String("target".into()));
        range.set_value((3, 3), Data::String("target".into()));
        range.set_value((4, 2), Data::String("other".into()));
        let pattern = build_pattern("target", false, false, false).unwrap();

        let found = matching_cells(&range, false, false, &pattern);
        let locations: Vec<_> = found.iter().map(|(loc, _, _)| loc.as_str()).collect();
        assert_eq!(locations, ["B3", "D4"]);
        assert_eq!(found[0].2, "target");
    }

    /// 始点が A1 のシートは、これまでどおり添字と位置が一致する。
    #[test]
    fn matching_cells_reports_a1_for_a_range_starting_at_the_origin() {
        let mut range = calamine::Range::new((0, 0), (1, 1));
        range.set_value((1, 1), Data::String("target".into()));
        let pattern = build_pattern("target", false, false, false).unwrap();

        let found = matching_cells(&range, false, false, &pattern);
        let locations: Vec<_> = found.iter().map(|(loc, _, _)| loc.as_str()).collect();
        assert_eq!(locations, ["B2"]);
    }

    /// セルのないシート（`start()` が `None`）は、何も返さない。
    #[test]
    fn matching_cells_returns_nothing_for_an_empty_range() {
        let range: calamine::Range<Data> = calamine::Range::empty();
        assert_eq!(range.start(), None);
        let pattern = build_pattern("target", false, false, false).unwrap();
        assert!(matching_cells(&range, false, false, &pattern).is_empty());
    }

    #[test]
    fn col_num_to_letter_single() {
        assert_eq!(col_num_to_letter(0), "A");
        assert_eq!(col_num_to_letter(1), "B");
        assert_eq!(col_num_to_letter(25), "Z");
    }

    #[test]
    fn col_num_to_letter_double() {
        assert_eq!(col_num_to_letter(26), "AA");
        assert_eq!(col_num_to_letter(27), "AB");
        assert_eq!(col_num_to_letter(51), "AZ");
    }

    #[test]
    fn col_num_to_letter_triple() {
        // 702 = "AAA"
        assert_eq!(col_num_to_letter(702), "AAA");
    }

    #[test]
    fn col_num_to_letter_boundary() {
        // BA = 52
        assert_eq!(col_num_to_letter(52), "BA");
    }
}

/// 1 ファイルのヒットの合計の上限（`hits.rs`）で、結果が途中で止まること。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    #[test]
    fn registered_parser_returns_hits_without_warning_below_the_limit() {
        use crate::parser_registry::FileSearcher as _;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test_sample.xls");
        let pattern = Regex::new(".").unwrap();
        let (results, warnings) = ExcelXlsParser
            .search_with_warnings(&path, &SearchCriteria::default(), &pattern)
            .unwrap();
        assert_eq!(results[0].item_type, ItemType::SheetName);
        assert!(results.iter().any(|r| r.item_type == ItemType::Cell));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn hits_over_the_limit_are_omitted_with_one_warning() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test_sample.xls");
        // すべての文字に一致させて、シート名とセルの両方をヒットにする
        let pattern = Regex::new(".").unwrap();
        for kept in [1, 2] {
            assert_cut_after(kept, |limit| {
                search_xls_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
            });
        }
    }
}
