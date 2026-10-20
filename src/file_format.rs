/// OfficeGrep が扱うファイルフォーマット分類
///
/// 拡張子との対応は `parser_registry::format_of()` が解決する。
/// 拡張子の定義は各パーサーの `FileSearcher::extensions()` が単一の真実源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileFormat {
    Excel,
    Word,
    PowerPoint,
    Pdf,
    Text,
    /// .doc / .ppt：COM 非実装のため検索不可
    LegacyUnsupported,
}
