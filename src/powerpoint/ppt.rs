use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::result::MatchResult;

/// .ppt ファイルを検索する
/// Windows COM 経由での実装（PowerPoint インストール必須）
/// 現バージョンでは未実装。対象ファイルはスキップされる。
pub fn search_ppt_file(
    _file_path: &Path,
    _criteria: &SearchCriteria,
    _pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    // NOTE: .ppt は意図的な対象外（COM不採用確定 — AV誤検知リスク＋ポータブル性を優先）
    Err("未対応形式（.ppt COM自動化未実装）".to_string())
}

pub(crate) struct PptParser;

impl crate::parser_registry::FileSearcher for PptParser {
    fn extensions(&self) -> &[&'static str] {
        &["ppt"]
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
        search_ppt_file(path, criteria, pattern).map(|results| (results, Vec::new()))
    }
}
