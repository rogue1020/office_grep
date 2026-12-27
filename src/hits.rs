//! 1 ファイルのヒットの合計に上限を設けて、結果を集める。
//!
//! どの形式のパーサーも、ヒットは [`HitList`] を通して結果に加える。多数のセルが同じ長い
//! 共有文字列を参照するファイルなどで、結果がメモリを使い切るのを防ぐ。検索全体の上限は
//! 設けず、1 ファイルごとに数える。

use std::path::Path;

use regex::Regex;

use crate::matcher::{MATCH_CONTEXT_CHARS, highlight_match};
use crate::result::{ItemType, MatchResult};

/// 1 ファイルの結果の大きさ（[`hit_bytes`]）の合計の上限。
pub(crate) const MAX_HIT_BYTES: usize = 256 * 1024 * 1024;

/// 上限を超えて省いたときの警告。
pub(crate) fn limit_warning() -> String {
    format!(
        "ヒットの合計が 1 ファイルの上限（{}MB）を超えたため、以降の結果を省きました",
        MAX_HIT_BYTES / (1024 * 1024)
    )
}

/// 結果 1 件の大きさ。`file_name` は後で検索フォルダからの相対パスに置き換わるので
/// （`ARCHITECTURE.md` DP-PARSER-4）、`file_path` と同じ長さとして数える。
fn hit_bytes(file_path: &str, texts: [&str; 4]) -> usize {
    texts
        .iter()
        .chain(&[file_path, file_path])
        .fold(size_of::<MatchResult>(), |sum, text| {
            sum.saturating_add(text.len())
        })
}

/// 1 ファイルのヒットの一覧。合計が上限を超えるヒットは加えない。
pub(crate) struct HitList {
    file_path: String,
    file_name: String,
    hits: Vec<MatchResult>,
    used: usize,
    limit: usize,
    /// 1 件以上省いた。以降は、残りに収まる小さいものも加えない
    full: bool,
}

impl HitList {
    pub(crate) fn new(path: &Path, limit: usize) -> Self {
        Self::with_names(
            path.to_string_lossy().into_owned(),
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            limit,
        )
    }

    pub(crate) fn with_names(file_path: String, file_name: String, limit: usize) -> Self {
        Self {
            file_path,
            file_name,
            hits: Vec::new(),
            used: 0,
            limit,
            full: false,
        }
    }

    /// 上限を超えて 1 件以上省いたか。真なら、以降の照合は要らない。
    pub(crate) fn is_full(&self) -> bool {
        self.full
    }

    /// [`highlight_match`] と同じ。満杯なら照合せずに `None` を返す。
    pub(crate) fn highlight(
        &self,
        text: &str,
        pattern: &Regex,
        ignore_width: bool,
    ) -> Option<String> {
        if self.full {
            return None;
        }
        highlight_match(text, pattern, ignore_width, MATCH_CONTEXT_CHARS)
    }

    /// ヒットを 1 件加える。文字列は、上限を判定してから複製する。
    ///
    /// 最初の 1 件は大きさによらず加える。0 件にすると、除外パターンの判定
    /// （`searcher.rs::search_file` の第 2 パス）が「ヒットなし」とみなすため。
    pub(crate) fn push(
        &mut self,
        sheet_or_section: impl AsRef<str> + Into<String>,
        location: impl AsRef<str> + Into<String>,
        item_type: ItemType,
        highlighted: String,
        full_value: impl AsRef<str> + Into<String>,
    ) {
        if self.full {
            return;
        }
        let size = hit_bytes(
            &self.file_path,
            [
                sheet_or_section.as_ref(),
                location.as_ref(),
                &highlighted,
                full_value.as_ref(),
            ],
        );
        let used = self.used.saturating_add(size);
        if used > self.limit && !self.hits.is_empty() {
            self.full = true;
            return;
        }
        self.used = used;
        self.hits.push(MatchResult {
            file_path: self.file_path.clone(),
            file_name: self.file_name.clone(),
            sheet_or_section: sheet_or_section.into(),
            location: location.into(),
            item_type,
            highlighted,
            full_value: full_value.into(),
            matched_terms: Vec::new(),
        });
    }

    /// 結果と、`warnings` に上限の警告（省いた場合だけ）を足したものを返す。
    pub(crate) fn into_results(self, mut warnings: Vec<String>) -> (Vec<MatchResult>, Vec<String>) {
        if self.full {
            warnings.push(limit_warning());
        }
        (self.hits, warnings)
    }
}

/// 各形式の「小さい上限で途中で止まる」テストの共通部分。
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    fn fields(results: &[MatchResult]) -> Vec<[&str; 6]> {
        results
            .iter()
            .map(|r| {
                [
                    r.file_path.as_str(),
                    &r.file_name,
                    &r.sheet_or_section,
                    &r.location,
                    &r.highlighted,
                    &r.full_value,
                ]
            })
            .collect()
    }

    /// テスト用の ZIP を作る
    pub(crate) fn write_zip(path: &Path, parts: &[(&str, &str)]) {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, body) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// `run(上限)` の結果が、先頭の `kept` 件がちょうど収まる上限ではその件数で止まり、
    /// 上限の警告が 1 件出ることを確かめる。
    pub(crate) fn assert_cut_after(
        kept: usize,
        run: impl Fn(usize) -> (Vec<MatchResult>, Vec<String>),
    ) {
        let (all, warnings) = run(MAX_HIT_BYTES);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(all.len() > kept, "省くヒットがない: {all:?}");
        let limit = all[..kept]
            .iter()
            .map(|r| {
                hit_bytes(
                    &r.file_path,
                    [
                        &r.sheet_or_section,
                        &r.location,
                        &r.highlighted,
                        &r.full_value,
                    ],
                )
            })
            .sum();
        let (cut, warnings) = run(limit);
        assert_eq!(fields(&cut), fields(&all[..kept]));
        assert_eq!(warnings, [limit_warning()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "/d/a.txt";

    /// 1 件の大きさ。全部の欄と、パス 2 回分と、構造体を数える
    fn size_of_hit(texts: [&str; 4]) -> usize {
        size_of::<MatchResult>() + PATH.len() * 2 + texts.iter().map(|t| t.len()).sum::<usize>()
    }

    /// `(sheet, location, highlighted, full_value)` を順に加える
    fn pushed(limit: usize, hits: &[[&str; 4]]) -> (Vec<String>, Vec<String>) {
        let mut list = HitList::new(Path::new(PATH), limit);
        for [sheet, location, highlighted, full_value] in hits {
            list.push(
                *sheet,
                *location,
                ItemType::Cell,
                highlighted.to_string(),
                *full_value,
            );
        }
        let (results, warnings) = list.into_results(Vec::new());
        (
            results.into_iter().map(|r| r.full_value).collect(),
            warnings,
        )
    }

    const A: [&str; 4] = ["sheet", "A1", "high", "first-value"];
    const B: [&str; 4] = ["s", "B22", "highlight", "second"];
    const SMALL: [&str; 4] = ["", "", "", "c"];

    #[test]
    fn hits_up_to_exactly_the_limit_are_kept_without_warning() {
        let (values, warnings) = pushed(size_of_hit(A) + size_of_hit(B), &[A, B]);
        assert_eq!(values, ["first-value", "second"]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn a_hit_one_byte_over_the_limit_is_omitted_with_one_warning() {
        let (values, warnings) = pushed(size_of_hit(A) + size_of_hit(B) - 1, &[A, B]);
        assert_eq!(values, ["first-value"]);
        assert_eq!(
            warnings,
            ["ヒットの合計が 1 ファイルの上限（256MB）を超えたため、以降の結果を省きました"]
        );
    }

    #[test]
    fn smaller_hits_after_the_first_omission_are_omitted_too() {
        let limit = size_of_hit(A) + size_of_hit(SMALL);
        assert!(size_of_hit(B) > size_of_hit(SMALL));
        let (values, warnings) = pushed(limit, &[A, B, SMALL]);
        assert_eq!(values, ["first-value"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn the_first_hit_is_kept_even_when_it_exceeds_the_limit() {
        let (values, warnings) = pushed(0, &[A]);
        assert_eq!(values, ["first-value"]);
        assert!(warnings.is_empty(), "{warnings:?}");

        let (values, warnings) = pushed(0, &[A, SMALL]);
        assert_eq!(values, ["first-value"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn every_field_both_paths_and_the_struct_are_counted() {
        // どれか 1 つの欄を数え落とすと、1 バイト足りない上限でも 2 件目が入る
        for field in 0..4 {
            let mut second = ["", "", "", ""];
            second[field] = "0123456789";
            let exact = size_of_hit(A) + size_of::<MatchResult>() + PATH.len() * 2 + 10;
            assert_eq!(pushed(exact, &[A, second]).0.len(), 2, "欄 {field}");
            assert_eq!(pushed(exact - 1, &[A, second]).0.len(), 1, "欄 {field}");
        }
    }

    #[test]
    fn highlight_stops_matching_only_after_an_omission() {
        let pattern = Regex::new("x").unwrap();
        let mut list = HitList::new(Path::new(PATH), 0);
        let push = |list: &mut HitList| list.push("s", "l", ItemType::Cell, "h".to_string(), "v");
        push(&mut list);
        assert!(!list.is_full());
        assert!(list.highlight("x", &pattern, false).is_some());
        push(&mut list);
        assert!(list.is_full());
        assert!(list.highlight("x", &pattern, false).is_none());
    }
}
