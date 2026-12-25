//! 表計算の日付セルを、画面に近い書き方の文字列にする（.xls / .xlsx 共通）。
//!
//! 日付・時刻の書式が付いた数値セルは、格納値（シリアル値）ではなくこの候補で照合する
//! （`ARCHITECTURE.md` DP-PARSER-14）。

use std::borrow::Cow;

/// シリアル値を照合用の文字列の候補にする。先頭が表示に使う書き方。
///
/// 日付の範囲外の値（負の値・非有限の値・9999/12/31 より後）は `None`
/// （呼び出し側は格納値で照合する）。
pub fn date_texts(serial: f64, is_1904: bool) -> Option<Vec<String>> {
    use calamine::{ExcelDateTime, ExcelDateTimeType};
    use chrono::{Datelike, Timelike};

    // Excel が日付として表示できるのは 9999/12/31（1900 年基準で 2958465）まで
    const LAST_DAY_1900: f64 = 2958465.0;
    let last_day = if is_1904 {
        LAST_DAY_1900 - 1462.0
    } else {
        LAST_DAY_1900
    };
    if !serial.is_finite() || serial < 0.0 || serial >= last_day + 1.0 {
        return None;
    }
    // 1900 年のうるう年バグ・1904 年基準の扱いは calamine と揃える
    let dt = ExcelDateTime::new(serial, ExcelDateTimeType::DateTime, is_1904).as_datetime()?;
    let (hh, mm, ss) = (dt.hour(), dt.minute(), dt.second());
    let time = |pad: bool| match (pad, ss) {
        (false, 0) => format!("{hh}:{mm:02}"),
        (false, _) => format!("{hh}:{mm:02}:{ss:02}"),
        (true, 0) => format!("{hh:02}:{mm:02}"),
        (true, _) => format!("{hh:02}:{mm:02}:{ss:02}"),
    };
    // 整数部が 0 の値は時刻だけの値（日付部分は Excel 上も表示されない）
    if serial < 1.0 {
        let (short, padded) = (time(false), time(true));
        return Some(if short == padded {
            vec![short]
        } else {
            vec![short, padded]
        });
    }
    let (y, m, d) = (dt.year(), dt.month(), dt.day());
    let mut texts = vec![
        format!("{y}/{m}/{d}"),
        format!("{y}/{m:02}/{d:02}"),
        format!("{y}年{m}月{d}日"),
    ];
    if (hh, mm, ss) != (0, 0, 0) {
        let (short, padded) = (time(false), time(true));
        texts[0] = format!("{} {short}", texts[0]);
        texts[1] = format!("{} {padded}", texts[1]);
        texts[2] = format!("{} {short}", texts[2]);
    }
    Some(texts)
}

/// 候補を順に照合し、最初にヒットした候補の `(ハイライト, 全文)` を返す。
///
/// 全文には一致した書き方を出す（`2026年4月1日` で検索したら全文も `2026年4月1日`）。
pub fn first_match<T: AsRef<str>>(
    texts: Vec<T>,
    pattern: &regex::Regex,
    ignore_width: bool,
) -> Option<(String, T)> {
    texts.into_iter().find_map(|t| {
        crate::matcher::highlight_match(
            t.as_ref(),
            pattern,
            ignore_width,
            crate::matcher::MATCH_CONTEXT_CHARS,
        )
        .map(|h| (h, t))
    })
}

/// セルの照合候補。日付セルは [`date_texts`]、範囲外の日付と日付以外は格納値そのもの。
///
/// 格納値は複製せずに借用で返す（共有文字列は長くなりうるので、照合のたびに複製しない）。
pub fn cell_texts(stored: &str, is_date: bool, is_1904: bool) -> Vec<Cow<'_, str>> {
    if is_date
        && let Ok(serial) = stored.trim().parse::<f64>()
        && let Some(texts) = date_texts(serial, is_1904)
    {
        return texts.into_iter().map(Cow::Owned).collect();
    }
    vec![Cow::Borrowed(stored)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_texts_borrows_the_stored_value_unless_it_is_a_date() {
        for is_date in [false, true] {
            // 日付の範囲外の値は、日付の書式でも格納値のまま照合する
            let texts = cell_texts("-1", is_date, false);
            assert!(
                matches!(texts[..], [Cow::Borrowed("-1")]),
                "is_date={is_date}: {texts:?}"
            );
        }
    }

    #[test]
    fn date_only_serial_gives_slash_padded_and_kanji_forms() {
        // 2026/04/01 は 1900 年基準で 46113
        assert_eq!(
            date_texts(46113.0, false),
            Some(vec![
                "2026/4/1".to_string(),
                "2026/04/01".to_string(),
                "2026年4月1日".to_string(),
            ])
        );
    }

    #[test]
    fn date_time_serial_appends_the_time() {
        // 0.375 日 = 9:00
        assert_eq!(
            date_texts(46113.375, false),
            Some(vec![
                "2026/4/1 9:00".to_string(),
                "2026/04/01 09:00".to_string(),
                "2026年4月1日 9:00".to_string(),
            ])
        );
    }

    #[test]
    fn time_only_serial_gives_only_the_time() {
        // 整数部が 0 の値は時刻だけ（日付部分の 1899/12/31 などは出さない）。
        // 日時と同じくゼロ埋めの候補も持つ。同じ書き方になる時刻は 1 つにする
        assert_eq!(
            date_texts(0.375, false),
            Some(vec!["9:00".to_string(), "09:00".to_string()])
        );
        assert_eq!(
            date_texts(10.0 / 24.0, false),
            Some(vec!["10:00".to_string()])
        );
    }

    #[test]
    fn seconds_are_shown_only_when_not_zero() {
        // 9:00:15 = (9*3600 + 15) / 86400
        let serial = (9.0 * 3600.0 + 15.0) / 86400.0;
        assert_eq!(
            date_texts(serial, false),
            Some(vec!["9:00:15".to_string(), "09:00:15".to_string()])
        );
    }

    #[test]
    fn serial_after_9999_12_31_is_not_a_date() {
        // Excel の日付の上限は 9999/12/31（2958465）。それより後は表示できない
        assert_eq!(
            date_texts(2958465.0, false).map(|t| t[0].clone()),
            Some("9999/12/31".to_string())
        );
        assert_eq!(date_texts(2958466.0, false), None);
        // 1904 年基準では上限のシリアル値が 1462 小さい
        assert_eq!(
            date_texts(2958465.0 - 1462.0, true).map(|t| t[0].clone()),
            Some("9999/12/31".to_string())
        );
        assert_eq!(date_texts(2958466.0 - 1462.0, true), None);
    }

    #[test]
    fn serial_of_a_1904_workbook_is_shifted_by_1462_days() {
        assert_eq!(
            date_texts(46113.0 - 1462.0, true).map(|t| t[0].clone()),
            Some("2026/4/1".to_string())
        );
    }

    #[test]
    fn negative_or_non_finite_serial_is_not_a_date() {
        // Excel は負の日付を表示できない。呼び出し側は格納値で照合する
        assert_eq!(date_texts(-1.0, false), None);
        assert_eq!(date_texts(f64::NAN, false), None);
    }
}
