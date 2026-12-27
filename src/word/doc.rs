use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::result::MatchResult;

/// .doc ファイルを検索する
/// Windows COM 経由での実装（Word インストール必須）
/// 現バージョンでは未実装。対象ファイルはスキップされる。
pub fn search_doc_file(
    _file_path: &Path,
    _criteria: &SearchCriteria,
    _pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    // NOTE: .doc は意図的な対象外（COM不採用確定 — AV誤検知リスク＋ポータブル性を優先）
    Err("未対応形式（.doc COM自動化未実装）".to_string())
}

pub(crate) struct DocParser;

impl crate::parser_registry::FileSearcher for DocParser {
    fn extensions(&self) -> &[&'static str] {
        &["doc"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::LegacyUnsupported
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_doc_file(path, criteria, pattern).map(|results| (results, Vec::new()))
    }
}
