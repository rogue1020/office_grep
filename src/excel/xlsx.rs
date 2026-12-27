use regex::Regex;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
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
use crate::opc::{Package, Unreadable, kind};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{collect_shape_attr_values, extract_chart_texts};
use crate::zip_util::{
    PartFailures, ReadParts, make_rels_path, parse_rels, read_package_doc_props,
    read_zip_entry_result, require, shorten_name,
};

/// 共有文字列のセルのヒットで作る `full_value` の、1 ファイル（全シート）の合計の上限。
///
/// 共有文字列テーブルは S-2 で大きさが抑えられるが、多数のセルが同じ長い文字列を
/// 参照すると、結果はセル数に比例して大きくなる。
const MAX_SHARED_HIT_BYTES: usize = 256 * 1024 * 1024;

/// 共有文字列のヒットの残り容量。一度超えたら、以降はすべて省く。
struct SharedHitBudget {
    remaining: usize,
    exhausted: bool,
}

impl SharedHitBudget {
    /// `len` バイトの結果を作ってよければ残りから差し引いて `true` を返す。
    fn take(&mut self, len: usize) -> bool {
        match self.remaining.checked_sub(len) {
            Some(rest) if !self.exhausted => {
                self.remaining = rest;
                true
            }
            _ => {
                self.exhausted = true;
                false
            }
        }
    }
}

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
    search_xlsx_with_shared_hit_limit(file_path, criteria, pattern, MAX_SHARED_HIT_BYTES)
}

/// [`search_xlsx_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように
/// 引数で受ける。
fn search_xlsx_with_shared_hit_limit(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    shared_hit_limit: usize,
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

    // パートの索引と `_rels/.rels`
    let package = Package::new(&mut zf, &mut failures);

    // --- ドキュメントプロパティ ---
    for (field, value) in read_package_doc_props(&package, &mut zf, &mut failures) {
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

    // --- 本体と、その rels ---
    // 共有文字列・スタイル・シートの参照元なので、rels の読み取り失敗はファイル全体の Err にする
    let workbook = package.main_part("xl/", "xl/workbook.xml", &mut failures);
    let wb_rels_path = make_rels_path(&workbook);
    let wb_rels_entry = package.entry_or(&wb_rels_path);
    let wb_rels = match read_zip_entry_result(&mut zf, &wb_rels_entry)? {
        Some(s) => require(&wb_rels_entry, parse_rels(&s))?,
        None => Default::default(),
    };
    let styles = package.single(
        &wb_rels_path,
        &wb_rels,
        kind::STYLES,
        Some("xl/"),
        "xl/styles.xml",
        "スタイル",
        &mut failures,
    );
    let sst = package.single(
        &wb_rels_path,
        &wb_rels,
        kind::SHARED_STRINGS,
        Some("xl/"),
        "xl/sharedStrings.xml",
        "共有文字列",
        &mut failures,
    );

    // --- セルスタイル取り消し線インデックス（Phase B）---
    // styles.xml は全セルの解釈を決めるので、読み取り失敗はファイル全体の Err にする
    // （取り消し線や日付の判定が効かないまま、誤ったヒットと取りこぼしを出さない）
    let strike_xf_indices = if criteria.skip_strikethrough {
        match read_zip_entry_result(&mut zf, &styles)? {
            Some(s) => require(&styles, parse_strike_xf_indices(&s))?,
            None => std::collections::HashSet::new(),
        }
    } else {
        std::collections::HashSet::new()
    };

    // --- 共有文字列テーブル ---
    // 不在（Ok(None)）はファイルなし（文字列セルなし xlsx では正常）なので空で続行。
    // 存在したうえでの読み取りエラー・S-2 の上限超過は検索ヒット漏れを招くため
    // Err として返す。この使い分けのために ZIP を直接開くと S-2 の実読み取り量
    // 制限を自前で持つことになるので、read_zip_entry_result 側に寄せている。
    let shared_strings: Vec<Rc<str>> = match read_zip_entry_result(&mut zf, &sst)? {
        None => Vec::new(),
        Some(s) => require(&sst, parse_shared_strings(&s, criteria.skip_strikethrough))?,
    };

    // --- シート一覧 ---
    // シート一覧がないと何も探せないので、読み取り失敗はファイル全体の Err にする
    let workbook_xml = match read_zip_entry_result(&mut zf, &workbook)? {
        Some(s) => s,
        None => {
            return Err(format!(
                "{workbook} が見つかりません（ファイルが破損している可能性）"
            ));
        }
    };
    let sheets = require(&workbook, parse_workbook_sheets(&workbook_xml))?;
    // 結果のシートの列に出す名前。空なら workbook.xml での順番にし、長ければ中ほどを省く（S-21）
    let sheet_labels: Vec<String> = sheets
        .iter()
        .enumerate()
        .map(|(i, (name, _, _))| {
            if name.is_empty() {
                format!("シート{}", i + 1)
            } else {
                shorten_name(name.clone())
            }
        })
        .collect();

    // --- 名前付き範囲（include_formulas=true のとき）---
    if criteria.include_formulas {
        for (refers_to, name, local_sheet_id) in
            require(&workbook, parse_defined_names(&workbook_xml))?
        {
            if let Some(h) =
                highlight_match(&name, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
            {
                let sheet_label = local_sheet_id
                    .and_then(|id| sheet_labels.get(id as usize))
                    .map(String::as_str)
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
    let is_1904 = require(&workbook, parse_date1904(&workbook_xml))?;
    let date_xf_indices = match read_zip_entry_result(&mut zf, &styles)? {
        Some(s) => require(&styles, parse_date_xf_indices(&s))?,
        None => std::collections::HashSet::new(),
    };

    // --- 各シートを処理 ---
    let mut shared_hits = SharedHitBudget {
        remaining: shared_hit_limit,
        exhausted: false,
    };
    // シート・図形などのパートは、複数の箇所から参照されていても 1 回だけ読む（S-22）
    let mut read_parts = ReadParts::default();
    for ((name, rid, state), sheet_name) in sheets.iter().zip(&sheet_labels) {
        let is_hidden = state == "hidden" || state == "veryHidden";
        if is_hidden && criteria.exclude_hidden {
            continue;
        }

        // シート名検索（代わりに付けた名前は対象にしない）
        if !name.is_empty()
            && let Some(h) =
                highlight_match(name, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
        {
            add(
                &mut results,
                sheet_name,
                "(シート名)".to_string(),
                ItemType::SheetName,
                h,
                name.clone(),
            );
        }
        // 切った名前をキーにすると、中ほどだけが違うシートの理由が 1 件にまとまる
        let failure_key = if name.is_empty() { sheet_name } else { name };

        // シートの中身に辿り着けないときは、ヒットが漏れるので通知する（DP-PARSER-16）
        let Some(sheet_rel) = wb_rels.relationship(rid) else {
            failures.record(
                failure_key,
                format!("シート「{sheet_name}」の参照先がありません"),
            );
            continue;
        };
        // Target は相対パス（"worksheets/sheet1.xml"）のほか、絶対パスのこともある
        // （"/xl/worksheets/sheet1.xml"。openpyxl が書く形式）
        let sheet_path = match package.locate(&wb_rels_path, sheet_rel, Some("xl/")) {
            Ok(entry) => entry.to_string(),
            Err(unreadable) => {
                let reason = match unreadable {
                    Unreadable::External(_) => "が外部を指しています".to_string(),
                    // S-5: 期待ディレクトリ外へのパスは拒否
                    Unreadable::Outside(_) => "が xl/ の外にあります".to_string(),
                    Unreadable::Missing(path) => format!(" {path} がありません"),
                    Unreadable::TooLong => "のパスが長すぎます".to_string(),
                };
                failures.record(
                    failure_key,
                    format!("シート「{sheet_name}」の参照先{reason}"),
                );
                continue;
            }
        };

        if !read_parts.is_first("シート", &sheet_path, &mut failures) {
            continue;
        }

        let sheet_xml = match read_zip_entry_result(&mut zf, &sheet_path) {
            Ok(Some(s)) => s,
            Ok(None) => {
                failures.record(
                    failure_key,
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
        let cells = failures.absorb(
            &sheet_path,
            parse_sheet_cells_with_dates(
                &sheet_xml,
                &shared_strings,
                criteria.exclude_hidden,
                &strike_xf_indices,
                criteria.skip_strikethrough,
                &date_xf_indices,
            ),
        );
        for cell in cells {
            let is_shared = cell.cell_type == "s";
            // 上限を超えた後の共有文字列のセルは、結果に加えないので照合もしない
            if is_shared && shared_hits.exhausted {
                continue;
            }
            let texts = cell_texts(&cell.text, cell.is_date, is_1904);
            if let Some((h, text)) = first_match(texts, pattern, criteria.ignore_width()) {
                // 本文を複製する前に上限を判定する
                if is_shared && !shared_hits.take(text.len()) {
                    // 警告は 1 ファイルにつき 1 回。同じパートの別の失敗（XML の打ち切り）に
                    // 上書きされないよう、専用のキーにする
                    failures.record(
                        "xl/sharedStrings.xml のヒット",
                        format!(
                            "ヒットしたセルの文字列の合計が上限（{}MB）を超えたため、以降の文字列セルの結果を省きました",
                            MAX_SHARED_HIT_BYTES / (1024 * 1024)
                        ),
                    );
                    continue;
                }
                add(
                    &mut results,
                    sheet_name,
                    cell.cell_ref,
                    ItemType::Cell,
                    h,
                    text.into_owned(),
                );
            }
        }

        // 数式・条件付き書式（include_formulas=true のとき）
        if criteria.include_formulas {
            // セル数式
            for (cell_ref, formula) in failures.absorb(
                &sheet_path,
                parse_cell_formulas(&sheet_xml, criteria.exclude_hidden, &strike_xf_indices),
            ) {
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
            for (sqref, formula) in
                failures.absorb(&sheet_path, parse_conditional_formats(&sheet_xml))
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
                        sqref,
                        ItemType::ConditionalFormat,
                        h,
                        formula,
                    );
                }
            }

            // 入力規則
            for (sqref, formula) in failures.absorb(&sheet_path, parse_data_validations(&sheet_xml))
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
            let Some(raw) = failures.absorb(&sheet_path, extract_hf_text(&sheet_xml, tag)) else {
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

        // コメント・図形・テーブル・スライサーは sheet rels から辿る。
        // 種類が一致する参照に加え、Target の部分一致で拾う参照も読む
        let (sheet_rels_path, rels) = package.rels_of(&mut zf, &sheet_path, &mut failures);
        // 1 つの rels の中の参照は、同じ役割では 1 回だけ読む
        let mut seen: HashSet<(&str, String)> = HashSet::new();
        for rel in rels.iter() {
            // ここで扱う種類の参照は、名前が一致しても別の役割では読まない
            let typed_here = [kind::COMMENTS, kind::DRAWING, kind::TABLE, kind::SLICER]
                .iter()
                .any(|k| rel.is(k));
            // Target は部分一致で見るので、`chart_logo.png` のような画像を拡張子で除く
            let target_lower = rel.target.to_lowercase();
            let is_xml = target_lower.ends_with(".xml");
            let mut pick = |role: &'static str, typed: bool, by_name: bool| {
                package
                    .pick(
                        &sheet_rels_path,
                        rel,
                        Some("xl/"),
                        typed,
                        by_name,
                        role,
                        &mut failures,
                    )
                    .filter(|entry| seen.insert((role, entry.clone())))
                    .filter(|entry| read_parts.is_first(role, entry, &mut failures))
            };
            let comment = pick(
                "コメント",
                rel.is(kind::COMMENTS),
                !typed_here && is_xml && target_lower.contains("comments"),
            );
            let drawing = pick(
                "図形",
                rel.is(kind::DRAWING),
                !typed_here && is_xml && target_lower.contains("drawing"),
            );
            let table = pick(
                "テーブル",
                rel.is(kind::TABLE),
                !typed_here && target_lower.contains("tables/table"),
            );
            let slicer = pick(
                "スライサー",
                rel.is(kind::SLICER),
                !typed_here && target_lower.contains("slicers/slicer"),
            );

            if let Some(abs_path) = comment
                && let Some(cmt_xml) = failures.read(&mut zf, &abs_path)
            {
                for (cell_ref, text) in failures.absorb(&abs_path, parse_comments_xml(&cmt_xml)) {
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
            if let Some(abs_path) = drawing {
                if let Some(drw_xml) = failures.read(&mut zf, &abs_path) {
                    for text in failures.absorb(
                        &abs_path,
                        extract_drawing_texts(&drw_xml, criteria.skip_strikethrough),
                    ) {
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
                    for descr in failures.absorb(
                        &abs_path,
                        collect_shape_attr_values(
                            &drw_xml,
                            &["cNvPr"],
                            "descr",
                            criteria.exclude_hidden,
                        ),
                    ) {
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
                    for name in failures.absorb(
                        &abs_path,
                        collect_shape_attr_values(
                            &drw_xml,
                            &["cNvPr"],
                            "name",
                            criteria.exclude_hidden,
                        ),
                    ) {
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
                let (drw_rels_path, drw_rels) = package.rels_of(&mut zf, &abs_path, &mut failures);
                let mut seen_charts = HashSet::new();
                for chart_rel in drw_rels.iter() {
                    let chart_target_lower = chart_rel.target.to_lowercase();
                    let Some(chart_path) = package.pick(
                        &drw_rels_path,
                        chart_rel,
                        Some("xl/"),
                        chart_rel.is(kind::CHART) || chart_rel.is(kind::CHART_EX),
                        chart_target_lower.ends_with(".xml")
                            && chart_target_lower.contains("chart"),
                        "グラフ",
                        &mut failures,
                    ) else {
                        continue;
                    };
                    if !seen_charts.insert(chart_path.clone())
                        || !read_parts.is_first("グラフ", &chart_path, &mut failures)
                    {
                        continue;
                    }
                    if let Some(chart_xml) = failures.read(&mut zf, &chart_path) {
                        for text in failures.absorb(&chart_path, extract_chart_texts(&chart_xml)) {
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
            if let Some(table_path) = table
                && let Some(table_xml) = failures.read(&mut zf, &table_path)
                && let Some(name) = failures.absorb(&table_path, parse_table_name(&table_xml))
                && let Some(h) =
                    highlight_match(&name, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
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
            if let Some(slicer_path) = slicer
                && let Some(slicer_xml) = failures.read(&mut zf, &slicer_path)
            {
                for name in failures.absorb(&slicer_path, parse_slicer_names(&slicer_xml)) {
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

/// 共有文字列のセルのヒットの合計に上限があること（[`MAX_SHARED_HIT_BYTES`]）。
#[cfg(test)]
mod shared_hit_limit_tests {
    use super::*;
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    const WORKBOOK: &str = r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S1" sheetId="1" r:id="rId1"/><sheet name="S2" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    const RELS: &str = r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="x/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#;
    /// 10 バイトの共有文字列 1 つ
    const SHARED: &str = r#"<sst><si><t>hit-shared</t></si></sst>"#;
    const SHEET1: &str = r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>0</v></c><c r="C1" t="s"><v>0</v></c><c r="D1" t="inlineStr"><is><t>hit-inline</t></is></c></row></sheetData></worksheet>"#;
    const SHEET2: &str = r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><f>hit-formula</f><v>1</v></c><c r="C1" t="str"><v>hit-str</v></c></row></sheetData></worksheet>"#;

    fn run(limit: usize) -> (Vec<(String, String, String)>, Vec<String>) {
        run_with_sheet1(limit, SHEET1)
    }

    fn run_with_sheet1(limit: usize, sheet1: &str) -> (Vec<(String, String, String)>, Vec<String>) {
        run_with(limit, WORKBOOK, sheet1)
    }

    fn run_with(
        limit: usize,
        workbook: &str,
        sheet1: &str,
    ) -> (Vec<(String, String, String)>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.xlsx");
        let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, body) in [
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", RELS),
            ("xl/sharedStrings.xml", SHARED),
            ("xl/worksheets/sheet1.xml", sheet1),
            ("xl/worksheets/sheet2.xml", SHEET2),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let criteria = SearchCriteria {
            include_formulas: true,
            ..Default::default()
        };
        let pattern = Regex::new("hit-").unwrap();
        let (results, warnings) =
            search_xlsx_with_shared_hit_limit(&path, &criteria, &pattern, limit).unwrap();
        let hits = results
            .into_iter()
            .map(|r| (r.sheet_or_section, r.location, r.full_value))
            .collect();
        (hits, warnings)
    }

    fn hit(sheet: &str, cell: &str, value: &str) -> (String, String, String) {
        (sheet.to_string(), cell.to_string(), value.to_string())
    }

    #[test]
    fn long_sheet_names_are_shortened_only_in_the_sheet_column() {
        // シート名の照合と `full_value` は、切る前の名前を使う（語は中ほどに置く）
        let long = format!("{}hit-name{}", "あ".repeat(500), "い".repeat(500));
        let label = format!("{}…{}", "あ".repeat(127), "い".repeat(127));
        let workbook = WORKBOOK.replace("\"S1\"", &format!("\"{long}\""));
        let (hits, warnings) = run_with(1_000, &workbook, SHEET1);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(hits[0], hit(&label, "(シート名)", &long));
        assert_eq!(hits[1], hit(&label, "A1", "hit-shared"));
    }

    #[test]
    fn long_sheet_names_differing_only_in_the_middle_are_reported_separately() {
        let name = |c: &str| format!("{}{c}{}", "あ".repeat(500), "い".repeat(500));
        let workbook = WORKBOOK
            .replace("\"S1\"", &format!("\"{}\"", name("x")))
            .replace("\"S2\"", &format!("\"{}\"", name("y")))
            .replace("rId1", "none1")
            .replace("rId2", "none2");
        let (_, warnings) = run_with(1_000, &workbook, SHEET1);
        assert_eq!(
            warnings[0].matches("の参照先がありません").count(),
            2,
            "{warnings:?}"
        );
    }

    #[test]
    fn shared_hits_over_the_limit_are_omitted_with_one_warning() {
        // 25 バイトでは 2 件まで。3 件目以降は、別のシートの分も省く
        let (hits, warnings) = run(25);
        assert_eq!(
            hits,
            vec![
                hit("S1", "A1", "hit-shared"),
                hit("S1", "B1", "hit-shared"),
                hit("S1", "D1", "hit-inline"),
                hit("S2", "C1", "hit-str"),
                hit("S2", "B1", "hit-formula"),
            ]
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].matches("上限（256MB）を超えた").count(),
            1,
            "{warnings:?}"
        );
    }

    #[test]
    fn budget_stays_exhausted_after_the_first_overflow() {
        // 超えた後は、残りに収まる短い文字列も加えない（警告の「以降のセル」と合わせる）
        let mut budget = SharedHitBudget {
            remaining: 10,
            exhausted: false,
        };
        assert!(budget.take(8));
        assert!(!budget.take(5));
        assert!(!budget.take(1));
    }

    #[test]
    fn limit_warning_is_not_overwritten_by_truncation_warning() {
        let cut = SHEET1.trim_end_matches("</sheetData></worksheet>");
        let (_, warnings) = run_with_sheet1(25, cut);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("上限（256MB）を超えた")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn shared_hits_up_to_the_limit_are_all_kept_without_warning() {
        let (hits, warnings) = run(40);
        assert_eq!(hits.len(), 7, "{hits:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

#[cfg(test)]
mod truncation_tests {
    use super::*;
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    const WORKBOOK: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    const WORKBOOK_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    const STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="1"><xf numFmtId="0"/></cellXfs></styleSheet>"#;
    const SHARED: &str = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>shared</t></si></sst>"#;
    const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>alpha</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>beta</t></is></c></row></sheetData></worksheet>"#;
    /// `SHEET` から `</sheetData></worksheet>` を落とした、途中で切れたシート
    const SHEET_CUT: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>alpha</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>beta</t></is></c></row>"#;
    const SHEET_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/comments" Target="../comments1.xml"/><Relationship Id="rId2" Type="x/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    const COMMENTS: &str = r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>a</author></authors><commentList><comment ref="A1"><text><r><t>notetext</t></r></text></comment></commentList></comments>"#;
    const COMMENTS_CUT: &str = r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>a</author></authors><commentList><comment ref="A1"><text><r><t>notetext</t></r></text></comment>"#;
    const DRAWING: &str = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="MyShape"/></xdr:nvSpPr><xdr:txBody><a:p><a:r><a:t>boxtext</a:t></a:r></a:p></xdr:txBody></xdr:sp></xdr:twoCellAnchor></xdr:wsDr>"#;
    const DRAWING_CUT: &str = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="MyShape"/></xdr:nvSpPr><xdr:txBody><a:p><a:r><a:t>boxtext</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#;

    /// 既定は整形式のブック。`overrides` で同名パートを差し替える（追加もできる）。
    fn run(
        overrides: &[(&str, &str)],
        criteria: &SearchCriteria,
        pattern: &str,
    ) -> Result<(Vec<MatchResult>, Vec<String>), String> {
        let mut parts: Vec<(&str, &str)> = vec![
            ("xl/workbook.xml", WORKBOOK),
            ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
            ("xl/styles.xml", STYLES),
            ("xl/sharedStrings.xml", SHARED),
            ("xl/worksheets/sheet1.xml", SHEET),
        ];
        for (name, body) in overrides {
            match parts.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = body,
                None => parts.push((name, body)),
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.xlsx");
        let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, body) in &parts {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        search_xlsx_file_with_warnings(&path, criteria, &Regex::new(pattern).unwrap())
    }

    fn texts(results: &[MatchResult]) -> Vec<String> {
        results.iter().map(|r| r.full_value.clone()).collect()
    }

    #[test]
    fn well_formed_workbook_has_no_warnings() {
        let (results, warnings) = run(&[], &SearchCriteria::default(), "alpha|beta").unwrap();
        assert_eq!(texts(&results), vec!["alpha", "beta"]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn truncated_sheet_keeps_partial_hits_and_warns_with_the_sheet_path() {
        let (results, warnings) = run(
            &[("xl/worksheets/sheet1.xml", SHEET_CUT)],
            &SearchCriteria::default(),
            "alpha|beta",
        )
        .unwrap();
        assert_eq!(texts(&results), vec!["alpha", "beta"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("XML が途中で壊れています")
                && warnings[0].contains("xl/worksheets/sheet1.xml"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_critical_parts_fail_the_whole_file() {
        let plain = SearchCriteria::default();
        let strike = SearchCriteria {
            skip_strikethrough: true,
            ..Default::default()
        };
        let cases: Vec<(&str, &str, &str, &SearchCriteria)> = vec![
            (
                "xl/sharedStrings.xml",
                r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>shared</t></si>"#,
                "sharedStrings",
                &plain,
            ),
            (
                "xl/styles.xml",
                r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="1"><xf numFmtId="0"/>"#,
                "styles(日付判定)",
                &plain,
            ),
            (
                "xl/styles.xml",
                r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="1"><xf numFmtId="0"/>"#,
                "styles(取り消し線)",
                &strike,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/>"#,
                "workbook",
                &plain,
            ),
            (
                // 実際の Excel は workbookPr を sheets の前に書く。date1904 の require が
                // 先に返らないので、シート一覧の require だけを固定できる
                "xl/workbook.xml",
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><workbookPr/><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/>"#,
                "workbook(workbookPr あり)",
                &plain,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="worksheets/sheet1.xml"/>"#,
                "workbook rels",
                &plain,
            ),
        ];
        let formulas = SearchCriteria {
            include_formulas: true,
            ..Default::default()
        };
        for (part, cut, label, criteria) in cases {
            let err = run(&[(part, cut)], criteria, "alpha").unwrap_err();
            assert!(
                err.contains(part) && err.contains("壊れています"),
                "{label}: {err}"
            );
        }
        // include_formulas のとき workbook.xml は定義名も読む。同じパートなので結果は変わらない
        let err = run(
            &[("xl/workbook.xml", r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheets>"#)],
            &formulas,
            "alpha",
        )
        .unwrap_err();
        assert!(err.contains("xl/workbook.xml"), "{err}");
    }

    /// シート 2 枚のブック。シートごとに別の図形・別のパートを指せる
    fn run_two_sheets(
        targets: [&str; 2],
        state1: &str,
        extra: &[(&str, &str)],
        criteria: &SearchCriteria,
    ) -> (Vec<(String, String)>, Vec<String>) {
        let workbook = WORKBOOK.replace(
            r#"<sheet name="Sheet1" sheetId="1" r:id="rId1"/>"#,
            &format!(r#"<sheet name="S1" sheetId="1" r:id="rId1"{state1}/><sheet name="S2" sheetId="2" r:id="rId2"/>"#),
        );
        let rels = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/worksheet" Target="{}"/><Relationship Id="rId2" Type="x/worksheet" Target="{}"/></Relationships>"#,
            targets[0], targets[1]
        );
        let mut parts = vec![
            ("xl/workbook.xml", workbook.as_str()),
            ("xl/_rels/workbook.xml.rels", rels.as_str()),
        ];
        parts.extend_from_slice(extra);
        let (results, warnings) = run(
            &parts,
            criteria,
            "alpha|^S[12]$|notetext|boxtext|zztable|zzslicer|zzchart",
        )
        .unwrap();
        let found = results
            .into_iter()
            .map(|r| (r.sheet_or_section, r.full_value))
            .collect();
        (found, warnings)
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(s, v)| (s.to_string(), v.to_string()))
            .collect()
    }

    const SAME_SHEET: [&str; 2] = ["worksheets/sheet1.xml", "/xl/worksheets/sheet1.xml"];

    #[test]
    fn sheet_part_shared_by_two_sheets_is_read_once_with_a_warning() {
        // シート名は 2 枚とも検索する
        let (found, warnings) = run_two_sheets(SAME_SHEET, "", &[], &SearchCriteria::default());
        assert_eq!(found, pairs(&[("S1", "S1"), ("S1", "alpha"), ("S2", "S2")]));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("xl/worksheets/sheet1.xml が複数の箇所からシートとして参照"),
            "{warnings:?}"
        );
    }

    #[test]
    fn sheet_part_skipped_as_hidden_is_not_counted_as_read() {
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let (found, warnings) = run_two_sheets(SAME_SHEET, r#" state="hidden""#, &[], &exclude);
        assert_eq!(found, pairs(&[("S2", "S2"), ("S2", "alpha")]));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn parts_shared_by_two_sheets_are_read_once_with_warnings() {
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/comments" Target="../comments1.xml"/><Relationship Id="rId2" Type="x/drawing" Target="../drawings/drawing1.xml"/><Relationship Id="rId3" Type="x/table" Target="../tables/table1.xml"/><Relationship Id="rId4" Type="x/slicer" Target="../slicers/slicer1.xml"/></Relationships>"#;
        let empty =
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#;
        let (found, warnings) = run_two_sheets(
            ["worksheets/sheet1.xml", "worksheets/sheet2.xml"],
            "",
            &[
                ("xl/worksheets/sheet1.xml", empty),
                ("xl/worksheets/sheet2.xml", empty),
                ("xl/worksheets/_rels/sheet1.xml.rels", rels),
                ("xl/worksheets/_rels/sheet2.xml.rels", rels),
                ("xl/comments1.xml", COMMENTS),
                ("xl/drawings/drawing1.xml", DRAWING),
                (
                    "xl/tables/table1.xml",
                    r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="zztable"/>"#,
                ),
                (
                    "xl/slicers/slicer1.xml",
                    r#"<slicers xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><slicer name="zzslicer"/></slicers>"#,
                ),
            ],
            &SearchCriteria::default(),
        );
        assert_eq!(
            found,
            pairs(&[
                ("S1", "S1"),
                ("S1", "notetext"),
                ("S1", "boxtext"),
                ("S1", "zztable"),
                ("S1", "zzslicer"),
                ("S2", "S2"),
            ])
        );
        for role in ["コメント", "図形", "テーブル", "スライサー"] {
            assert!(
                warnings[0].contains(&format!("{role}として参照されている")),
                "{role}: {warnings:?}"
            );
        }
    }

    #[test]
    fn chart_shared_by_two_drawings_is_read_once_with_a_warning() {
        let sheet_rels = |n: usize| {
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/drawing" Target="../drawings/drawing{n}.xml"/></Relationships>"#
            )
        };
        let chart_rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/chart" Target="../charts/chart1.xml"/></Relationships>"#;
        let empty =
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#;
        let (found, warnings) = run_two_sheets(
            ["worksheets/sheet1.xml", "worksheets/sheet2.xml"],
            "",
            &[
                ("xl/worksheets/sheet1.xml", empty),
                ("xl/worksheets/sheet2.xml", empty),
                ("xl/worksheets/_rels/sheet1.xml.rels", &sheet_rels(1)),
                ("xl/worksheets/_rels/sheet2.xml.rels", &sheet_rels(2)),
                ("xl/drawings/drawing1.xml", DRAWING),
                ("xl/drawings/drawing2.xml", DRAWING),
                ("xl/drawings/_rels/drawing1.xml.rels", chart_rels),
                ("xl/drawings/_rels/drawing2.xml.rels", chart_rels),
                (
                    "xl/charts/chart1.xml",
                    r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:p><a:r><a:t>zzchart</a:t></a:r></a:p></c:chartSpace>"#,
                ),
            ],
            &SearchCriteria::default(),
        );
        assert_eq!(
            found,
            pairs(&[
                ("S1", "S1"),
                ("S1", "boxtext"),
                ("S1", "zzchart"),
                ("S2", "S2"),
                ("S2", "boxtext"),
            ])
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("xl/charts/chart1.xml が複数の箇所からグラフとして参照"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_comments_and_drawing_warn_but_keep_the_file() {
        let (results, warnings) = run(
            &[
                ("xl/worksheets/_rels/sheet1.xml.rels", SHEET_RELS),
                ("xl/comments1.xml", COMMENTS_CUT),
                ("xl/drawings/drawing1.xml", DRAWING_CUT),
            ],
            &SearchCriteria::default(),
            "alpha|notetext|boxtext|MyShape",
        )
        .unwrap();
        let got = texts(&results);
        for want in ["alpha", "notetext", "boxtext", "MyShape"] {
            assert!(got.iter().any(|t| t == want), "{want} が無い: {got:?}");
        }
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("xl/comments1.xml")
                && warnings[0].contains("xl/drawings/drawing1.xml")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_sheet_rels_warn_with_the_rels_path_and_keep_the_partial_targets() {
        // 切れる前に書かれていたコメントへの参照は残るので、コメントの内容は検索できる
        let (results, warnings) = run(
            &[
                (
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/comments" Target="../comments1.xml"/>"#,
                ),
                ("xl/comments1.xml", COMMENTS),
            ],
            &SearchCriteria::default(),
            "alpha|notetext",
        )
        .unwrap();
        let got = texts(&results);
        for want in ["alpha", "notetext"] {
            assert!(got.iter().any(|t| t == want), "{want} が無い: {got:?}");
        }
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("xl/worksheets/_rels/sheet1.xml.rels")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_drawing_rels_warn_with_the_rels_path_and_keep_the_partial_targets() {
        let (results, warnings) = run(
            &[
                (
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="x/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
                ),
                ("xl/drawings/drawing1.xml", DRAWING),
                (
                    "xl/drawings/_rels/drawing1.xml.rels",
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/chart" Target="../charts/chart1.xml"/>"#,
                ),
                (
                    "xl/charts/chart1.xml",
                    r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:p><a:r><a:t>charttitle</a:t></a:r></a:p></c:chartSpace>"#,
                ),
            ],
            &SearchCriteria::default(),
            "charttitle",
        )
        .unwrap();
        assert_eq!(texts(&results), vec!["charttitle"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("xl/drawings/_rels/drawing1.xml.rels")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    /// `mc:Choice` と `mc:Fallback` に同じ図形がある図形シートと、非表示の図形 1 つ
    const DRAWING_SHAPES: &str = concat!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">"#,
        r#"<mc:AlternateContent>"#,
        r#"<mc:Choice><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="zzdup" descr="zzdupalt"/></xdr:nvSpPr></xdr:sp></xdr:twoCellAnchor></mc:Choice>"#,
        r#"<mc:Fallback><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="3" name="zzdup" descr="zzdupalt"/></xdr:nvSpPr></xdr:sp></xdr:twoCellAnchor></mc:Fallback>"#,
        r#"</mc:AlternateContent>"#,
        r#"<xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="4" name="zzhid" descr="zzhidalt" hidden="1"/></xdr:nvSpPr></xdr:sp></xdr:twoCellAnchor>"#,
        r#"</xdr:wsDr>"#,
    );

    fn count(results: &[MatchResult], item_type: ItemType, text: &str) -> usize {
        results
            .iter()
            .filter(|r| r.item_type == item_type && r.full_value == text)
            .count()
    }

    fn run_shapes(criteria: &SearchCriteria) -> Vec<MatchResult> {
        run(
            &[
                ("xl/worksheets/_rels/sheet1.xml.rels", SHEET_RELS),
                ("xl/drawings/drawing1.xml", DRAWING_SHAPES),
            ],
            criteria,
            "zz",
        )
        .unwrap()
        .0
    }

    #[test]
    fn shape_name_and_alt_text_in_fallback_are_not_duplicated() {
        let results = run_shapes(&SearchCriteria::default());
        assert_eq!(count(&results, ItemType::ShapeName, "zzdup"), 1);
        assert_eq!(count(&results, ItemType::AltText, "zzdupalt"), 1);
    }

    #[test]
    fn hidden_shape_is_excluded_only_when_exclude_hidden_is_set() {
        let on = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let results = run_shapes(&on);
        assert_eq!(count(&results, ItemType::ShapeName, "zzhid"), 0);
        assert_eq!(count(&results, ItemType::AltText, "zzhidalt"), 0);
        let results = run_shapes(&SearchCriteria::default());
        assert_eq!(count(&results, ItemType::ShapeName, "zzhid"), 1);
        assert_eq!(count(&results, ItemType::AltText, "zzhidalt"), 1);
    }

    #[test]
    fn well_formed_comments_and_drawing_have_no_warnings() {
        let (results, warnings) = run(
            &[
                ("xl/worksheets/_rels/sheet1.xml.rels", SHEET_RELS),
                ("xl/comments1.xml", COMMENTS),
                ("xl/drawings/drawing1.xml", DRAWING),
            ],
            &SearchCriteria::default(),
            "notetext|boxtext|MyShape",
        )
        .unwrap();
        assert_eq!(results.len(), 3, "{:?}", texts(&results));
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}
