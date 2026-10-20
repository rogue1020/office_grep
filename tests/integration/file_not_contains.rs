//! file_not_contains（ファイルレベル除外）の統合テスト

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};

use office_grep::criteria::SearchCriteria;
use office_grep::searcher::{SearchMsg, start_search};

/// DP-PDF-5（PDF の fuzzy 版 file_not_contains 第2パス）を検証する合成 PDF を
/// 一時フォルダに書き出す。`tests/integration/` は実ファイル fixture を使わない方針
/// （`docs/TESTING.md`「fixtures ファイルの追加方法」）のため、実 PDF ではなく
/// `pdf_table_duplicate::build_pdf`（罫線付き表テストと共有する最小 PDF ビルダー）を
/// 再利用して合成する。`lines` は `(表示テキスト, Y座標)` の組。
fn write_synthetic_pdf(dir: &tempfile::TempDir, lines: &[(&str, i32)]) -> PathBuf {
    let mut content = String::new();
    for (text, y) in lines {
        content.push_str(&format!("BT /F1 12 Tf 100 {y} Td ({text}) Tj ET\n"));
    }
    let bytes = crate::pdf_table_duplicate::build_pdf(&content);
    let path = dir.path().join("synthetic.pdf");
    std::fs::write(&path, bytes).expect("合成 PDF を書き出せない");
    path
}

/// PDF 対象・`pdf_fuzzy_whitespace` 指定ありで file_not_contains 検索を実行する。
fn run_search_fnc_pdf(
    folder: PathBuf,
    search: &str,
    fnc: &str,
    pdf_fuzzy_whitespace: bool,
) -> Result<Vec<String>, String> {
    let criteria = SearchCriteria {
        folder_path: folder,
        search_pattern: search.to_string(),
        file_not_contains: fnc.to_string(),
        target_pdf: true,
        pdf_fuzzy_whitespace,
        search_timeout_secs: 30,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut results = Vec::new();
    let mut error: Option<String> = None;
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value.clone()),
            SearchMsg::Error(e) => {
                error = Some(e);
            }
            SearchMsg::Done => break,
            _ => {}
        }
    }
    if let Some(e) = error {
        Err(e)
    } else {
        Ok(results)
    }
}

fn make_temp_txt(dir: &tempfile::TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, content).unwrap();
    path
}

fn run_search_fnc(folder: PathBuf, search: &str, fnc: &str) -> Vec<String> {
    let criteria = SearchCriteria {
        folder_path: folder,
        search_pattern: search.to_string(),
        file_not_contains: fnc.to_string(),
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

fn run_search_fnc_with_options(
    folder: PathBuf,
    search: &str,
    fnc: &str,
    use_regex: bool,
    case_sensitive: bool,
) -> Result<Vec<String>, String> {
    let criteria = SearchCriteria {
        folder_path: folder,
        search_pattern: search.to_string(),
        file_not_contains: fnc.to_string(),
        target_text: true,
        search_timeout_secs: 5,
        use_regex,
        case_sensitive,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut results = Vec::new();
    let mut error: Option<String> = None;
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value.clone()),
            SearchMsg::Error(e) => {
                error = Some(e);
            }
            SearchMsg::Done => break,
            _ => {}
        }
    }
    if let Some(e) = error {
        Err(e)
    } else {
        Ok(results)
    }
}

fn run_search_fnc_full_options(
    folder: PathBuf,
    search: &str,
    fnc: &str,
    use_regex: bool,
    case_sensitive: bool,
    distinguish_width: bool,
) -> Result<Vec<String>, String> {
    let criteria = SearchCriteria {
        folder_path: folder,
        search_pattern: search.to_string(),
        file_not_contains: fnc.to_string(),
        target_text: true,
        search_timeout_secs: 5,
        use_regex,
        case_sensitive,
        distinguish_width,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut results = Vec::new();
    let mut error: Option<String> = None;
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value.clone()),
            SearchMsg::Error(e) => {
                error = Some(e);
            }
            SearchMsg::Done => break,
            _ => {}
        }
    }
    if let Some(e) = error {
        Err(e)
    } else {
        Ok(results)
    }
}

/// file_not_contains が空のとき既存動作と変わらないこと（回帰テスト）
#[test]
fn file_not_contains_empty_no_effect() {
    let dir = tempfile::tempdir().unwrap();
    make_temp_txt(&dir, "test.txt", "keyword_word\nsecret_data\n");
    let results = run_search_fnc(dir.path().to_path_buf(), "keyword_word", "");
    assert_eq!(
        results.len(),
        1,
        "file_not_contains が空なら通常通りヒットする"
    );
}

/// ファイルに file_not_contains パターンが存在する場合、ファイル全体が除外される（ファイルレベル除外）
/// 主検索パターン（行1）と除外パターン（行5）が別行にあっても除外される。
#[test]
fn file_not_contains_excludes_file_when_pattern_exists() {
    let dir = tempfile::tempdir().unwrap();
    // 主検索パターンは行1、除外パターンは行5（別行）
    let content = "main_keyword_here\nline2\nline3\nline4\nexclude_trigger_here\n";
    make_temp_txt(&dir, "report.txt", content);
    let results = run_search_fnc(
        dir.path().to_path_buf(),
        "main_keyword_here",
        "exclude_trigger_here",
    );
    assert!(
        results.is_empty(),
        "file_not_contains パターンがファイル内に存在するとき結果は空になるべき: {:?}",
        results
    );
}

/// ファイルに file_not_contains パターンが存在しない場合、通常通り結果が返る
#[test]
fn file_not_contains_no_match_returns_results() {
    let dir = tempfile::tempdir().unwrap();
    make_temp_txt(&dir, "report.txt", "main_keyword_here\nsome other text\n");
    let results = run_search_fnc(
        dir.path().to_path_buf(),
        "main_keyword_here",
        "not_present_in_file",
    );
    assert_eq!(
        results.len(),
        1,
        "file_not_contains がファイル内にないとき通常通り結果が返るべき: {:?}",
        results
    );
}

/// 主検索が 0 件のとき、第2パスは走らない（file_not_contains があっても影響なし）
#[test]
fn file_not_contains_no_second_pass_when_main_empty() {
    let dir = tempfile::tempdir().unwrap();
    // 主検索パターンにも file_not_contains パターンにも「sensitive」が含まれている
    // 主検索が 0 件なら第2パスは走らず、Ok(vec![]) のまま
    make_temp_txt(&dir, "doc.txt", "sensitive_data_only\n");
    let results = run_search_fnc(
        dir.path().to_path_buf(),
        "no_match_pattern",
        "sensitive_data",
    );
    assert!(
        results.is_empty(),
        "主検索が0件のとき結果は空（第2パスなし）: {:?}",
        results
    );
}

/// セミコロン区切りで複数の file_not_contains パターンを指定できること
#[test]
fn file_not_contains_semicolon_multiple_patterns() {
    let dir = tempfile::tempdir().unwrap();
    // pat1 はなし、pat2 はあり → 除外される
    make_temp_txt(&dir, "file.txt", "main_kw\npattern_b_present\n");
    let results = run_search_fnc(
        dir.path().to_path_buf(),
        "main_kw",
        "pattern_a_absent;pattern_b_present",
    );
    assert!(
        results.is_empty(),
        "セミコロン区切りの2番目パターンがヒットしたので結果は空になるべき: {:?}",
        results
    );
}

/// file_not_contains が複数ファイルに対し正しく機能すること（片方だけ除外）
#[test]
fn file_not_contains_selective_exclusion_across_files() {
    let dir = tempfile::tempdir().unwrap();
    // file_a: 主検索あり、除外パターンあり → 除外
    make_temp_txt(&dir, "file_a.txt", "keyword\nsecret_label\n");
    // file_b: 主検索あり、除外パターンなし → 残る
    make_temp_txt(&dir, "file_b.txt", "keyword\nnormal_content\n");
    let results = run_search_fnc(dir.path().to_path_buf(), "keyword", "secret_label");
    assert_eq!(
        results.len(),
        1,
        "file_a は除外、file_b は残るべき: {:?}",
        results
    );
    assert!(
        results[0].contains("keyword"),
        "残った結果が keyword を含むべき: {:?}",
        results
    );
}

/// I-1: use_regex=true かつ無効な正規表現（例: "*invalid"）を file_not_contains に渡したとき、
/// SearchMsg::Error が送信されること
#[test]
fn file_not_contains_invalid_regex_sends_error() {
    let dir = tempfile::tempdir().unwrap();
    make_temp_txt(&dir, "test.txt", "valid_keyword\nsome_content\n");
    // use_regex=true で不正な正規表現 "*invalid" を渡す
    // → build_pattern でコンパイル失敗 → SearchMsg::Error が送信される
    let result = run_search_fnc_with_options(
        dir.path().to_path_buf(),
        "valid_keyword",
        "*invalid", // 不正な正規表現（* がエスケープされていない）
        true,       // use_regex=true
        false,      // case_sensitive (デフォルト)
    );
    assert!(
        result.is_err(),
        "無効な正規表現はエラーを返すべき。実際の結果: {:?}",
        result
    );
    if let Err(e) = result {
        assert!(
            e.contains("ファイル除外パターンエラー"),
            "エラーメッセージが『ファイル除外パターンエラー』を含むべき: {}",
            e
        );
    }
}

/// I-1 追加: 別の無効な正規表現 "[unclosed" のパターン
#[test]
fn file_not_contains_invalid_regex_unclosed_bracket() {
    let dir = tempfile::tempdir().unwrap();
    make_temp_txt(&dir, "test.txt", "valid_keyword\nsome_content\n");
    // use_regex=true で不正な正規表現 "[unclosed" を渡す
    let result = run_search_fnc_with_options(
        dir.path().to_path_buf(),
        "valid_keyword",
        "[unclosed", // 不正な正規表現（括弧が閉じていない）
        true,        // use_regex=true
        false,       // case_sensitive
    );
    assert!(
        result.is_err(),
        "無効な正規表現はエラーを返すべき。実際の結果: {:?}",
        result
    );
}

/// I-2: file_not_contains="secret"（小文字）かつ case_sensitive=false（デフォルト）のとき、
/// ファイルに "SECRET"（大文字）が含まれていれば除外されること
#[test]
fn file_not_contains_case_insensitive() {
    let dir = tempfile::tempdir().unwrap();
    // 主検索: "password" が含まれるファイル（大文字も含める）
    // 除外条件: "secret"（小文字） が含まれていないこと
    // → ファイルには "SECRET"（大文字）が含まれているので、
    //   case_sensitive=false ならマッチして除外されるべき
    make_temp_txt(&dir, "file_a.txt", "password_here\nSECRET_DATA\n");
    make_temp_txt(&dir, "file_b.txt", "password_here\nnormal_data\n");

    let results = run_search_fnc_with_options(
        dir.path().to_path_buf(),
        "password",
        "secret", // 小文字 "secret" を指定
        false,    // use_regex=false (リテラル)
        false,    // case_sensitive=false → 大文字小文字を区別しない（デフォルト）
    )
    .expect("検索が成功すべき");

    assert_eq!(
        results.len(),
        1,
        "file_a は『SECRET』によって除外されるべき（大文字でも case_insensitive でマッチ）。結果: {:?}",
        results
    );
    assert!(
        results[0].contains("password"),
        "残った結果（file_b）が password を含むべき: {:?}",
        results
    );
}

/// I-2 追加: case_sensitive=true のとき、大文字小文字が区別されること
#[test]
fn file_not_contains_case_sensitive() {
    let dir = tempfile::tempdir().unwrap();
    // 主検索: "password"
    // 除外条件: "secret"（小文字）を大文字小文字区別で指定
    // → ファイルには "SECRET"（大文字）のみが含まれているので、
    //   case_sensitive=true なら『secret』との完全一致がなく除外されない
    make_temp_txt(&dir, "file_a.txt", "password_here\nSECRET_DATA\n");

    let results = run_search_fnc_with_options(
        dir.path().to_path_buf(),
        "password",
        "secret", // 小文字 "secret" を指定
        false,    // use_regex=false
        true,     // case_sensitive=true → 大文字小文字を区別する
    )
    .expect("検索が成功すべき");

    assert_eq!(
        results.len(),
        1,
        "file_a は『secret』（小文字）と『SECRET』（大文字）が異なるため除外されないべき（case_sensitive=true）。結果: {:?}",
        results
    );
}

/// D-1: distinguish_width=false（デフォルト）のとき、全角・半角を同一視して除外される
/// ファイルに "ＳＥＣＲＥＴ"（全角英字）が含まれ、
/// file_not_contains="SECRET"（半角英字）、distinguish_width=false のとき
/// → ファイルが除外される（全角・半角を NFKC 正規化で同一視）
#[test]
fn file_not_contains_distinguish_width_false() {
    let dir = tempfile::tempdir().unwrap();
    // 主検索: "password"
    // ファイルの内容: 全角の "ＳＥＣＲＥＴ" を含む
    make_temp_txt(&dir, "file_a.txt", "password_here\nＳＥＣＲＥＴ_DATA\n");
    make_temp_txt(&dir, "file_b.txt", "password_here\nnormal_content\n");

    let results = run_search_fnc_full_options(
        dir.path().to_path_buf(),
        "password",
        "SECRET", // 半角英字 "SECRET" を指定
        false,    // use_regex=false
        false,    // case_sensitive=false
        false,    // distinguish_width=false（デフォルト）→ 全角と半角を同一視
    )
    .expect("検索が成功すべき");

    assert_eq!(
        results.len(),
        1,
        "file_a は『ＳＥＣＲＥＴ』（全角）が『SECRET』（半角）と NFKC 正規化で同一視されるため除外されるべき。結果: {:?}",
        results
    );
    assert!(
        results[0].contains("password"),
        "残った結果（file_b）が password を含むべき: {:?}",
        results
    );
}

/// D-2: distinguish_width=true のとき、全角・半角を区別して除外されない
/// ファイルに "ＳＥＣＲＥＴ"（全角英字）が含まれ、
/// file_not_contains="SECRET"（半角英字）、distinguish_width=true のとき
/// → ファイルは除外されない（全角と半角が別文字として扱われる）
#[test]
fn file_not_contains_distinguish_width_true() {
    let dir = tempfile::tempdir().unwrap();
    // 主検索: "password"
    // ファイルの内容: 全角の "ＳＥＣＲＥＴ" を含む
    make_temp_txt(&dir, "file_a.txt", "password_here\nＳＥＣＲＥＴ_DATA\n");
    make_temp_txt(&dir, "file_b.txt", "password_here\nnormal_content\n");

    let results = run_search_fnc_full_options(
        dir.path().to_path_buf(),
        "password",
        "SECRET", // 半角英字 "SECRET" を指定
        false,    // use_regex=false
        false,    // case_sensitive=false
        true,     // distinguish_width=true → 全角と半角を区別
    )
    .expect("検索が成功すべき");

    assert_eq!(
        results.len(),
        2,
        "file_a は『ＳＥＣＲＥＴ』（全角）が『SECRET』（半角）と異なるため除外されないべき。両ファイルが結果に含まれるべき。結果: {:?}",
        results
    );
}

// ─── build_combined_pattern: N パターン → 1本の Regex ───
//
// file_not_contains は `;` 区切りで N パターンを指定できるが、従来実装は
// N 本の regex::Regex を個別にコンパイルし、search_file がヒット後に
// パターンごとに dispatch()（ZIP展開+XML解析）を再実行していた
// （docs/KNOWN_LIMITATIONS.md「ファイル除外パターンはパターン数に比例して
// パース回数が増加」）。dispatch() の呼び出し回数を直接数える手段がないため、
// ここでは「combine された1本の Regex が、各パターンを個別に build_pattern
// した場合と同じ文字列に対して同じマッチ/非マッチ結果を返すこと」を検証する。
// これは combine 関数が全パターンを実際に取り込んでいることの証明であり、
// N パターン中1つでも欠落・無視されていれば失敗する。

use office_grep::matcher::{build_combined_pattern, build_pattern};

/// N=3 パターンを結合した1本の Regex が、各パターン単独の build_pattern と
/// 同じ文字列にマッチすること（等価性の直接検証）。
#[test]
fn build_combined_pattern_matches_each_individual_pattern() {
    let patterns = ["alpha_pat", "beta_pat", "gamma_pat"];
    let combined =
        build_combined_pattern(&patterns, false, false, true).expect("結合パターンが有効なはず");

    let samples = [
        ("contains alpha_pat here", true),
        ("contains beta_pat here", true),
        ("contains gamma_pat here", true),
        ("contains nothing_relevant here", false),
    ];

    for (text, individual_pat) in samples.iter().zip(
        patterns
            .iter()
            .map(|p| build_pattern(p, false, false, true).unwrap()),
    ) {
        let (text, expected_match) = *text;
        assert_eq!(
            individual_pat.is_match(text),
            expected_match,
            "前提: 単独パターンのマッチ結果が期待と異なる: {:?}",
            text
        );
    }

    for (text, expected) in samples {
        assert_eq!(
            combined.is_match(text),
            expected,
            "結合パターンのマッチ結果が単独パターンと一致しない: text={:?} expected={}",
            text,
            expected
        );
    }
}

/// N=5 パターンのうち、先頭以外（2〜5番目）のいずれにもマッチすること。
/// 「最初の1パターンしか結合しない」といったバグを検出する。
#[test]
fn build_combined_pattern_all_n_patterns_contribute() {
    let patterns = ["p_one", "p_two", "p_three", "p_four", "p_five"];
    let combined =
        build_combined_pattern(&patterns, false, false, true).expect("結合パターンが有効なはず");

    for p in patterns {
        assert!(
            combined.is_match(&format!("prefix_{p}_suffix")),
            "結合パターンは全 {} パターンのいずれにもマッチすべき（欠落: {}）",
            patterns.len(),
            p
        );
    }
    assert!(
        !combined.is_match("prefix_unrelated_suffix"),
        "結合パターンはどれにも該当しない文字列にマッチしてはいけない"
    );
}

/// 結合パターンにも各パターン単独時と同じ正規化・エスケープ・フラグが適用されること:
/// - use_regex=false（リテラル扱い）: メタ文字 "." がワイルドカードにならない
/// - case_sensitive=false: 大文字小文字を区別しない
/// - ignore_width=true: 全角/半角を NFKC で同一視する
#[test]
fn build_combined_pattern_preserves_normalization_escape_and_flags() {
    let patterns = ["a.b", "SECRET"]; // "." はリテラル、大文字小文字・全角半角を確認
    let combined =
        build_combined_pattern(&patterns, false, false, true).expect("結合パターンが有効なはず");

    // "." がエスケープされていれば "axb" にはマッチしない（ワイルドカード扱いなら誤ってマッチする）
    assert!(
        !combined.is_match("axb"),
        "use_regex=false では '.' はリテラル扱いになるべき（ワイルドカードにならない）"
    );
    assert!(
        combined.is_match("a.b"),
        "リテラルの 'a.b' 自体にはマッチすべき"
    );
    // case_sensitive=false → 大文字小文字を無視
    assert!(
        combined.is_match("secret"),
        "case_sensitive=false なら小文字 'secret' にもマッチすべき"
    );
    // ignore_width=true は「パターン側」を NFKC 正規化する契約（build_pattern と同じ）。
    // パターン側を全角、テキスト側は正規化しない半角のままにして ignore_width の
    // 効果だけを検証する（テキスト側まで正規化すると ignore_width の値に関わらず
    // 一致してしまい恒真になるため、あえて非対称にする）。
    let width_patterns = ["ＳＥＣＲＥＴ"]; // 全角
    let width_combined_ignore_true = build_combined_pattern(&width_patterns, false, false, true)
        .expect("結合パターンが有効なはず");
    assert!(
        width_combined_ignore_true.is_match("secret"),
        "ignore_width=true なら全角パターン『ＳＥＣＲＥＴ』が半角テキスト『secret』にマッチすべき（NFKC正規化）"
    );
    let width_combined_ignore_false = build_combined_pattern(&width_patterns, false, false, false)
        .expect("結合パターンが有効なはず");
    assert!(
        !width_combined_ignore_false.is_match("secret"),
        "ignore_width=false なら全角パターン『ＳＥＣＲＥＴ』は半角テキスト『secret』にマッチしてはいけない"
    );
}

/// 結合対象のいずれかが無効な正規表現（use_regex=true）の場合、Err を返すこと
/// （個別 build_pattern の検証を保っていることの確認）。
#[test]
fn build_combined_pattern_invalid_regex_among_valid_returns_err() {
    let patterns = ["valid_one", "*invalid", "valid_two"];
    let result = build_combined_pattern(&patterns, true, false, true);
    assert!(
        result.is_err(),
        "無効な正規表現が含まれる場合はエラーを返すべき: {:?}",
        result
    );
}

// ─── DP-PDF-5: PDF の fuzzy 版 file_not_contains 第2パス ───
//
// `pdf_fuzzy_whitespace`（既定 ON）が有効なとき、PDF の file_not_contains 第2パスが
// 除外パターンではなく主検索語で照合されるバグがあった（`ARCHITECTURE.md` DP-PDF-5）。
// 主検索にヒットした PDF はファイル除外パターンが非空なら常に除外されていた。
//
// ここから下は合成 PDF（`pdf_table_duplicate::build_pdf` 再利用）のみを使う。実 PDF
// フィクスチャは `.gitignore` の `/tests/fixtures/*` で除外されており git 管理外のため、
// クリーンチェックアウト・CI では存在しない（`docs/TESTING.md`「fixtures ファイルの
// 追加方法」の方針: `tests/integration/` は `#[ignore]` の `gif_realworld.rs` を除いて
// 実ファイル fixture を使わない）。

/// RED: 除外パターンが PDF 内に一切存在しない語であれば、主検索のヒットは
/// 除外されず残るべき。旧実装では常に除外されて空になっていた。
#[test]
fn file_not_contains_pdf_fuzzy_whitespace_main_hit_survives_when_exclusion_absent() {
    let dir = tempfile::tempdir().unwrap();
    write_synthetic_pdf(&dir, &[("keyword_alpha appears here", 700)]);

    // "keyword_alpha" は合成 PDF に含まれる語。"keyword_beta" は含まれない語。
    let results = run_search_fnc_pdf(
        dir.path().to_path_buf(),
        "keyword_alpha",
        "keyword_beta",
        true,
    )
    .expect("検索が成功すべき");

    assert!(
        !results.is_empty(),
        "file_not_contains（keyword_beta）は PDF 内に存在しないので、\
         主検索（keyword_alpha）のヒットは除外されず残るべき: {:?}",
        results
    );
}

/// 正例: 除外パターンが PDF 内に実際にヒットする場合は除外されること
/// （fuzzy 変換された除外パターンが第2パスで正しく機能している証拠）。
#[test]
fn file_not_contains_pdf_fuzzy_whitespace_excludes_when_pattern_present() {
    let dir = tempfile::tempdir().unwrap();
    write_synthetic_pdf(&dir, &[("keyword_alpha appears here", 700)]);

    // 除外パターンにも合成 PDF に必ずヒットする語（keyword_alpha 自身）を指定する。
    let results = run_search_fnc_pdf(
        dir.path().to_path_buf(),
        "keyword_alpha",
        "keyword_alpha",
        true,
    )
    .expect("検索が成功すべき");

    assert!(
        results.is_empty(),
        "file_not_contains（keyword_alpha）が PDF 内にヒットするので、結果は空になるべき: {:?}",
        results
    );
}

// ─── S-1: fuzzy 配線を弁別するテスト ───
//
// 上の2テストは「除外パターンが PDF にヒットするか否か」しか見ておらず、
// dispatch() に渡すパターンが `patterns.general`（fuzzy 変換なし）に差し替わっていても、
// 語が空白で分断されていなければ結果が変わらず検出できない。ここでは本文に
// 空白で分断された語（"h e l l o"）を仕込み、fuzzy ON/OFF で結果が変わることを
// 主検索・除外パターンの両方で確認する（PatternSet.pdf/.general の配線そのものを弁別）。

/// 主検索側: fuzzy OFF では空白で分断された "h e l l o" は "hello" にヒットしない。
#[test]
fn pdf_main_search_fuzzy_off_does_not_match_split_word() {
    let dir = tempfile::tempdir().unwrap();
    write_synthetic_pdf(&dir, &[("h e l l o world", 700)]);

    let results =
        run_search_fnc_pdf(dir.path().to_path_buf(), "hello", "", false).expect("検索が成功すべき");

    assert!(
        results.is_empty(),
        "fuzzy OFF では空白で分断された語にヒットしないはず: {:?}",
        results
    );
}

/// 主検索側: fuzzy ON では空白で分断された "h e l l o" が "hello" にヒットする
/// （`searcher.rs::compile_patterns` が構築した `pdf_pattern` が
/// `parser_registry::dispatch()` 経由で実際に PDF パーサーへ届いている証拠）。
#[test]
fn pdf_main_search_fuzzy_on_matches_split_word() {
    let dir = tempfile::tempdir().unwrap();
    write_synthetic_pdf(&dir, &[("h e l l o world", 700)]);

    let results =
        run_search_fnc_pdf(dir.path().to_path_buf(), "hello", "", true).expect("検索が成功すべき");

    assert!(
        !results.is_empty(),
        "fuzzy ON では空白で分断された語にヒットするはず: {:?}",
        results
    );
}

/// 除外パターン側: fuzzy OFF では除外パターン "hello"（分断された "h e l l o" に対して
/// 非 fuzzy）はヒットしないため、主検索（keyword_alpha）の結果は除外されず残る。
#[test]
fn file_not_contains_pdf_fuzzy_off_does_not_exclude_split_word() {
    let dir = tempfile::tempdir().unwrap();
    write_synthetic_pdf(
        &dir,
        &[
            ("keyword_alpha appears here", 700),
            ("h e l l o world", 650),
        ],
    );

    let results = run_search_fnc_pdf(dir.path().to_path_buf(), "keyword_alpha", "hello", false)
        .expect("検索が成功すべき");

    assert!(
        !results.is_empty(),
        "fuzzy OFF では除外パターン（hello）が分断された語にヒットしないので、\
         主検索（keyword_alpha）は除外されず残るべき: {:?}",
        results
    );
}

/// 除外パターン側: fuzzy ON では除外パターン "hello" が fuzzy 変換されて分断された
/// "h e l l o" にヒットするため、主検索（keyword_alpha）の結果ごとファイルが除外される。
/// これが `search_file()` に渡る `file_not_contains: Option<OwnedPatternSet>` の `pdf` 側（第2パスの PDF 版パターン）
/// が実際に使われている証拠になる。
#[test]
fn file_not_contains_pdf_fuzzy_on_excludes_split_word() {
    let dir = tempfile::tempdir().unwrap();
    write_synthetic_pdf(
        &dir,
        &[
            ("keyword_alpha appears here", 700),
            ("h e l l o world", 650),
        ],
    );

    let results = run_search_fnc_pdf(dir.path().to_path_buf(), "keyword_alpha", "hello", true)
        .expect("検索が成功すべき");

    assert!(
        results.is_empty(),
        "fuzzy ON では除外パターン（hello）が分断された語にヒットするので、\
         結果は空になるべき: {:?}",
        results
    );
}
