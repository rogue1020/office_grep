/// use_regex=true かつ distinguish_width=false の JSON をデシリアライズしたとき、
/// FormState の値は変換されずそのまま保持されることを確認する。
/// （apply_session による補正は crates/gui/src/app.rs 内の unit test で確認する）
#[test]
fn test_session_data_regex_true_preserves_distinguish_width_false() {
    use office_grep::session::FormState;
    let json = r#"{
        "folder_path": "C:\\test",
        "search_pattern": "foo",
        "use_regex": true,
        "distinguish_width": false
    }"#;
    let data: FormState = serde_json::from_str(json).unwrap();
    assert!(!data.distinguish_width, "JSONの値はそのまま保持されること");
    assert!(data.use_regex, "use_regexがtrueであること");
}

/// 廃止した `show_advanced` を含む旧形式の JSON も読み込める（未知のフィールドは無視される）。
#[test]
fn test_session_with_removed_show_advanced_field_still_loads() {
    let json = r#"{"folder_path":"C:\\test","show_advanced":true}"#;
    let data: office_grep::session::FormState =
        serde_json::from_str(json).expect("未知のフィールドで失敗してはいけない");
    assert_eq!(data.folder_path, "C:\\test");
}

/// 公開した版で保存したセッション JSON の項目が、対応する今の項目に読まれる（`ARCHITECTURE.md` DP-SESSION-7）。
///
/// `FormState` は知らない項目を無視し、欠けた項目を既定値で埋めるので、項目名を変えてもエラーにならず、
/// その条件だけが既定値に戻る。
/// 項目名を変えたら、`saved` の名前は変えずに、`#[serde(alias)]` で旧名でも読めるようにする。
/// 項目を廃止したら、`saved` と `by_saved_name` の両方から消す。
#[test]
fn test_every_saved_field_is_still_read() {
    use office_grep::session::FormState;
    use serde_json::{Map, Value, json};

    // v0.1.0（2026-12-18 公開）が書き出す 25 項目。あとの版で足した項目は、下に続ける
    let saved: Map<String, Value> = serde_json::from_str(
        r#"{
        "folder_path": "C:\\docs",
        "search_pattern": "foo",
        "exclude_pattern": "bar",
        "use_regex": true,
        "case_sensitive": true,
        "distinguish_width": true,
        "skip_strikethrough": true,
        "include_formulas": true,
        "pdf_fuzzy_whitespace": false,
        "include_subfolders": false,
        "exclude_hidden": true,
        "target_excel": false,
        "target_word": false,
        "target_powerpoint": false,
        "target_pdf": false,
        "target_text": false,
        "filename_filter": "*.docx",
        "exclude_filter": "*.bak",
        "exclude_folder_pattern": "old",
        "file_not_contains": "baz",
        "modified_after_str": "2026-01-01",
        "modified_before_str": "2026-12-31",
        "max_file_size_mb_str": "7",
        "search_timeout_str": "9",
        "max_search_threads": 3
    }"#,
    )
    .unwrap();

    // 保存した名前（左）と、その値が入る今の項目（右）
    let by_saved_name = |form: FormState| {
        json!({
            "folder_path": form.folder_path,
            "search_pattern": form.search_pattern,
            "exclude_pattern": form.exclude_pattern,
            "use_regex": form.use_regex,
            "case_sensitive": form.case_sensitive,
            "distinguish_width": form.distinguish_width,
            "skip_strikethrough": form.skip_strikethrough,
            "include_formulas": form.include_formulas,
            "pdf_fuzzy_whitespace": form.pdf_fuzzy_whitespace,
            "include_subfolders": form.include_subfolders,
            "exclude_hidden": form.exclude_hidden,
            "target_excel": form.target_excel,
            "target_word": form.target_word,
            "target_powerpoint": form.target_powerpoint,
            "target_pdf": form.target_pdf,
            "target_text": form.target_text,
            "filename_filter": form.filename_filter,
            "exclude_filter": form.exclude_filter,
            "exclude_folder_pattern": form.exclude_folder_pattern,
            "file_not_contains": form.file_not_contains,
            "modified_after_str": form.modified_after_str,
            "modified_before_str": form.modified_before_str,
            "max_file_size_mb_str": form.max_file_size_mb_str,
            "search_timeout_str": form.search_timeout_str,
            "max_search_threads": form.max_search_threads,
        })
    };
    let read = |fields: Map<String, Value>| {
        by_saved_name(
            serde_json::from_value(Value::Object(fields)).expect("保存したファイルを読めない"),
        )
    };

    // 実際のファイルと同じく、全項目をまとめて読ませる。2 つの名前が 1 つの項目に入ると、ここで落ちる
    read(saved.clone());
    // 真偽値は同じ値が並び、まとめて読ませると旧名の入れ違いに気づけないので、1 項目ずつ読ませて比べる
    let default = read(Map::new());
    for (name, value) in &saved {
        let one = read(Map::from_iter([(name.clone(), value.clone())]));
        assert_eq!(&one[name], value, "`{name}` が、対応する項目に読まれない");
        assert_ne!(
            &default[name], value,
            "`{name}` は既定値と同じ値なので、読まれなくても気づけない"
        );
    }
    let current = serde_json::to_value(FormState::default()).unwrap();
    assert_eq!(
        current.as_object().unwrap().len(),
        saved.len(),
        "`FormState` に足した項目が、このテストに無い"
    );
}
