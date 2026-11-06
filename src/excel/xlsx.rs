use regex::Regex;
use std::path::Path;
use zip::ZipArchive;

use super::date_text::{cell_texts, first_match};
use super::xlsx_xml::{
    HfSection, extract_drawing_texts, extract_hf_text, parse_cell_formulas, parse_comments_xml,
    parse_conditional_formats, parse_data_validations, parse_date_xf_indices, parse_date1904,
    parse_defined_names, parse_shared_strings, parse_sheet_cells_with_dates, parse_slicer_names,
    parse_strike_xf_indices, parse_table_name, parse_workbook_sheets, split_hf_sections,
};
use crate::criteria::SearchCriteria;
use crate::matcher::{MATCH_CONTEXT_CHARS, highlight_match};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{collect_attr_values, extract_chart_texts};
use crate::zip_util::{
    PartFailures, make_rels_path, normalize_zip_path, parse_rels, read_doc_props,
    read_zip_entry_result,
};

/// ブックの rels。シートの Target はこのパートを基準に解決する
const WORKBOOK_RELS_PATH: &str = "xl/_rels/workbook.xml.rels";

const HF_KINDS: [&str; 2] = ["ヘッダー", "フッター"];
const HF_PAGES: [&str; 3] = ["", "偶数ページ・", "最初のページ・"];
const HF_SECTIONS: [HfSection; 3] = [HfSection::Left, HfSection::Center, HfSection::Right];

/// ヘッダー/フッターの場所の表示名（例: `ヘッダー(左)`、`フッター(偶数ページ・中央)`）。
/// `kind` は `HF_KINDS`、`page` は `HF_PAGES` の添字。
fn hf_location_label(kind: usize, page: usize, section: HfSection) -> String {
    let section = match section {
        HfSection::Left => "左",
        HfSection::Center => "中央",
        HfSection::Right => "右",
    };
    format!("{}({}{section})", HF_KINDS[kind], HF_PAGES[page])
}

/// xlsx のヘッダー/フッターの場所の表示名を、ページ上の並び順の番号にする
/// （ヘッダー → フッター、通常 → 偶数 → 最初のページ、左 → 中央 → 右）。
/// 表示名は文字列順だと 中 < 右 < 左 などに並ぶため、結果テーブルの並べ替えで使う
/// （`app_logic.rs::key_part`、`ARCHITECTURE.md` DP-XLSX-5）。該当しない文字列は `None`。
pub fn hf_location_rank(location: &str) -> Option<usize> {
    let mut rank = 0;
    for kind in 0..HF_KINDS.len() {
        for page in 0..HF_PAGES.len() {
            for section in HF_SECTIONS {
                if hf_location_label(kind, page, section) == location {
                    return Some(rank);
                }
                rank += 1;
            }
        }
    }
    None
}

/// .xlsx / .xlsm / .xltx / .xltm ファイルを検索する
pub fn search_xlsx_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_xlsx_file_with_warnings(file_path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_xlsx_file`] と同じ検索に加え、読めなかったパートの警告を返す
/// （[`PartFailures`]。`ARCHITECTURE.md` DP-PARSER-16）。
pub fn search_xlsx_file_with_warnings(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut failures = PartFailures::default();
    let mut results = Vec::new();
    let fname = file_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let fp = file_path.to_string_lossy().into_owned();

    let add = |results: &mut Vec<MatchResult>,
               sheet: &str,
               loc: String,
               item_type: ItemType,
               h: String,
               val: String| {
        results.push(MatchResult {
            file_path: fp.clone(),
            file_name: fname.clone(),
            sheet_or_section: sheet.to_string(),
            location: loc,
            item_type,
            highlighted: h,
            full_value: val,
            matched_terms: Vec::new(),
        });
    };

    let file =
        std::fs::File::open(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
    let mut zf = ZipArchive::new(file).map_err(|e| format!("ZIP展開失敗: {}", e))?;

    // --- ドキュメントプロパティ ---
    for (field, value) in read_doc_props(&mut zf, &mut failures) {
        if let Some(h) = highlight_match(
            &value,
            pattern,
            criteria.ignore_width(),
            MATCH_CONTEXT_CHARS,
        ) {
            add(
                &mut results,
                "ドキュメントプロパティ",
                field,
                ItemType::Property,
                h,
                value,
            );
        }
    }

    // --- セルスタイル取り消し線インデックス（Phase B）---
    // styles.xml は全セルの解釈を決めるので、読み取り失敗はファイル全体の Err にする
    // （取り消し線や日付の判定が効かないまま、誤ったヒットと取りこぼしを出さない）
    let strike_xf_indices = if criteria.skip_strikethrough {
        read_zip_entry_result(&mut zf, "xl/styles.xml")?
            .map(|s| parse_strike_xf_indices(&s))
            .unwrap_or_default()
    } else {
        std::collections::HashSet::new()
    };

    // --- 共有文字列テーブル ---
    // 不在（Ok(None)）はファイルなし（文字列セルなし xlsx では正常）なので空で続行。
    // 存在したうえでの読み取りエラー・S-2 の上限超過は検索ヒット漏れを招くため
    // Err として返す。この使い分けのために ZIP を直接開くと S-2 の実読み取り量
    // 制限を自前で持つことになるので、read_zip_entry_result 側に寄せている。
    let shared_strings: Vec<String> = match read_zip_entry_result(&mut zf, "xl/sharedStrings.xml")?
    {
        None => Vec::new(),
        Some(s) => parse_shared_strings(&s, criteria.skip_strikethrough),
    };

    // --- シート一覧 ---
    // シート一覧がないと何も探せないので、読み取り失敗はファイル全体の Err にする
    let workbook_xml = match read_zip_entry_result(&mut zf, "xl/workbook.xml")? {
        Some(s) => s,
        None => {
            return Err(
                "xl/workbook.xml が見つかりません（ファイルが破損している可能性）".to_string(),
            );
        }
    };
    let sheets = parse_workbook_sheets(&workbook_xml);

    // --- 名前付き範囲（include_formulas=true のとき）---
    if criteria.include_formulas {
        for (refers_to, name, local_sheet_id) in parse_defined_names(&workbook_xml) {
            if let Some(h) =
                highlight_match(&name, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
            {
                let sheet_label = local_sheet_id
                    .and_then(|id| sheets.get(id as usize))
                    .map(|(sn, _, _)| sn.as_str())
                    .unwrap_or("(ブック全体)");
                add(
                    &mut results,
                    sheet_label,
                    refers_to,
                    ItemType::NamedRange,
                    h,
                    name,
                );
            }
        }
    }

    // --- 日付の判定（DP-PARSER-14）---
    // 取り消し線の集合と違い、オプションに関係なく常に読む
    let is_1904 = parse_date1904(&workbook_xml);
    let date_xf_indices = read_zip_entry_result(&mut zf, "xl/styles.xml")?
        .map(|s| parse_date_xf_indices(&s))
        .unwrap_or_default();

    // --- workbook rels ---
    // シート本体への参照なので、読み取り失敗はファイル全体の Err にする
    let wb_rels = read_zip_entry_result(&mut zf, WORKBOOK_RELS_PATH)?
        .map(|s| parse_rels(&s))
        .unwrap_or_default();

    // --- 各シートを処理 ---
    for (sheet_name, rid, state) in &sheets {
        let is_hidden = state == "hidden" || state == "veryHidden";
        if is_hidden && criteria.exclude_hidden {
            continue;
        }

        // シート名検索
        if let Some(h) = highlight_match(
            sheet_name,
            pattern,
            criteria.ignore_width(),
            MATCH_CONTEXT_CHARS,
        ) {
            add(
                &mut results,
                sheet_name,
                "(シート名)".to_string(),
                ItemType::SheetName,
                h,
                sheet_name.clone(),
            );
        }

        // シートの中身に辿り着けないときは、ヒットが漏れるので通知する（DP-PARSER-16）
        let Some(sheet_target) = wb_rels.get(rid) else {
            failures.record(
                sheet_name,
                format!("シート「{sheet_name}」の参照先がありません"),
            );
            continue;
        };
        // Target は相対パス（"worksheets/sheet1.xml"）のほか、絶対パスのこともある
        // （"/xl/worksheets/sheet1.xml"。openpyxl が書く形式）
        let sheet_path = normalize_zip_path(WORKBOOK_RELS_PATH, sheet_target);
        // S-5: 期待ディレクトリ外へのパスは拒否
        if !sheet_path.starts_with("xl/") {
            failures.record(
                sheet_name,
                format!("シート「{sheet_name}」の参照先が xl/ の外にあります"),
            );
            continue;
        }

        let sheet_xml = match read_zip_entry_result(&mut zf, &sheet_path) {
            Ok(Some(s)) => s,
            Ok(None) => {
                failures.record(
                    sheet_name,
                    format!("シート「{sheet_name}」の参照先 {sheet_path} がありません"),
                );
                continue;
            }
            Err(reason) => {
                failures.record(&sheet_path, reason);
                continue;
            }
        };

        // セル値（日付・時刻の書式を持つ数値セルは日付の書き方で照合する。DP-PARSER-14）
        let cells = parse_sheet_cells_with_dates(
            &sheet_xml,
            &shared_strings,
            criteria.exclude_hidden,
            &strike_xf_indices,
            criteria.skip_strikethrough,
            &date_xf_indices,
        );
        for cell in cells {
            let texts = cell_texts(&cell.text, cell.is_date, is_1904);
            if let Some((h, text)) = first_match(texts, pattern, criteria.ignore_width()) {
                add(
                    &mut results,
                    sheet_name,
                    cell.cell_ref,
                    ItemType::Cell,
                    h,
                    text,
                );
            }
        }

        // 数式・条件付き書式（include_formulas=true のとき）
        if criteria.include_formulas {
            // セル数式
            for (cell_ref, formula) in
                parse_cell_formulas(&sheet_xml, criteria.exclude_hidden, &strike_xf_indices)
            {
                if let Some(h) = highlight_match(
                    &formula,
                    pattern,
                    criteria.ignore_width(),
                    MATCH_CONTEXT_CHARS,
                ) {
                    add(
                        &mut results,
                        sheet_name,
                        cell_ref,
                        ItemType::Formula,
                        h,
                        formula,
                    );
                }
            }

            // 条件付き書式
            for (sqref, formula) in parse_conditional_formats(&sheet_xml) {
                if let Some(h) = highlight_match(
                    &formula,
                    pattern,
                    criteria.ignore_width(),
                    MATCH_CONTEXT_CHARS,
                ) {
                    add(
                        &mut results,
                        sheet_name,
                        sqref,
                        ItemType::ConditionalFormat,
                        h,
                        formula,
                    );
                }
            }

            // 入力規則
            for (sqref, formula) in parse_data_validations(&sheet_xml) {
                if let Some(h) = highlight_match(
                    &formula,
                    pattern,
                    criteria.ignore_width(),
                    MATCH_CONTEXT_CHARS,
                ) {
                    add(
                        &mut results,
                        sheet_name,
                        sqref,
                        ItemType::DataValidation,
                        h,
                        formula,
                    );
                }
            }
        }

        // ヘッダー / フッター（書式コードを除き、左・中央・右の区画ごとに照合する）
        for (kind, page, tag) in [
            (0, 0, "oddHeader"),
            (1, 0, "oddFooter"),
            (0, 1, "evenHeader"),
            (1, 1, "evenFooter"),
            (0, 2, "firstHeader"),
            (1, 2, "firstFooter"),
        ] {
            let Some(raw) = extract_hf_text(&sheet_xml, tag) else {
                continue;
            };
            for (section, text) in split_hf_sections(&raw) {
                let Some(h) =
                    highlight_match(&text, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
                else {
                    continue;
                };
                add(
                    &mut results,
                    sheet_name,
                    hf_location_label(kind, page, section),
                    ItemType::HeaderFooter,
                    h,
                    text,
                );
            }
        }

        // コメントファイルは sheet rels から辿る
        let sheet_rels_path = make_rels_path(&sheet_path);

        if let Some(rels_xml) = failures.read(&mut zf, &sheet_rels_path) {
            let rels = parse_rels(&rels_xml);
            for target in rels.values() {
                // Target は部分一致で見るので、`chart_logo.png` のような画像を拡張子で除く
                let target_lower = target.to_lowercase();
                if target_lower.ends_with(".xml") && target_lower.contains("comments") {
                    let abs_path = normalize_zip_path(&sheet_rels_path, target);
                    // S-5: 期待ディレクトリ外へのパスは拒否
                    if !abs_path.starts_with("xl/") {
                        continue;
                    }
                    if let Some(cmt_xml) = failures.read(&mut zf, &abs_path) {
                        for (cell_ref, text) in parse_comments_xml(&cmt_xml) {
                            if let Some(h) = highlight_match(
                                &text,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    sheet_name,
                                    cell_ref,
                                    ItemType::Comment,
                                    h,
                                    text,
                                );
                            }
                        }
                    }
                }
                if target_lower.ends_with(".xml") && target_lower.contains("drawing") {
                    let abs_path = normalize_zip_path(&sheet_rels_path, target);
                    // S-5: 期待ディレクトリ外へのパスは拒否
                    if !abs_path.starts_with("xl/") {
                        continue;
                    }
                    if let Some(drw_xml) = failures.read(&mut zf, &abs_path) {
                        for text in extract_drawing_texts(&drw_xml, criteria.skip_strikethrough) {
                            if let Some(h) = highlight_match(
                                &text,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    sheet_name,
                                    "図形".to_string(),
                                    ItemType::DrawingTextBox,
                                    h,
                                    text,
                                );
                            }
                        }
                        // 代替テキスト（cNvPr の descr 属性）
                        for descr in collect_attr_values(&drw_xml, &["cNvPr"], "descr") {
                            if let Some(h) = highlight_match(
                                &descr,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    sheet_name,
                                    "図形(代替テキスト)".to_string(),
                                    ItemType::AltText,
                                    h,
                                    descr,
                                );
                            }
                        }
                        // 図形名（cNvPr の name 属性）
                        for name in collect_attr_values(&drw_xml, &["cNvPr"], "name") {
                            if let Some(h) = highlight_match(
                                &name,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    sheet_name,
                                    "図形".to_string(),
                                    ItemType::ShapeName,
                                    h,
                                    name,
                                );
                            }
                        }
                    }
                    // drawing rels から chart を辿る
                    // abs_path 例: "xl/drawings/drawing1.xml"
                    // → rels: "xl/drawings/_rels/drawing1.xml.rels"
                    let drw_rels_path = make_rels_path(&abs_path);
                    if let Some(drw_rels_xml) = failures.read(&mut zf, &drw_rels_path) {
                        let drw_rels = parse_rels(&drw_rels_xml);
                        for chart_target in drw_rels.values() {
                            let chart_target_lower = chart_target.to_lowercase();
                            if chart_target_lower.ends_with(".xml")
                                && chart_target_lower.contains("chart")
                            {
                                let chart_path = normalize_zip_path(&drw_rels_path, chart_target);
                                if !chart_path.starts_with("xl/") {
                                    continue;
                                }
                                if let Some(chart_xml) = failures.read(&mut zf, &chart_path) {
                                    for text in extract_chart_texts(&chart_xml) {
                                        if let Some(h) = highlight_match(
                                            &text,
                                            pattern,
                                            criteria.ignore_width(),
                                            MATCH_CONTEXT_CHARS,
                                        ) {
                                            add(
                                                &mut results,
                                                sheet_name,
                                                "グラフ".to_string(),
                                                ItemType::Chart,
                                                h,
                                                text,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if target_lower.contains("tables/table") {
                    let table_path = normalize_zip_path(&sheet_rels_path, target);
                    // S-5: 期待ディレクトリ外へのパスは拒否
                    if !table_path.starts_with("xl/") {
                        continue;
                    }
                    if let Some(table_xml) = failures.read(&mut zf, &table_path)
                        && let Some(name) = parse_table_name(&table_xml)
                        && let Some(h) = highlight_match(
                            &name,
                            pattern,
                            criteria.ignore_width(),
                            MATCH_CONTEXT_CHARS,
                        )
                    {
                        add(
                            &mut results,
                            sheet_name,
                            "(テーブル名)".to_string(),
                            ItemType::TableName,
                            h,
                            name,
                        );
                    }
                }
                if target_lower.contains("slicers/slicer") {
                    let slicer_path = normalize_zip_path(&sheet_rels_path, target);
                    // S-5: 期待ディレクトリ外へのパスは拒否
                    if !slicer_path.starts_with("xl/") {
                        continue;
                    }
                    if let Some(slicer_xml) = failures.read(&mut zf, &slicer_path) {
                        for name in parse_slicer_names(&slicer_xml) {
                            if let Some(h) = highlight_match(
                                &name,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    sheet_name,
                                    "(スライサー名)".to_string(),
                                    ItemType::Slicer,
                                    h,
                                    name,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    Ok((results, failures.into_warnings()))
}

pub(crate) struct ExcelXlsxParser;

impl crate::parser_registry::FileSearcher for ExcelXlsxParser {
    fn extensions(&self) -> &[&'static str] {
        &["xlsx", "xlsm", "xltx", "xltm"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Excel
    }
    fn search(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<Vec<crate::result::MatchResult>, String> {
        search_xlsx_file(path, criteria, pattern)
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_xlsx_file_with_warnings(path, criteria, pattern)
    }
}
