//! 全角半角 distinguish_width の統合テスト

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};

use office_grep::criteria::SearchCriteria;
use office_grep::searcher::{SearchMsg, start_search};

use crate::common::make_temp_txt;

fn run_search(folder: PathBuf, pattern: &str, distinguish_width: bool) -> Vec<String> {
    let criteria = SearchCriteria {
        folder_path: folder,
        search_pattern: pattern.to_string(),
        distinguish_width,
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut results = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value.clone()),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    results
}

#[test]
fn fullwidth_pattern_matches_halfwidth_content() {
    // 全角パターンで半角テキストを検索できる（区別しない）
    let (dir, _) = make_temp_txt("hello world");
    let results = run_search(dir.path().to_path_buf(), "ｈｅｌｌｏ", false);
    assert_eq!(results.len(), 1, "全角パターンが半角テキストにヒットする");
}

#[test]
fn halfwidth_pattern_matches_fullwidth_content() {
    // 半角パターンで全角テキストを検索できる（区別しない）
    let (dir, _) = make_temp_txt("ｈｅｌｌｏ ｗｏｒｌｄ");
    let results = run_search(dir.path().to_path_buf(), "hello", false);
    assert_eq!(results.len(), 1, "半角パターンが全角テキストにヒットする");
}

#[test]
fn distinguish_width_true_no_match() {
    // 全角パターンで半角テキストを検索しても区別するモードではヒットしない
    let (dir, _) = make_temp_txt("hello world");
    let results = run_search(dir.path().to_path_buf(), "ｈｅｌｌｏ", true);
    assert_eq!(results.len(), 0, "全角半角を区別するとヒットしない");
}

#[test]
fn distinguish_width_true_exact_match() {
    // 区別するモードでも完全一致ならヒットする
    let (dir, _) = make_temp_txt("ｈｅｌｌｏ ｗｏｒｌｄ");
    let results = run_search(dir.path().to_path_buf(), "ｈｅｌｌｏ", true);
    assert_eq!(results.len(), 1, "全角同士なら区別モードでもヒットする");
}

#[test]
fn fullwidth_digits_match_halfwidth() {
    // 全角数字と半角数字（区別しない）
    let (dir, _) = make_temp_txt("売上 12345 円");
    let results = run_search(dir.path().to_path_buf(), "１２３４５", false);
    assert_eq!(results.len(), 1, "全角数字パターンが半角数字にヒットする");
}

#[test]
fn fullwidth_kana_matches_halfwidth() {
    // 全角カナで半角カナを検索できる（区別しない）
    let (dir, _) = make_temp_txt("ﾔﾏﾄ ﾀｹﾙ");
    let results = run_search(dir.path().to_path_buf(), "ヤマト", false);
    assert_eq!(results.len(), 1, "全角カナが半角カナにヒットする");
}

#[test]
fn halfwidth_kana_matches_fullwidth() {
    // 半角カナで全角カナを検索できる（区別しない）
    let (dir, _) = make_temp_txt("ヤマト　タケル");
    let results = run_search(dir.path().to_path_buf(), "ﾔﾏﾄ", false);
    assert_eq!(results.len(), 1, "半角カナが全角カナにヒットする");
}

#[test]
fn fullwidth_voiced_sound_kana_matches_halfwidth() {
    // 全角カナ(濁音)で半角カナ(濁音)を検索できる（区別しない）
    let (dir, _) = make_temp_txt("ﾜｶﾞﾊｲﾊ ﾈｺﾃﾞｱﾙ");
    let results = run_search(dir.path().to_path_buf(), "ワガハイ", false);
    assert_eq!(
        results.len(),
        1,
        "全角カナ(濁音)が半角カナ(濁音)にヒットする"
    );
}

#[test]
fn halfwidth_voiced_sound_kana_matches_fullwidth() {
    // 半角カナ(濁音)で全角カナ(濁音)を検索できる（区別しない）
    let (dir, _) = make_temp_txt("ナマエハ マダナイ");
    let results = run_search(dir.path().to_path_buf(), "ﾏﾀﾞ", false);
    assert_eq!(
        results.len(),
        1,
        "半角カナ(濁音)が全角カナ(濁音)にヒットする"
    );
}

#[test]
fn fullwidth_semi_voiced_sound_kana_matches_halfwidth() {
    // 全角カナ(濁音)で半角カナ(濁音)を検索できる（区別しない）
    let (dir, _) = make_temp_txt("ﾊﾟﾝﾁ");
    let results = run_search(dir.path().to_path_buf(), "パン", false);
    assert_eq!(
        results.len(),
        1,
        "全角カナ(半濁音)が半角カナ(半濁音)にヒットする"
    );
}

#[test]
fn halfwidth_semi_voiced_sound_kana_matches_fullwidth() {
    // 半角カナ(濁音)で全角カナ(濁音)を検索できる（区別しない）
    let (dir, _) = make_temp_txt("パンチ");
    let results = run_search(dir.path().to_path_buf(), "ﾊﾟﾝ", false);
    assert_eq!(
        results.len(),
        1,
        "半角カナ(半濁音)が全角カナ(半濁音)にヒットする"
    );
}

#[test]
fn distinguish_width_true_no_match_voiced_sound_kana() {
    // 全角パターンで半角テキストを検索しても区別するモードではヒットしない
    let (dir, _) = make_temp_txt("パンダ");
    let results = run_search(dir.path().to_path_buf(), "ﾊﾟﾝﾀﾞ", true);
    assert_eq!(
        results.len(),
        0,
        "カナ文字でも全角半角を区別するとヒットしない"
    );
}

#[test]
fn distinguish_fullwidth_true_exact_match_voiced_sound_kana() {
    // 区別するモードでも完全一致ならヒットする(カナ文字)
    let (dir, _) = make_temp_txt("パンダ");
    let results = run_search(dir.path().to_path_buf(), "パンダ", true);
    assert_eq!(
        results.len(),
        1,
        "カナ文字でも全角同士なら区別モードでもヒットする"
    );
}

#[test]
fn distinguish_halfwidth_true_exact_match_voiced_sound_kana() {
    // 区別するモードでも完全一致ならヒットする(カナ文字)
    let (dir, _) = make_temp_txt("ﾊﾟﾝﾀﾞ");
    let results = run_search(dir.path().to_path_buf(), "ﾊﾟﾝﾀﾞ", true);
    assert_eq!(
        results.len(),
        1,
        "カナ文字でも半角同士なら区別モードでもヒットする"
    );
}
