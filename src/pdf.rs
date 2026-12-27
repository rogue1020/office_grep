use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::matcher::MATCH_CONTEXT_CHARS;
use crate::result::{ItemType, MatchResult};

/// S-24: 1 ファイルから抽出する文字の合計の上限（64 MB）。
const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// 抽出テキストがスキャンPDF（テキスト未検出）かどうかを判定する
pub fn is_scan_pdf(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace())
}

/// PDF ファイルをテキスト抽出して検索する
///
/// # 制約
/// - テキストベース PDF のみ対象（スキャン画像 PDF は検索不可）
/// - 一部のページのみ失敗した場合はそのページを読み飛ばし、残りのページを検索する。
///   Err（スキップ一覧行き）になるのは、全ページが失敗した場合と、一部失敗かつ
///   成功したページに文字が無い場合（抽出失敗理由を優先し、スキャン PDF と誤診断しない）
pub fn search_pdf_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_pdf_file_with_warnings(file_path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_pdf_file`] と同じ検索に加え、一部のページを読めなかったときの警告
/// （[`partial_failure_warning`]）を返す。警告はヒットの有無にかかわらず返す
/// （探している語が読めなかったページにあるかもしれないため。`ARCHITECTURE.md` DP-PDF-4）。
pub fn search_pdf_file_with_warnings(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_pdf_with_limit(file_path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_pdf_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように引数で受ける。
fn search_pdf_with_limit(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_pdf_with_limits(file_path, criteria, pattern, limit, MAX_TEXT_BYTES)
}

/// 抽出する文字の上限も受ける版。
fn search_pdf_with_limits(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
    text_limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    // ファイルを読み込んで即座にクローズ（ファイルロックを持ち続けない）
    let bytes =
        std::fs::read(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;

    // pdf_oxide でテキスト抽出。
    // ページ単位で抽出し \x0C（form feed）で連結する。
    // 一部のページのみ失敗した場合は読み飛ばして残りのページを検索し、
    // 全ページ失敗した場合のみスキップする（詳細: assemble_pages_text_with_limit）。
    // 埋め込みCID日本語フォント（ToUnicode CMap欠落）を含むPDFで
    // pdf-extract が空テキストを返し「スキャンPDF」に誤判定していたための移行（2026-07-23）。
    let doc =
        pdf_oxide::PdfDocument::from_bytes(bytes).map_err(|e| format!("PDF解析失敗: {}", e))?;
    let page_count = doc
        .page_count()
        .map_err(|e| format!("PDF解析失敗: {}", e))?;
    // extract_tables: false で抽出する。
    // pdf_oxide の extract_text() は extract_tables: true を内部固定しており、
    // 検出した表領域を Table::render_text() で再出力する。二重出力を防ぐ
    // 「表セルに属する span を本文フローから除去する」判定は
    // セル bbox 包含（±0.1pt）とセルテキスト完全一致の2段しかないため、
    // 1個の Tj が複数セルにまたがる span（固定幅フォントで1行を空白整列した
    // 帳票系 PDF など）は本文にも表にも出て同じ語が2件ヒットしていた。
    // タグ付き PDF では表の再出力自体が行われないため元から無影響。
    // タグなし PDF では読み順ゲートが1つ無効になる副作用を受容している
    // （詳細・受容の根拠: ARCHITECTURE.md「注意事項・設計判断」）。
    let options = pdf_oxide::converters::ConversionOptions {
        extract_tables: false,
        ..Default::default()
    };
    let mut failed_pages: Vec<usize> = Vec::new();
    let (text, first_page_err, cut_page) =
        assemble_pages_text_with_limit(page_count, text_limit, |page_idx| {
            let page = doc
                .extract_text_with_options(page_idx, &options)
                .map_err(|e| format!("PDF解析失敗: {}", e));
            if page.is_err() {
                failed_pages.push(page_idx + 1);
            }
            page
        })?;

    // スキャンPDF判別と部分失敗の優先順位を解決する
    // （一部ページが失敗し、残りの成功ページが空白のみだった場合に
    // 「スキャンPDF」と誤診断させないため。詳細: resolve_extraction_result）
    // 打ち切ったときは、読めた分が空白だけでもスキャン PDF とはしない
    let text = resolve_extraction_result(
        text,
        first_page_err.or_else(|| cut_page.map(text_limit_warning)),
    )?;

    let mut hits = HitList::new(file_path, limit);
    collect_pdf_hits(&text, criteria, pattern, &mut hits);
    let warnings = partial_failure_warning(&failed_pages)
        .into_iter()
        .chain(cut_page.map(text_limit_warning))
        .collect();
    Ok(hits.into_results(warnings))
}

/// 抽出を打ち切ったときの警告。`page` は抽出しなかった最初のページ（1 始まり）。
fn text_limit_warning(page: usize) -> String {
    format!(
        "抽出した文字が 1 ファイルの上限（{}MB）を超えたため、ページ {page} 以降を検索しませんでした",
        MAX_TEXT_BYTES / (1024 * 1024)
    )
}

/// 各ページを `extract_page` で抽出し、`\x0C`（form feed）で連結する。
///
/// 連結した文字列が `max_bytes` を超え、まだページが残っていれば、残りは抽出せず、
/// 抽出しなかった最初のページ（1 始まり）を 3 つ目の値で返す。
///
/// 失敗したページは空文字列として扱い、`\x0C` 区切りのスロットは維持する
/// （後段の `collect_pdf_hits` が `\x0C` の位置からページ番号を復元するため、
/// 失敗ページを詰めてしまうと後続ページの「ページN」表示がずれる）。
/// 全ページが失敗した場合のみ、最初の失敗理由をそのまま Err で返す
/// （呼び出し元が既にメッセージを整形済みのため、ここでは追加の整形をしない）。
/// 一部のページのみ失敗した場合は `Ok((text, Some(最初の失敗理由)))` を返す。
/// この失敗理由は `resolve_extraction_result` がスキャンPDF誤診断の回避に使う。
fn assemble_pages_text_with_limit<F>(
    page_count: usize,
    max_bytes: usize,
    mut extract_page: F,
) -> Result<(String, Option<String>, Option<usize>), String>
where
    F: FnMut(usize) -> Result<String, String>,
{
    let mut text = String::new();
    let mut first_err: Option<String> = None;
    let mut any_ok = false;
    let mut cut_page = None;

    for page_idx in 0..page_count {
        if page_idx > 0 {
            text.push('\x0C');
        }
        match extract_page(page_idx) {
            Ok(page_text) => {
                any_ok = true;
                text.push_str(&page_text);
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        if text.len() > max_bytes && page_idx + 1 < page_count {
            // 区切りを 1 つ入れて、打ち切ったときも「ページN」の表示が変わらないようにする
            text.push('\x0C');
            cut_page = Some(page_idx + 2);
            break;
        }
    }

    if page_count > 0 && !any_ok {
        return Err(first_err.expect("page_count > 0 かつ any_ok=false なら必ず1回は失敗している"));
    }
    Ok((text, first_err, cut_page))
}

/// [`assemble_pages_text_with_limit`] の、打ち切らない版（ユニットテスト用）
#[cfg(test)]
fn assemble_pages_text<F>(
    page_count: usize,
    extract_page: F,
) -> Result<(String, Option<String>), String>
where
    F: FnMut(usize) -> Result<String, String>,
{
    assemble_pages_text_with_limit(page_count, usize::MAX, extract_page)
        .map(|(text, first_err, _)| (text, first_err))
}

/// 読めなかったページ（1 始まり）を、スキップ一覧に出す警告の文にする。無ければ `None`。
fn partial_failure_warning(failed_pages: &[usize]) -> Option<String> {
    const SHOWN: usize = 5;
    if failed_pages.is_empty() {
        return None;
    }
    let shown: Vec<String> = failed_pages
        .iter()
        .take(SHOWN)
        .map(usize::to_string)
        .collect();
    let rest = failed_pages.len().saturating_sub(SHOWN);
    let more = if rest > 0 {
        format!(" ほか {rest} ページ")
    } else {
        String::new()
    };
    Some(format!(
        "一部のページを読めませんでした（ページ {}{more}）。読めたページだけを検索しました",
        shown.join(", ")
    ))
}

/// スキャンPDF判別と部分失敗の優先順位を解決する。
///
/// 一部ページが失敗し、残った成功ページの連結結果が空白のみだった場合、
/// 実際の原因は抽出失敗であって画像ベースPDFではない。そのまま
/// `is_scan_pdf` だけで判定すると「スキャンPDF（テキスト未検出）」と
/// 誤診断してしまうため、`first_page_err` があればそちらを優先する。
fn resolve_extraction_result(
    text: String,
    first_page_err: Option<String>,
) -> Result<String, String> {
    if is_scan_pdf(&text) {
        if let Some(e) = first_page_err {
            return Err(e);
        }
        return Err("スキャンPDF（テキスト未検出）".to_string());
    }
    Ok(text)
}

/// 改行を単一の空白に潰す（1行表示のラベル・CSV セル向け）
fn flatten_newlines(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

/// `end` を含む行の終端 char インデックスを返す（`end` 以降で最初の `'\n'` の位置、
/// 無ければ末尾）。`spanning_lines` と、fuzzy ループが次の検索開始位置を決める際の
/// 両方で使う（Important 2, 2026-09-20）。
fn line_range_end(chars: &[char], end: usize) -> usize {
    let mut e = end.min(chars.len());
    while e < chars.len() && chars[e] != '\n' {
        e += 1;
    }
    e
}

/// `[start, end)` を含む行の範囲まで広げて切り出す（char インデックス指定）
fn spanning_lines(text: &str, start: usize, end: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut s = start.min(chars.len());
    while s > 0 && chars[s - 1] != '\n' {
        s -= 1;
    }
    let e = line_range_end(&chars, end);
    chars[s..e].iter().collect()
}

/// `text` の先頭から `char_index` 文字目が何行目にあたるかを 1 始まりで返す
fn line_number_of(text: &str, char_index: usize) -> usize {
    text.chars().take(char_index).filter(|c| *c == '\n').count() + 1
}

/// 抽出済みテキストを検索して、ヒットを `hits` に加える
///
/// `pattern` は呼び出し側（`searcher.rs::compile_patterns`）が「照合するパターン」の
/// 単一の経路として渡したものをそのまま使う。`pdf_fuzzy_whitespace` が有効な場合の
/// fuzzy 変換（文字間への `\s*` 挿入）はここでは行わない ── 呼び出し側が
/// `matcher::build_fuzzy_pdf_pattern` で変換済みの `Regex` を渡す責務を持つ。
/// 以前はここで `criteria.search_pattern`（生文字列）から独自に fuzzy パターンを
/// 再構築しており、`dispatch()` から渡された `pattern` 引数を無視していた。この結果、
/// `file_not_contains` の第2パス（除外パターンを `pattern` に載せて渡す経路）が
/// 常に主検索語で照合されてしまい、主検索にヒットした PDF はファイル除外パターンが
/// 非空なら常に除外される既知の不整合（DP-PDF-5）があった。詳細・修正方式は
/// `ARCHITECTURE.md` DP-PDF-5 を参照。
fn collect_pdf_hits(text: &str, criteria: &SearchCriteria, pattern: &Regex, hits: &mut HitList) {
    let effective_pattern = pattern;

    // \x0C (form feed) がある場合はページ単位で分割、ない場合は行単位
    let pages: Vec<&str> = text.split('\x0C').collect();
    let by_page = pages.len() > 1;

    for (page_idx, page_text) in pages.iter().enumerate() {
        if hits.is_full() {
            break;
        }
        let page_num = page_idx + 1;
        let section = if by_page {
            format!("ページ{}", page_num)
        } else {
            String::new()
        };

        // fuzzy モードではページ全体を1つの文字列として扱う。
        // 行単位に切ってしまうと、パターン中の `\s*` が改行を跨げないため。
        //
        // 正規表現モードは対象外。build_fuzzy_pdf_pattern が `\s*` を挿入しないので
        // ページ単位にする利点がなく、`^` `$` がページ先頭/末尾を指すようになって
        // 行アンカーが壊れる副作用だけが残るため。
        if criteria.pdf_fuzzy_whitespace && !criteria.use_regex {
            let page_chars: Vec<char> = page_text.chars().collect();
            let mut from_char = 0usize;
            while !hits.is_full()
                && let Some(m) = crate::matcher::highlight_match_from(
                    page_text,
                    effective_pattern,
                    criteria.ignore_width(),
                    MATCH_CONTEXT_CHARS,
                    from_char,
                )
            {
                let location = if by_page {
                    String::new()
                } else {
                    format!("行{}", line_number_of(page_text, m.start))
                };
                hits.push(
                    section.as_str(),
                    location,
                    ItemType::PdfContent,
                    // 該当箇所列は1行のラベルで描画されるため改行を空白に潰す
                    flatten_newlines(&m.highlighted),
                    flatten_newlines(&spanning_lines(page_text, m.start, m.end)).trim(),
                );
                // 次の検索開始位置はマッチ末尾ではなく、マッチが跨る行範囲の末尾まで
                // 進める。同一行範囲内の2件目以降は報告しない（行モードと同じ粒度。
                // A2 で複数語が同じ行にあるとき1行にまとめるため。Important 2,
                // 2026-09-20。詳細: `ARCHITECTURE.md`「PDF 検索処理」）。
                // 空マッチでも必ず前進させて無限ループを防ぐ `.max(m.start + 1)` は維持。
                from_char = line_range_end(&page_chars, m.end).max(m.start + 1);
            }
            continue;
        }

        for (line_idx, line) in page_text.lines().enumerate() {
            if hits.is_full() {
                break;
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(highlighted) =
                hits.highlight(line, effective_pattern, criteria.ignore_width())
            {
                let location = if by_page {
                    String::new()
                } else {
                    format!("行{}", line_idx + 1)
                };
                hits.push(
                    section.as_str(),
                    location,
                    ItemType::PdfContent,
                    highlighted,
                    line,
                );
            }
        }
    }
}

/// [`collect_pdf_hits`] の結果を `Vec` で受け取る（ユニットテスト用）
#[cfg(test)]
pub(crate) fn search_pdf_text(
    text: &str,
    file_path_str: &str,
    file_name: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Vec<MatchResult> {
    let mut hits = HitList::with_names(
        file_path_str.to_string(),
        file_name.to_string(),
        MAX_HIT_BYTES,
    );
    collect_pdf_hits(text, criteria, pattern, &mut hits);
    hits.into_results(Vec::new()).0
}

pub(crate) struct PdfParser;

impl crate::parser_registry::FileSearcher for PdfParser {
    fn extensions(&self) -> &[&'static str] {
        &["pdf"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Pdf
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_pdf_file_with_warnings(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matcher::build_pattern;

    #[test]
    fn scan_pdf_detected_when_all_whitespace() {
        // 空白文字のみ → スキャンPDFと判定
        assert!(is_scan_pdf("   \n\t  "));
        assert!(is_scan_pdf(""));
    }

    #[test]
    fn scan_pdf_not_detected_when_has_content() {
        // 1文字でも実質コンテンツがあればOK
        assert!(!is_scan_pdf("hello"));
        assert!(!is_scan_pdf("  a  "));
    }

    // ─── search_pdf_text のテスト ───

    /// 単一ページ: section が空、location が "行N" になること
    #[test]
    fn single_page_reports_the_matching_line() {
        let text = "no match here\nhello world\nanother line";
        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            ..Default::default()
        };
        let pattern = build_pattern("hello", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].sheet_or_section, "");
        assert_eq!(results[0].location, "行2");
        assert_eq!(results[0].full_value, "hello world");
        assert_eq!(results[0].file_name, "test.pdf");
    }

    /// 複数ページ: \x0C 区切りで section が "ページN"、location が空になること
    #[test]
    fn multi_page_sets_section_and_location() {
        let text = "page one content\x0Chello from page two\x0Cpage three";
        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            ..Default::default()
        };
        let pattern = build_pattern("hello", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].sheet_or_section, "ページ2");
        assert_eq!(results[0].location, "");
        assert_eq!(results[0].full_value, "hello from page two");
    }

    /// 空行はスキップされること
    #[test]
    fn blank_lines_are_skipped() {
        let text = "   \nhello\n\n   \nworld";
        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            ..Default::default()
        };
        let pattern = build_pattern("hello", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        // "hello" だけマッチ、空行や "world" はスキップ or 非マッチ
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].full_value, "hello");
    }

    /// マッチしない場合は空 Vec を返すこと
    #[test]
    fn no_match_returns_empty_vec() {
        let text = "no match here\nnothing to find";
        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            ..Default::default()
        };
        let pattern = build_pattern("hello", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert!(results.is_empty());
    }

    /// pdf_fuzzy_whitespace=true のとき、空白で分割されたテキストもマッチすること
    #[test]
    fn fuzzy_matches_text_split_by_spaces() {
        // PDF抽出で "hello" が "h e l l o" のようにスペース区切りになるケース
        let text = "h e l l o world";
        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // pdf_fuzzy_whitespace=true の場合、呼び出し側（searcher.rs::compile_patterns）が
        // fuzzy_pattern を構築して渡す責務を持つ。search_pdf_text は pattern 引数を
        // そのまま使うので、ここでは build_fuzzy_pdf_pattern で構築したものを渡す
        // （DP-PDF-5 対応）。
        let pattern = crate::matcher::build_fuzzy_pdf_pattern("hello", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].full_value, "h e l l o world");
    }

    /// pdf_fuzzy_whitespace=true のとき、改行で分断された語もマッチすること。
    ///
    /// pdf_oxide が同一ベースライン上にある語を別行として出力する実PDFがあり、
    /// 行単位マッチではヒットしなかったための対応（2026-08-14）。
    #[test]
    fn fuzzy_matches_a_word_split_across_lines() {
        let text = "利用者\n情報ＩＤ";
        let criteria = SearchCriteria {
            search_pattern: "利用者情報".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // DP-PDF-5 対応: fuzzy 変換は呼び出し側の責務なので build_fuzzy_pdf_pattern で構築する
        let pattern =
            crate::matcher::build_fuzzy_pdf_pattern("利用者情報", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
    }

    /// fuzzy モードでもマッチ開始位置の行番号を報告すること（単一ページ時）
    #[test]
    fn fuzzy_location_points_to_the_first_matched_line() {
        let text = "先頭行\nダミー\n利用者\n情報ＩＤ";
        let criteria = SearchCriteria {
            search_pattern: "利用者情報".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // DP-PDF-5 対応: fuzzy 変換は呼び出し側の責務なので build_fuzzy_pdf_pattern で構築する
        let pattern =
            crate::matcher::build_fuzzy_pdf_pattern("利用者情報", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].location, "行3");
    }

    /// ページ単位マッチに切り替えても、同一ページ内の複数マッチを取りこぼさないこと
    #[test]
    fn fuzzy_reports_every_match_in_a_page() {
        let text = "利用者\n情報\nダミー\n利用者\n情報";
        let criteria = SearchCriteria {
            search_pattern: "利用者情報".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // DP-PDF-5 対応: fuzzy 変換は呼び出し側の責務なので build_fuzzy_pdf_pattern で構築する
        let pattern =
            crate::matcher::build_fuzzy_pdf_pattern("利用者情報", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].location, "行1");
        assert_eq!(results[1].location, "行4");
    }

    /// Important 2（レビュー指摘・2026-09-20）: A2（複数キーワード一括検索）で結合
    /// パターンが同じ行に複数回マッチすると、`from_char = m.end.max(m.start + 1)` が
    /// マッチ末尾までしか進めないため、同じ行が語の数だけ分裂してしまっていた
    /// （「同じ行に複数語がヒットしても1行」というユーザー決定に反する）。
    /// 次の検索開始位置をマッチが跨る行範囲の末尾まで進めることで、同一行範囲内の
    /// 2件目以降は報告しなくなる。
    #[test]
    fn fuzzy_merges_matches_in_the_same_line_range() {
        let text = "h e l l o world";
        let criteria = SearchCriteria {
            search_pattern: "hello;world".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        let pattern = crate::matcher::build_combined_fuzzy_pdf_pattern(
            &["hello", "world"],
            false,
            false,
            true,
        )
        .unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(
            results.len(),
            1,
            "同じ行に2語ヒットしても1行にまとまるはず: {:?}",
            results
        );
    }

    /// 該当箇所列は1行のラベルで描画されるため、改行が残ると表示が崩れる
    #[test]
    fn fuzzy_highlight_has_no_newlines() {
        let text = "利用者\n情報ＩＤ";
        let criteria = SearchCriteria {
            search_pattern: "利用者情報".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // DP-PDF-5 対応: fuzzy 変換は呼び出し側の責務なので build_fuzzy_pdf_pattern で構築する
        let pattern =
            crate::matcher::build_fuzzy_pdf_pattern("利用者情報", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert!(
            !results[0].highlighted.contains('\n'),
            "got: {:?}",
            results[0].highlighted
        );
    }

    /// full_value は CSV の1セルに出るため、ページ全体ではなくマッチが跨いだ行だけにする
    #[test]
    fn fuzzy_full_value_is_limited_to_the_matched_lines() {
        let text = "無関係な行\n利用者\n情報ＩＤ\n別の行";
        let criteria = SearchCriteria {
            search_pattern: "利用者情報".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // DP-PDF-5 対応: fuzzy 変換は呼び出し側の責務なので build_fuzzy_pdf_pattern で構築する
        let pattern =
            crate::matcher::build_fuzzy_pdf_pattern("利用者情報", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].full_value, "利用者 情報ＩＤ");
    }

    /// 既定 ON かつ複数ページ PDF という最も頻度の高い組み合わせで、
    /// 行単位パスと同じ location/section の扱いを維持していることを確認する。
    /// （TDD の駆動テストではなく、未カバーだった `by_page == true` 側の分岐を塞ぐ回帰テスト）
    #[test]
    fn fuzzy_multi_page_sets_page_section_and_empty_location() {
        let text = "ダミー\x0C利用者\n情報ＩＤ";
        let criteria = SearchCriteria {
            search_pattern: "利用者情報".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // DP-PDF-5 対応: fuzzy 変換は呼び出し側の責務なので build_fuzzy_pdf_pattern で構築する
        let pattern =
            crate::matcher::build_fuzzy_pdf_pattern("利用者情報", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].sheet_or_section, "ページ2");
        assert_eq!(results[0].location, "");
    }

    /// DP-PDF-5 の RED テスト: `pdf_fuzzy_whitespace=true` のとき、`search_pdf_text` は
    /// 引数 `pattern` をそのまま使うべきで、`criteria.search_pattern` から作り直しては
    /// ならない。ここでは `criteria.search_pattern` は "hello"（"hello world" にマッチする）
    /// だが、`pattern` 引数には無関係な "zzz" から構築したパターンを渡す。
    /// `pattern` が尊重されるなら 0 件、`criteria.search_pattern` から再構築されるなら
    /// 1 件ヒットする（現状の実装は後者で、これが DP-PDF-5 の根本原因）。
    #[test]
    fn fuzzy_uses_the_pattern_argument_over_search_pattern() {
        let text = "hello world";
        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // pattern 引数は search_pattern と無関係な "zzz" から構築する
        let pattern = build_pattern("zzz", false, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(
            results.len(),
            0,
            "pattern 引数（zzz）が尊重されるべきで、criteria.search_pattern（hello）から\
             再構築されてはならない: {:?}",
            results
        );
    }

    // ─── partial_failure_warning のテスト ───

    #[test]
    fn partial_failure_warning_lists_the_unreadable_pages() {
        assert_eq!(partial_failure_warning(&[]), None);
        assert_eq!(
            partial_failure_warning(&[2, 5]).as_deref(),
            Some("一部のページを読めませんでした（ページ 2, 5）。読めたページだけを検索しました")
        );
    }

    #[test]
    fn partial_failure_warning_shortens_a_long_page_list() {
        // 6 ページ以上は先頭 5 ページと残りの数にする
        assert_eq!(
            partial_failure_warning(&[1, 2, 3, 4, 5, 8, 9]).as_deref(),
            Some(
                "一部のページを読めませんでした（ページ 1, 2, 3, 4, 5 ほか 2 ページ）。読めたページだけを検索しました"
            )
        );
    }

    // ─── assemble_pages_text のテスト ───
    // pdf_oxide にページ単位で失敗する実PDFを食わせるのが難しいため、
    // ページ抽出をクロージャとして受け取る純粋関数に切り出してテストする。

    /// 途中ページが失敗しても、残りのページは抽出でき \x0C 区切り位置がずれないこと。
    /// 失敗ページは空文字列としてスロットを維持するため、
    /// 3ページ中2ページ目が失敗しても split('\x0C') の要素数は3のまま。
    #[test]
    fn assemble_pages_text_extracts_the_rest_after_a_middle_page_fails() {
        let result = assemble_pages_text(3, |page_idx| match page_idx {
            0 => Ok("page one".to_string()),
            1 => Err("boom".to_string()),
            2 => Ok("hello world".to_string()),
            _ => unreachable!(),
        });

        let (text, first_err) = result.expect("一部成功していればOkを返すべき");
        assert_eq!(text, "page one\x0C\x0Chello world");
        assert_eq!(
            first_err,
            Some("boom".to_string()),
            "最初の失敗理由も併せて返すこと"
        );
        let pages: Vec<&str> = text.split('\x0C').collect();
        assert_eq!(
            pages.len(),
            3,
            "失敗ページの分も \\x0C スロットが維持されること"
        );
        assert_eq!(pages[1], "", "失敗ページは空文字列として扱われること");
    }

    /// 全ページが失敗した場合は Err（最初の失敗理由）を返すこと。
    #[test]
    fn assemble_pages_text_returns_error_when_every_page_fails() {
        let result = assemble_pages_text(2, |page_idx| match page_idx {
            0 => Err("最初の失敗".to_string()),
            1 => Err("2番目の失敗".to_string()),
            _ => unreachable!(),
        });

        assert_eq!(result, Err("最初の失敗".to_string()));
    }

    /// 全ページ成功時は、従来の単純連結とバイト単位で同一であること（回帰ガード）。
    /// first_err も None であること。
    #[test]
    fn assemble_pages_text_all_success_matches_plain_join() {
        let result = assemble_pages_text(3, |page_idx| match page_idx {
            0 => Ok("p1".to_string()),
            1 => Ok("p2".to_string()),
            2 => Ok("p3".to_string()),
            _ => unreachable!(),
        });

        assert_eq!(result, Ok(("p1\x0Cp2\x0Cp3".to_string(), None)));
    }

    /// ページ数0の場合は空文字列・エラーなしを返すこと（境界値）。
    #[test]
    fn assemble_pages_text_zero_pages_returns_empty() {
        let result = assemble_pages_text(0, |_page_idx: usize| -> Result<String, String> {
            unreachable!("ページ数0ならクロージャは呼ばれないはず")
        });

        assert_eq!(result, Ok((String::new(), None)));
    }

    /// 先頭ページが失敗しても、\x0C スロットは維持されること（境界値）。
    #[test]
    fn assemble_pages_text_first_page_fails() {
        let result = assemble_pages_text(2, |page_idx| match page_idx {
            0 => Err("先頭失敗".to_string()),
            1 => Ok("p2".to_string()),
            _ => unreachable!(),
        });

        assert_eq!(
            result,
            Ok(("\x0Cp2".to_string(), Some("先頭失敗".to_string())))
        );
    }

    /// 末尾ページが失敗しても、\x0C スロットは維持されること（境界値）。
    #[test]
    fn assemble_pages_text_last_page_fails() {
        let result = assemble_pages_text(2, |page_idx| match page_idx {
            0 => Ok("p1".to_string()),
            1 => Err("末尾失敗".to_string()),
            _ => unreachable!(),
        });

        assert_eq!(
            result,
            Ok(("p1\x0C".to_string(), Some("末尾失敗".to_string())))
        );
    }

    /// 連続する複数ページが失敗しても、それぞれの \x0C スロットが維持されること（境界値）。
    #[test]
    fn assemble_pages_text_consecutive_pages_fail() {
        let result = assemble_pages_text(4, |page_idx| match page_idx {
            0 => Ok("p1".to_string()),
            1 => Err("2番目失敗".to_string()),
            2 => Err("3番目失敗".to_string()),
            3 => Ok("p4".to_string()),
            _ => unreachable!(),
        });

        assert_eq!(
            result,
            Ok((
                "p1\x0C\x0C\x0Cp4".to_string(),
                Some("2番目失敗".to_string())
            ))
        );
    }

    /// 失敗ページを挟んでも、後続ページの「ページN」表示が従来通りの番号を指すこと
    /// （search_pdf_text と組み合わせたエンドツーエンドの番号保持確認）。
    #[test]
    fn assemble_pages_text_keeps_page_numbers_after_a_failed_page() {
        let (text, _first_err) = assemble_pages_text(3, |page_idx| match page_idx {
            0 => Ok("nothing here".to_string()),
            1 => Err("抽出失敗".to_string()),
            2 => Ok("hello world".to_string()),
            _ => unreachable!(),
        })
        .unwrap();

        let criteria = SearchCriteria {
            search_pattern: "hello".to_string(),
            ..Default::default()
        };
        let pattern = build_pattern("hello", false, false, true).unwrap();

        let results = search_pdf_text(&text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].sheet_or_section, "ページ3",
            "失敗した2ページ目を挟んでも3ページ目の番号が正しく保たれること"
        );
    }

    // ─── resolve_extraction_result のテスト ───

    /// 実質的な内容があれば first_page_err の有無に関わらずそのまま返すこと。
    #[test]
    fn resolve_extraction_result_returns_content_as_is() {
        let result = resolve_extraction_result("hello world".to_string(), None);
        assert_eq!(result, Ok("hello world".to_string()));
    }

    /// 失敗なしで空白のみの場合は従来通り「スキャンPDF」と判定すること（回帰ガード）。
    #[test]
    fn resolve_extraction_result_blank_without_failure_is_scanned_pdf() {
        let result = resolve_extraction_result("   \n\t".to_string(), None);
        assert_eq!(result, Err("スキャンPDF（テキスト未検出）".to_string()));
    }

    /// 一部ページが失敗し、残った成功ページが空白のみだった場合、
    /// 「スキャンPDF」ではなく元の抽出失敗理由を優先して返すこと。
    /// これが本テストの核心（部分失敗＋白紙の誤表示修正）。
    #[test]
    fn resolve_extraction_result_prefers_failure_reason_over_scanned_pdf() {
        let result = resolve_extraction_result(
            "\x0C   ".to_string(),
            Some("PDF解析失敗: 抽出失敗".to_string()),
        );
        assert_eq!(
            result,
            Err("PDF解析失敗: 抽出失敗".to_string()),
            "スキャンPDFではなく元の抽出失敗理由が優先されること"
        );
    }

    /// 一部ページが失敗していても、残った成功ページに実質的な内容があれば
    /// 通常通り検索対象として扱うこと（失敗理由は握りつぶさずそのまま無視する）。
    #[test]
    fn resolve_extraction_result_partial_failure_with_content_is_searched() {
        let result = resolve_extraction_result(
            "hello world".to_string(),
            Some("PDF解析失敗: 抽出失敗".to_string()),
        );
        assert_eq!(result, Ok("hello world".to_string()));
    }

    /// 正規表現モードでは fuzzy パターン（`\s*` 挿入）が適用されないため、
    /// ページ単位に切り替える利点がない。逆に `^` `$` が「ページの先頭/末尾」に
    /// なってしまい行アンカーが壊れるので、行単位マッチを維持する。
    #[test]
    fn regex_mode_keeps_line_anchors_even_with_fuzzy() {
        let text = "利用者\n情報ＩＤ";
        let criteria = SearchCriteria {
            search_pattern: "^情報".to_string(),
            use_regex: true,
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        // use_regex=true なので build_fuzzy_pdf_pattern は build_pattern と同じ結果になる
        // （呼び出し側の実際の構築経路に揃えるため build_fuzzy_pdf_pattern を使う）
        let pattern = crate::matcher::build_fuzzy_pdf_pattern("^情報", true, false, true).unwrap();

        let results = search_pdf_text(text, "/path/test.pdf", "test.pdf", &criteria, &pattern);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].location, "行2");
    }
}

/// 1 ファイルのヒットの合計の上限（`hits.rs`）で、結果が途中で止まること。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    /// 3 行を 1 ページに描いた、最小構成の PDF
    fn write_pdf(path: &Path) {
        let content =
            "BT /F1 12 Tf 100 700 Td (hit-one) Tj 0 -30 Td (hit-two) Tj 0 -30 Td (hit-three) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
                .to_string(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len() + 1
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_string(),
        ];
        let mut out = "%PDF-1.4\n".to_string();
        let mut offsets = Vec::new();
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out += &format!("{} 0 obj\n{obj}\nendobj\n", i + 1);
        }
        let xref = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for offset in offsets {
            out += &format!("{offset:010} 00000 n \n");
        }
        out += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        );
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn hits_below_the_default_limit_are_all_returned_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pdf");
        write_pdf(&path);
        let pattern = Regex::new("hit-").unwrap();
        let (results, warnings) =
            search_pdf_file_with_warnings(&path, &SearchCriteria::default(), &pattern).unwrap();
        assert_eq!(results.len(), 3);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn hits_over_the_limit_are_omitted_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pdf");
        write_pdf(&path);
        let pattern = Regex::new("hit-").unwrap();
        // 行ごとに照合する場合と、ページ全体を照合する場合
        for pdf_fuzzy_whitespace in [false, true] {
            let criteria = SearchCriteria {
                pdf_fuzzy_whitespace,
                ..Default::default()
            };
            assert_cut_after(2, |limit| {
                search_pdf_with_limit(&path, &criteria, &pattern, limit).unwrap()
            });
        }
    }
}

/// 抽出する文字の合計の上限（S-24）。
#[cfg(test)]
mod text_limit_tests {
    use super::*;

    /// `pages` を順に返す。呼んだページ番号も返す
    fn assemble(pages: &[&str], max_bytes: usize) -> (String, Option<usize>, Vec<usize>) {
        let mut called = Vec::new();
        let (text, _, cut) = assemble_pages_text_with_limit(pages.len(), max_bytes, |i| {
            called.push(i);
            Ok(pages[i].to_string())
        })
        .unwrap();
        (text, cut, called)
    }

    #[test]
    fn extraction_continues_when_the_text_is_exactly_the_limit() {
        // 区切りも含めて 9 バイト
        let (text, cut, _) = assemble(&["aaaa", "bbbb", "cc"], 9);
        assert_eq!(text, "aaaa\x0Cbbbb\x0Ccc");
        assert_eq!(cut, None);
    }

    #[test]
    fn extraction_stops_after_the_page_that_exceeds_the_limit() {
        let (text, cut, called) = assemble(&["aaaa", "bbbb", "cc", "dd"], 8);
        assert_eq!(text, "aaaa\x0Cbbbb\x0C");
        assert_eq!(cut, Some(3));
        assert_eq!(called, [0, 1]);
    }

    #[test]
    fn exceeding_the_limit_on_the_last_page_is_not_a_cut() {
        let (text, cut, _) = assemble(&["aaaa", "bbbb"], 5);
        assert_eq!(text, "aaaa\x0Cbbbb");
        assert_eq!(cut, None);
    }

    /// ページごとに `texts` を 1 行描いた PDF
    fn write_pdf(path: &Path, texts: &[&str]) {
        let count = texts.len();
        let kids: Vec<String> = (0..count).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {count} >>",
                kids.join(" ")
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_string(),
        ];
        for (i, text) in texts.iter().enumerate() {
            let content = format!("BT /F1 12 Tf 100 700 Td ({text}) Tj ET");
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                5 + i * 2
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len() + 1
            ));
        }
        let mut out = "%PDF-1.4\n".to_string();
        let mut offsets = Vec::new();
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out += &format!("{} 0 obj\n{obj}\nendobj\n", i + 1);
        }
        let xref = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for offset in offsets {
            out += &format!("{offset:010} 00000 n \n");
        }
        out += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        );
        std::fs::write(path, out).unwrap();
    }

    const CUT_WARNING: &str =
        "抽出した文字が 1 ファイルの上限（64MB）を超えたため、ページ 2 以降を検索しませんでした";

    /// ヒットの（セクション, 本文）と警告
    type Found = (Vec<(String, String)>, Vec<String>);

    fn search(texts: &[&str], pattern: &str, text_limit: usize) -> Result<Found, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pdf");
        write_pdf(&path, texts);
        let pattern = Regex::new(pattern).unwrap();
        let (results, warnings) = search_pdf_with_limits(
            &path,
            &SearchCriteria::default(),
            &pattern,
            MAX_HIT_BYTES,
            text_limit,
        )?;
        let hits = results
            .into_iter()
            .map(|r| (r.sheet_or_section, r.full_value))
            .collect();
        Ok((hits, warnings))
    }

    #[test]
    fn a_cut_pdf_keeps_the_page_number_and_warns() {
        let (hits, warnings) = search(&["hit-one", "hit-two", "hit-three"], "hit-", 1).unwrap();
        assert_eq!(hits, [("ページ1".to_string(), "hit-one".to_string())]);
        assert_eq!(warnings, [CUT_WARNING]);
    }

    #[test]
    fn a_cut_pdf_without_hits_still_warns() {
        let (hits, warnings) = search(&["aaa", "hit-two"], "hit-", 1).unwrap();
        assert!(hits.is_empty(), "{hits:?}");
        assert_eq!(warnings, [CUT_WARNING]);
    }

    #[test]
    fn a_pdf_cut_after_blank_pages_is_not_reported_as_a_scanned_pdf() {
        let error = search(&[" ", "hit-two"], "hit-", 0).unwrap_err();
        assert_eq!(error, CUT_WARNING);
    }
}
