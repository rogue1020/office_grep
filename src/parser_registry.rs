use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::file_format::FileFormat;
use crate::hits::MAX_HIT_BYTES;
use crate::result::MatchResult;
use crate::searcher::FileSearchError;

/// ファイル形式ごとの検索実装を抽象化する trait。
/// 新形式の追加は `all_parsers()` への登録のみで完結する。
///
/// `extensions()` が拡張子の単一の真実源であり、`FileFormat` の分類は
/// `format()` から導出される（`format_of()` 参照）。
pub(crate) trait FileSearcher: Send + Sync {
    fn extensions(&self) -> &[&'static str];
    /// このパーサーが担当するファイル形式の分類。
    /// 検索対象フィルタ（`searcher::is_target_extension`）と件数集計で使う。
    /// trait メソッドにしているのは、フォーマット分類をパーサー実装の隣に置くため。
    fn format(&self) -> FileFormat;
    /// ファイルを検索し、結果と警告（スキップ一覧に載る）を返す。
    ///
    /// 警告は、読めなかったページやパート（`ARCHITECTURE.md` DP-PDF-4・DP-PARSER-16）と、
    /// ヒットの合計の上限（同 DP-PARSER-21）を伝える。警告を捨てる実装を書き忘れで
    /// 作れないように、既定の実装は持たない。
    fn search_with_warnings(
        &self,
        path: &Path,
        criteria: &SearchCriteria,
        pattern: &Regex,
    ) -> Result<(Vec<MatchResult>, Vec<String>), String>;
}

/// 全パーサーの登録配列。新形式追加時はここに1行追加するだけでよい。
fn all_parsers() -> &'static [&'static dyn FileSearcher] {
    use crate::excel::xls::ExcelXlsParser;
    use crate::excel::xlsx::ExcelXlsxParser;
    use crate::odf::odp::OdpParser;
    use crate::odf::ods::OdsParser;
    use crate::odf::odt::OdtParser;
    use crate::pdf::PdfParser;
    use crate::powerpoint::ppt::PptParser;
    use crate::powerpoint::pptx::PptxParser;
    use crate::text::TextParser;
    use crate::word::doc::DocParser;
    use crate::word::docx::DocxParser;

    static PARSERS: &[&dyn FileSearcher] = &[
        &ExcelXlsxParser,
        &ExcelXlsParser,
        &DocxParser,
        &DocParser,
        &OdtParser,
        &OdsParser,
        &OdpParser,
        &PptxParser,
        &PptParser,
        &PdfParser,
        &TextParser,
    ];
    PARSERS
}

/// 拡張子（ドットなし・小文字）を担当するパーサーを探す。
/// 拡張子の探索点をこの1関数に集約している（`format_of` と `dispatch` の乖離防止）。
fn parser_for(ext: &str) -> Option<&'static dyn FileSearcher> {
    all_parsers()
        .iter()
        .copied()
        .find(|p| p.extensions().contains(&ext))
}

/// 拡張子（ドットなし・小文字）から `FileFormat` を解決する。
/// 未登録の拡張子は `None`（未知拡張子としてテキスト自動判定に回る）。
pub(crate) fn format_of(ext: &str) -> Option<FileFormat> {
    parser_for(ext).map(|p| p.format())
}

/// パスから拡張子キー（ドットなし・小文字）を作る。
/// `format_of()` / `dispatch()` に渡すキーの作り方をここに集約する。
pub(crate) fn ext_key(path: &std::path::Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

/// `dispatch()` に渡す「照合するパターン」の組。
///
/// パターンが `dispatch()` の引数 `pattern`（通常版）と `criteria.search_pattern`
/// （PDF の fuzzy 変換用生文字列）の2経路に分かれていたことが DP-PDF-5 の根本原因
/// だった（詳細: `ARCHITECTURE.md` DP-PDF-5）。fuzzy 変換は呼び出し側
/// （`searcher.rs::compile_patterns`）の責務とし、`dispatch()` には
/// 「通常版 + PDF 版」の組で渡すことで単一経路にする。
/// PDF 以外の 11 パーサーは `general` のみを使う（`FileSearcher` trait は無変更）。
pub(crate) struct PatternSet<'a> {
    pub(crate) general: &'a Regex,
    pub(crate) pdf: &'a Regex,
}

/// `PatternSet` の所有版。`searcher.rs::compile_patterns` はコンパイル直後の
/// `Regex` を所有する必要があり、`file_not_contains` 用のもう1組も含めて
/// `general`/`pdf` を常に対で保持させる（DP-PDF-5）。
///
/// これにより `general` はあるが `pdf` が無い、という不整合な組み合わせを
/// 型で作れなくする。以前は `searcher.rs::search_file` 側で
/// `pdf_file_not_contains_pattern.unwrap_or(excl_pat)` という形で
/// 「片方が欠けたら通常版で代用する」フォールバックを書いていたが、これは
/// 対で管理すべき値を独立した2つの `Option` で持っていたことの症状であり、
/// 不変条件を型で保つことで不要にする。
#[derive(Clone)]
pub(crate) struct OwnedPatternSet {
    pub(crate) general: Regex,
    pub(crate) pdf: Regex,
}

impl OwnedPatternSet {
    pub(crate) fn as_ref(&self) -> PatternSet<'_> {
        PatternSet {
            general: &self.general,
            pdf: &self.pdf,
        }
    }
}

/// 拡張子に対応するパーサーを選択して検索を実行する。
/// 未知拡張子はバイナリ判定を経てテキスト検索にフォールバックする。
pub(crate) fn dispatch(
    ext: &str,
    path: &Path,
    criteria: &SearchCriteria,
    patterns: &PatternSet<'_>,
) -> Result<Vec<MatchResult>, FileSearchError> {
    dispatch_with_warnings(ext, path, criteria, patterns).map(|(results, _)| results)
}

/// [`dispatch`] に加え、パーサーの警告（[`FileSearcher::search_with_warnings`]）を返す。
pub(crate) fn dispatch_with_warnings(
    ext: &str,
    path: &Path,
    criteria: &SearchCriteria,
    patterns: &PatternSet<'_>,
) -> Result<(Vec<MatchResult>, Vec<String>), FileSearchError> {
    dispatch_with_fallback_limit(ext, path, criteria, patterns, MAX_HIT_BYTES)
}

/// [`dispatch_with_warnings`] の本体。`fallback_limit` は未知拡張子のテキスト検索の
/// ヒットの上限で、テストで小さい値を渡せるように引数で受ける。登録済みのパーサーの
/// 上限は変えない。
fn dispatch_with_fallback_limit(
    ext: &str,
    path: &Path,
    criteria: &SearchCriteria,
    patterns: &PatternSet<'_>,
    fallback_limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), FileSearchError> {
    match parser_for(ext) {
        Some(parser) => {
            let pattern = if parser.format() == crate::file_format::FileFormat::Pdf {
                patterns.pdf
            } else {
                patterns.general
            };
            parser
                .search_with_warnings(path, criteria, pattern)
                .map_err(FileSearchError::Skipped)
        }
        None => {
            // 未知拡張子: 先頭512バイトにNULLバイトがあればバイナリ判定
            binary_or_text_fallback(path, criteria, patterns.general, fallback_limit)
        }
    }
}

/// 未知拡張子の中身判定でバイナリとしたときの理由（`SearchMsg::NotTarget` に載る）
pub(crate) const BINARY_CONTENT_REASON: &str = "バイナリファイル（テキスト検索対象外）";

/// 先頭 512 バイトだけを読み、バイナリかどうかを判定する（S-13: 全体は読まない）。
///
/// NUL を含めばバイナリ。ただし BOM 付き UTF-16 は ASCII 部分が必ず NUL を含むが
/// `decode_bytes()` で読めるので除く。UTF-32LE BOM（FF FE 00 00）は UTF-16LE として
/// 化けるので除かない（DP-PARSER-12）
pub(crate) fn head_looks_binary(path: &Path) -> std::io::Result<bool> {
    use std::io::Read as _;
    let mut buf = [0u8; 512];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut buf))?;
    let head = &buf[..n];
    let utf16_bom = (head.starts_with(b"\xFF\xFE") && !head.starts_with(b"\xFF\xFE\x00\x00"))
        || head.starts_with(b"\xFE\xFF");
    Ok(!utf16_bom && head.contains(&0u8))
}

fn binary_or_text_fallback(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), FileSearchError> {
    let is_binary = head_looks_binary(path)
        .map_err(|e| FileSearchError::Skipped(format!("ファイルを開けませんでした: {}", e)))?;
    if is_binary {
        return Err(FileSearchError::Binary(BINARY_CONTENT_REASON.to_string()));
    }
    crate::text::search_text_with_limit(path, criteria, pattern, limit)
        .map_err(FileSearchError::Skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── 構造ガード（拡張子レジストリの不変条件）───────────────

    #[test]
    fn every_registered_extension_resolves_to_a_format() {
        // extensions() に登録された拡張子は必ず format_of() で解決できること。
        //
        // 現在の format_of() は all_parsers() を走査する実装なので、このテストは
        // 構造上必ず通る。価値があるのは format_of() が独立した索引を持ったとき
        // （設計書が YAGNI で見送った OnceLock<HashMap> キャッシュ等）で、
        // 索引と extensions() の乖離＝拡張子の二重管理の再発をここで検出する。
        for parser in all_parsers() {
            for ext in parser.extensions() {
                assert!(
                    format_of(ext).is_some(),
                    "{ext} が format_of で解決できない"
                );
            }
        }
    }

    #[test]
    fn no_duplicate_extensions_across_parsers() {
        // dispatch() は先勝ちで走査するため、重複登録は後段パーサーを黙って無効化する
        let mut seen = std::collections::HashSet::new();
        for parser in all_parsers() {
            for ext in parser.extensions() {
                assert!(
                    seen.insert(*ext),
                    "拡張子 {ext} が複数のパーサーに登録されている"
                );
            }
        }
    }

    #[test]
    fn extensions_are_lowercase_without_dot() {
        // searcher.rs は小文字化した拡張子をドットなしで渡す
        for parser in all_parsers() {
            for ext in parser.extensions() {
                assert!(!ext.starts_with('.'), "{ext} にドットが含まれている");
                assert_eq!(*ext, ext.to_lowercase(), "{ext} が小文字でない");
            }
        }
    }

    // ─── format_of（file_format.rs から移設）─────────────────

    #[test]
    fn excel_extensions() {
        // "ods" は ODF カテゴリ判定の砦の一つ（もう一つは word_extensions の "odt"、
        // PowerPoint 側は odp_extension_is_powerpoint）。この配列から外すと
        // ODF summary バグの再発を検出できなくなる
        for ext in &["xlsx", "xlsm", "xls", "ods"] {
            assert_eq!(
                format_of(ext),
                Some(FileFormat::Excel),
                "{ext} は Excel のはず"
            );
        }
    }

    #[test]
    fn word_extensions() {
        assert_eq!(format_of("docx"), Some(FileFormat::Word));
        // "odt" は ODF カテゴリ判定の砦の一つ（excel_extensions の "ods" 参照）
        assert_eq!(format_of("odt"), Some(FileFormat::Word));
    }

    #[test]
    fn legacy_unsupported() {
        assert_eq!(format_of("doc"), Some(FileFormat::LegacyUnsupported));
        assert_eq!(format_of("ppt"), Some(FileFormat::LegacyUnsupported));
    }

    #[test]
    fn unknown_extension_is_none() {
        assert_eq!(format_of("exe"), None);
        assert_eq!(format_of("rs"), None);
        assert_eq!(format_of(""), None);
    }

    #[test]
    fn odp_extension_is_powerpoint() {
        // ODF ファイルが正しいカテゴリに分類されるか（summary バグ修正の確認）。
        // ods/odt は excel_extensions()/word_extensions() で既に検証済みなので、
        // ここでは新規情報である odp のみを見る。
        assert_eq!(format_of("odp"), Some(FileFormat::PowerPoint));
    }

    #[test]
    fn ooxml_macro_and_template_variants_are_recognized() {
        // マクロ有効・テンプレート・ショー形式は中身が対応済み形式と同一の OOXML
        for ext in &["docm", "dotx", "dotm"] {
            assert_eq!(
                format_of(ext),
                Some(FileFormat::Word),
                "{ext} は Word のはず"
            );
        }
        for ext in &["xltx", "xltm"] {
            assert_eq!(
                format_of(ext),
                Some(FileFormat::Excel),
                "{ext} は Excel のはず"
            );
        }
        for ext in &["ppsm", "potx", "potm"] {
            assert_eq!(
                format_of(ext),
                Some(FileFormat::PowerPoint),
                "{ext} は PowerPoint のはず"
            );
        }
    }

    #[test]
    fn xlsb_remains_unsupported() {
        // .xlsb は中身が BIFF12 バイナリのため拡張子追加では動かない（意図的な対象外）
        assert_eq!(format_of("xlsb"), None);
    }
}

/// 未知拡張子のテキスト検索でも、上限の警告が呼び出し元まで届くこと。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    #[test]
    fn unknown_extension_text_hits_report_the_limit_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.unknownext");
        std::fs::write(&path, "hit-one\nhit-two\nhit-three\n").unwrap();
        let pattern = Regex::new("hit-").unwrap();
        let patterns = PatternSet {
            general: &pattern,
            pdf: &pattern,
        };
        assert_cut_after(2, |limit| {
            dispatch_with_fallback_limit(
                "unknownext",
                &path,
                &SearchCriteria::default(),
                &patterns,
                limit,
            )
            .unwrap_or_else(|_| panic!("検索に失敗した"))
        });
    }
}
