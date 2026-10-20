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
