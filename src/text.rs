use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{UTF_16BE, UTF_16LE};
use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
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
    search_text_file_with_warnings(file_path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_text_file`] と同じ検索に加え、結果を省いたときの警告を返す。
pub fn search_text_file_with_warnings(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_text_with_limit(file_path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_text_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように
/// 引数で受ける。
pub(crate) fn search_text_with_limit(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut hits = HitList::new(file_path, limit);

    let bytes =
        std::fs::read(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;

    let content = decode_bytes(&bytes);

    for (line_no, line) in content.lines().enumerate() {
        if hits.is_full() {
            break;
        }
        if line.is_empty() {
            continue;
        }
        if let Some(h) = hits.highlight(line, pattern, criteria.ignore_width()) {
            hits.push(
                "-",
                format!("{}行", line_no + 1),
                ItemType::TextLine,
                h,
                line,
            );
        }
    }

    Ok(hits.into_results(Vec::new()))
}

pub(crate) struct TextParser;

impl crate::parser_registry::FileSearcher for TextParser {
    fn extensions(&self) -> &[&'static str] {
        &["txt", "md", "markdown", "log", "csv"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Text
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_text_file_with_warnings(path, criteria, pattern)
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

/// 1 ファイルのヒットの合計の上限（`hits.rs`）で、結果が途中で止まること。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    #[test]
    fn hits_below_the_default_limit_are_all_returned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "hit-one\nother\nhit-two\n").unwrap();
        let pattern = Regex::new("hit-").unwrap();
        let results = search_text_file(&path, &SearchCriteria::default(), &pattern).unwrap();
        let locations: Vec<_> = results.iter().map(|r| r.location.as_str()).collect();
        assert_eq!(locations, ["1行", "3行"]);
    }

    #[test]
    fn hits_over_the_limit_are_omitted_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "hit-one\nhit-two\nhit-three\n").unwrap();
        let pattern = Regex::new("hit-").unwrap();
        assert_cut_after(2, |limit| {
            search_text_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
        });
    }
}
