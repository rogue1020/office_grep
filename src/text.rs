use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{UTF_16BE, UTF_16LE};
use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::matcher::{MATCH_CONTEXT_CHARS, highlight_match};
use crate::result::{ItemType, MatchResult};

/// ファイルのバイト列から文字コードを推定してデコードする
pub(crate) fn decode_bytes(bytes: &[u8]) -> String {
    // UTF-16 BOM は chardetng の検出対象外のため手動判定を維持する
    if bytes.starts_with(b"\xFF\xFE") {
        let (s, _, _) = UTF_16LE.decode(bytes);
        return s.into_owned();
    }
    if bytes.starts_with(b"\xFE\xFF") {
        let (s, _, _) = UTF_16BE.decode(bytes);
        return s.into_owned();
    }

    // UTF-8（BOM付き含む）・Shift-JIS・EUC-JP 等は chardetng に委ねる
    // allow_utf8=true により有効な UTF-8 は UTF-8 として検出される
    // UTF-8 BOM は encoding_rs の decode() が自動的に strip する
    let mut det = EncodingDetector::new(Iso2022JpDetection::Allow);
    det.feed(bytes, true);
    let enc = det.guess(None, Utf8Detection::Allow); // tld=None（ローカルファイル）
    let (s, _, _) = enc.decode(bytes);
    s.into_owned()
}

/// テキスト系ファイルを行単位で検索する
pub fn search_text_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    let mut results = Vec::new();
    let fname = file_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let bytes =
        std::fs::read(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;

    let content = decode_bytes(&bytes);

    for (line_no, line) in content.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        if let Some(h) =
            highlight_match(line, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
        {
            results.push(MatchResult {
                file_path: file_path.to_string_lossy().into_owned(),
                file_name: fname.clone(),
                sheet_or_section: "-".to_string(),
                location: format!("{}行", line_no + 1),
                item_type: ItemType::TextLine,
                highlighted: h,
                full_value: line.to_string(),
                matched_terms: Vec::new(),
            });
        }
    }

    Ok(results)
}

pub(crate) struct TextParser;

impl crate::parser_registry::FileSearcher for TextParser {
    fn extensions(&self) -> &[&'static str] {
        &["txt", "md", "markdown", "log", "csv"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Text
    }
    fn search(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<Vec<crate::result::MatchResult>, String> {
        search_text_file(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // UTF-8（BOMなし）は正しくデコードされる
    #[test]
    fn decode_utf8_no_bom() {
        let bytes = "こんにちは".as_bytes();
        assert_eq!(decode_bytes(bytes), "こんにちは");
    }

    // UTF-8 BOM 付きは BOM が除去されてデコードされる
    #[test]
    fn decode_utf8_with_bom() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("hello".as_bytes());
        assert_eq!(decode_bytes(&bytes), "hello");
    }

    // UTF-16LE BOM 付きは正しくデコードされる
    #[test]
    fn decode_utf16le_with_bom() {
        // "AB" を UTF-16LE でエンコード（BOM付き）
        let bytes: Vec<u8> = vec![0xFF, 0xFE, 0x41, 0x00, 0x42, 0x00];
        assert_eq!(decode_bytes(&bytes), "AB");
    }

    // UTF-16BE BOM 付きは正しくデコードされる
    #[test]
    fn decode_utf16be_with_bom() {
        // "AB" を UTF-16BE でエンコード（BOM付き）
        let bytes: Vec<u8> = vec![0xFE, 0xFF, 0x00, 0x41, 0x00, 0x42];
        assert_eq!(decode_bytes(&bytes), "AB");
    }

    // Shift-JIS は正しくデコードされる（chardetng が推定）
    #[test]
    fn decode_shift_jis() {
        // "テスト" を Shift-JIS でエンコード
        let bytes: Vec<u8> = vec![0x83, 0x65, 0x83, 0x58, 0x83, 0x67];
        assert_eq!(decode_bytes(&bytes), "テスト");
    }

    // 空バイト列は空文字列を返す
    #[test]
    fn decode_empty_bytes() {
        assert_eq!(decode_bytes(&[]), "");
    }
}
