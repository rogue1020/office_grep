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

    // ESC を含まない正しい UTF-8 なら、判定器の答えは UTF-8（か、同じ結果になる ASCII）に決まる。
    // ESC を含むものは ISO-2022-JP の可能性があるので、判定器に任せる
    if !bytes.contains(&0x1b)
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        // encoding_rs の decode() と同じく、BOM は 1 つだけ除く
        return s.strip_prefix('\u{feff}').unwrap_or(s).to_owned();
    }
    decode_detected(bytes)
}

/// 判定器で文字コードを推定してデコードする。UTF-16 の BOM は呼び出し側で処理しておく
fn decode_detected(bytes: &[u8]) -> String {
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

    // ASCII だけの本文はそのまま返す
    #[test]
    fn decode_ascii() {
        assert_eq!(
            decode_bytes(b"plain ascii\r\nline2"),
            "plain ascii\r\nline2"
        );
    }

    // ISO-2022-JP は全バイトが ASCII の範囲なので、UTF-8 としても正しい。ESC を含むので判定器が扱う
    #[test]
    fn decode_iso_2022_jp() {
        assert_eq!(decode_bytes(b"\x1b$B%F%9%H\x1b(B abc"), "テスト abc");
    }

    // UTF-8 BOM は 1 つだけ除く。2 つ目は本文の文字
    #[test]
    fn decode_utf8_removes_only_one_bom() {
        assert_eq!(decode_bytes("\u{feff}\u{feff}あ".as_bytes()), "\u{feff}あ");
    }

    // 末尾が文字の途中で切れた UTF-8 は、判定器の結果と同じ
    #[test]
    fn decode_truncated_utf8_is_left_to_the_detector() {
        let bytes = &"日本語の文章です。日本語の文章です".as_bytes()[..50];
        assert!(std::str::from_utf8(bytes).is_err());
        assert_eq!(decode_bytes(bytes), decode_detected(bytes));
    }

    // 空バイト列は空文字列を返す
    #[test]
    fn decode_empty_bytes() {
        assert_eq!(decode_bytes(&[]), "");
    }
}

/// 判定器を通さない分岐が、判定器だけの結果と変わらないこと
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::prelude::*;

    /// 正しい UTF-8 になりやすい断片と、そうでないバイト列を混ぜた入力
    fn bytes() -> impl Strategy<Value = Vec<u8>> {
        let piece = prop_oneof![
            any::<String>().prop_map(String::into_bytes),
            "[ -~\r\n\t]{0,16}".prop_map(String::into_bytes),
            "[ぁ-ん亜-腕a-z é€]{0,8}".prop_map(String::into_bytes),
            prop::collection::vec(any::<u8>(), 0..8),
            Just(b"\xEF\xBB\xBF".to_vec()),
            Just(b"\x1b$B".to_vec()),
            Just(b"\x1b(B".to_vec()),
            Just(vec![0]),
        ];
        prop::collection::vec(piece, 0..6).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #[test]
        fn utf8_shortcut_matches_the_detector(bytes in bytes()) {
            // UTF-16 の BOM は、どちらの分岐より前に処理する
            prop_assume!(!bytes.starts_with(b"\xFF\xFE") && !bytes.starts_with(b"\xFE\xFF"));
            prop_assert_eq!(decode_bytes(&bytes), decode_detected(&bytes));
        }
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
