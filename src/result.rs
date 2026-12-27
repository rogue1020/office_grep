use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::session::FormState;

/// 検索結果の種別を表す enum。
/// コンパイル時に item_type 文字列の誤記を防ぐ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemType {
    Property,          // "プロパティ"
    Paragraph,         // "段落"
    TextBox,           // "テキストボックス"
    DrawingTextBox,    // "図形/テキストボックス"
    HeaderFooter,      // "ヘッダー/フッター"
    TableCell,         // "表セル"
    Comment,           // "コメント"
    Footnote,          // "脚注"
    Endnote,           // "文末脚注"
    RevisionDeleted,   // "変更履歴(削除)"
    Text,              // "テキスト"
    Note,              // "ノート"
    Chart,             // "グラフ"
    Header,            // "ヘッダー"
    Footer,            // "フッター"
    Cell,              // "セル"
    SheetName,         // "シート名"
    TextLine,          // "テキスト行"
    PdfContent,        // "PDF本文"
    Formula,           // "数式"
    ConditionalFormat, // "条件付き書式"
    Diagram,           // "図表"（SmartArt）
    NamedRange,        // "名前付き範囲"
    DataValidation,    // "入力規則"
    FieldCode,         // "フィールドコード"（HYPERLINK/XE のみ）
    TableName,         // "テーブル名"
    Slicer,            // "スライサー"
    AltText,           // "代替テキスト"
    SectionName,       // "セクション名"
    BuildingBlock,     // "文書パーツ"
    ShapeName,         // "図形名"
}

impl ItemType {
    /// CSV 出力・UI 表示用の日本語文字列を返す。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Property => "プロパティ",
            Self::Paragraph => "段落",
            Self::TextBox => "テキストボックス",
            Self::DrawingTextBox => "図形/テキストボックス",
            Self::HeaderFooter => "ヘッダー/フッター",
            Self::TableCell => "表セル",
            Self::Comment => "コメント",
            Self::Footnote => "脚注",
            Self::Endnote => "文末脚注",
            Self::RevisionDeleted => "変更履歴(削除)",
            Self::Text => "テキスト",
            Self::Note => "ノート",
            Self::Chart => "グラフ",
            Self::Header => "ヘッダー",
            Self::Footer => "フッター",
            Self::Cell => "セル",
            Self::SheetName => "シート名",
            Self::TextLine => "テキスト行",
            Self::PdfContent => "PDF本文",
            Self::Formula => "数式",
            Self::ConditionalFormat => "条件付き書式",
            Self::Diagram => "図表",
            Self::NamedRange => "名前付き範囲",
            Self::DataValidation => "入力規則",
            Self::FieldCode => "フィールドコード",
            Self::TableName => "テーブル名",
            Self::Slicer => "スライサー",
            Self::AltText => "代替テキスト",
            Self::SectionName => "セクション名",
            Self::BuildingBlock => "文書パーツ",
            Self::ShapeName => "図形名",
        }
    }
}

/// 検索結果の1件
#[derive(Clone, Debug)]
pub struct MatchResult {
    pub file_path: String,
    pub file_name: String,
    pub sheet_or_section: String,
    pub location: String,
    pub item_type: ItemType,
    pub highlighted: String,
    pub full_value: String,
    /// A2（複数キーワード一括検索）: `;` 区切りで指定した語のうち、この行の
    /// `full_value` にヒットした語（入力順）。表示・ソート・CSV 用の連結文字列は
    /// [`MatchResult::matched_terms_label`] に一本化している。
    /// 各パーサーは `Vec::new()` で初期化するだけで、値の計算は
    /// `searcher.rs::search_file`（`compute_matched_terms`）だけが行う
    /// （DP-SEARCH-1、詳細: `ARCHITECTURE.md` DP-SEARCH-1）。
    pub matched_terms: Vec<String>,
}

/// 検索結果の一覧。複製しても中身は共有し、書き換えるときに必要なら中身を複製する。
/// 「結果を保存」が全件を複製せずに、開いた時点の結果を持ち続けるために使う。
#[derive(Clone, Debug, Default)]
pub struct SharedResults(Arc<Vec<MatchResult>>);

impl SharedResults {
    /// 中身を共有している（複製していない）か。
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for SharedResults {
    type Target = Vec<MatchResult>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SharedResults {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl From<Vec<MatchResult>> for SharedResults {
    fn from(results: Vec<MatchResult>) -> Self {
        Self(Arc::new(results))
    }
}

impl MatchResult {
    /// 「ヒットした語」列の表示・ソート・CSV 用の連結文字列（`"; "` 区切り、入力順）。
    pub fn matched_terms_label(&self) -> String {
        self.matched_terms.join("; ")
    }
}

/// S-3: CSV フォーミュラインジェクション対策
/// `=`, `+`, `-`, `@`（それぞれ全角も）, タブ, CR, LF で始まる値を Excel が数式として実行しないように
/// シングルクォートを前置する。
/// ファイル名・パスは第三者が自由に付けられるため、ヒット内容の列だけでなく全ての文字列列に適用する。
/// 内部マーカー (\x01...\x02) を可読な【...】に戻してから出力する。
fn sanitize_csv(s: &str) -> String {
    let s = s.replace('\x01', "【").replace('\x02', "】");
    if s.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠', '\t', '\r', '\n']) {
        format!("'{}", s)
    } else {
        s
    }
}

/// 検索結果を CSV に保存する（UTF-8 BOM 付き、8列純粋CSV）
fn write_results_csv<'a>(
    path: &Path,
    results: impl IntoIterator<Item = &'a MatchResult>,
) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(b"\xEF\xBB\xBF")?;

    let mut wtr = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(file);

    wtr.write_record([
        "ファイルパス",
        "ファイル名",
        "シート/セクション",
        "場所",
        "種別",
        "ヒットした語",
        "該当箇所",
        "完全な値",
    ])
    .map_err(|e| std::io::Error::other(e.to_string()))?;

    for r in results {
        wtr.write_record([
            &sanitize_csv(&r.file_path),
            &sanitize_csv(&r.file_name),
            &sanitize_csv(&r.sheet_or_section),
            &sanitize_csv(&r.location),
            r.item_type.as_str(),
            &sanitize_csv(&r.matched_terms_label()),
            &sanitize_csv(&r.highlighted),
            &sanitize_csv(&r.full_value),
        ])
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    }

    wtr.flush()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}

/// スキップ一覧を CSV に保存する（UTF-8 BOM 付き、2列純粋CSV）
///
/// `skipped` のパスは検索フォルダからの相対表記なので、結果 CSV と同じフルパスにしてから書く。
/// S-3 の消毒はフルパスにした後の値にかける。
fn write_skipped_csv(
    path: &Path,
    skipped: &[(String, String)],
    search_folder: &Path,
) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(b"\xEF\xBB\xBF")?;

    let mut wtr = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(file);

    wtr.write_record(["ファイルパス", "理由"])
        .map_err(|e| std::io::Error::other(e.to_string()))?;

    for (path_str, reason) in skipped {
        let full = if Path::new(path_str).is_absolute() {
            path_str.clone()
        } else {
            search_folder.join(path_str).to_string_lossy().into_owned()
        };
        wtr.write_record([sanitize_csv(&full), sanitize_csv(reason)])
            .map_err(|e| std::io::Error::other(e.to_string()))?;
    }

    wtr.flush()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}

/// 保存画面で選んだパスから決まる、書き出し先の 3 ファイル。
pub struct SaveTargets {
    pub results_csv: PathBuf,
    pub skipped_csv: PathBuf,
    pub criteria_json: PathBuf,
}

/// 選んだパスから書き出し先を決める。拡張子が csv（大文字小文字は区別しない）でなければ、
/// 置き換えずに末尾へ `.csv` を足す（`v1.2` → `v1.2.csv`）。
pub fn save_targets(selected: &Path) -> SaveTargets {
    let is_csv = selected
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
    let results_csv = if is_csv {
        selected.to_path_buf()
    } else {
        let mut name = selected.as_os_str().to_os_string();
        name.push(".csv");
        PathBuf::from(name)
    };
    let companion = |suffix: &str| {
        let mut name = results_csv.file_stem().unwrap_or_default().to_os_string();
        name.push(suffix);
        results_csv.with_file_name(name)
    };
    SaveTargets {
        skipped_csv: companion("_スキップ.csv"),
        criteria_json: companion("_条件.json"),
        results_csv,
    }
}

/// 上書き・削除の前にアプリで確認するファイル（既にあるものだけ）。
/// 選んだパスそのものの上書きは OS の保存画面が確認するので含めない。
pub fn existing_conflicts(selected: &Path, targets: &SaveTargets) -> Vec<PathBuf> {
    let appended_csv = (targets.results_csv != selected).then_some(&targets.results_csv);
    appended_csv
        .into_iter()
        .chain([&targets.skipped_csv, &targets.criteria_json])
        // 有無を確かめられないときは、あるものとして確認する
        .filter(|p| p.try_exists().unwrap_or(true))
        .cloned()
        .collect()
}

/// 利用者が選んでいない書き出し先が、リンクか、リンクかどうかを確認できないなら失敗にする（確認ダイアログより前に呼ぶ）。
pub fn reject_link_targets(selected: &Path, targets: &SaveTargets) -> std::io::Result<()> {
    let appended_csv = (targets.results_csv != selected).then_some(&targets.results_csv);
    reject_links(
        appended_csv
            .into_iter()
            .chain([&targets.skipped_csv, &targets.criteria_json]),
    )
}

/// `paths` のどれかがリンクか、調べられなければ失敗にする。行き先がないリンクは `try_exists` が `false` になり、
/// 確認なしでリンク先に書いてしまうので、リンクそのものを調べる。
fn reject_links<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> std::io::Result<()> {
    for path in paths {
        let problem = match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                "がリンク（シンボリックリンク・ジャンクション）のため、保存できません".to_string()
            }
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => format!("がリンクかどうかを確認できないため、保存できません（{err}）"),
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return Err(std::io::Error::other(format!("{name} {problem}")));
    }
    Ok(())
}

/// [`existing_conflicts`] の確認ダイアログの文面。
pub fn overwrite_message(
    conflicts: &[PathBuf],
    targets: &SaveTargets,
    skip_count: usize,
) -> String {
    let mut message = "次のファイルが既にあります。保存を続けますか？\n".to_string();
    for path in conflicts {
        let action = if skip_count == 0 && *path == targets.skipped_csv {
            "今回はスキップがないため削除します"
        } else {
            "置き換えます"
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        message.push_str(&format!("\n{name}（{action}）"));
    }
    message
}

/// 検索結果を保存する。結果 CSV、スキップ一覧、条件 JSON の順に書き、失敗した時点で打ち切る。
///
/// - 結果 CSV: 常に書く（結果0件でもヘッダー行は出力）
/// - スキップ一覧: スキップが1件以上なら書く。0件なら同じ名前の古いファイルを削除する
/// - 条件 JSON: 常に書く
///
/// 上書き・削除の確認は呼び出し側が [`existing_conflicts`] を使って済ませておく。
/// スキップ一覧か条件 JSON が、リンクかリンクかどうかを確認できないなら、何も書かずに失敗にする。
/// 条件が大きすぎて保存できないときも同じ（新しい CSV と古い条件が組になって残らないように）。
/// `search_folder` は結果を出した検索のフォルダ。
pub fn save_results<'a>(
    targets: &SaveTargets,
    results: impl IntoIterator<Item = &'a MatchResult>,
    skipped: &[(String, String)],
    search_folder: &Path,
    criteria: &FormState,
) -> std::io::Result<()> {
    let criteria_json = crate::session::to_session_json(criteria)?;
    // 確認の後にリンクが置かれた場合に備え、何かを書く前にもう一度調べる
    reject_links([&targets.skipped_csv, &targets.criteria_json])?;
    write_results_csv(&targets.results_csv, results)?;
    if !skipped.is_empty() {
        write_skipped_csv(&targets.skipped_csv, skipped, search_folder)?;
    } else if let Err(e) = std::fs::remove_file(&targets.skipped_csv)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e);
    }
    std::fs::write(&targets.criteria_json, criteria_json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_results_are_copied_only_when_changed() {
        let mut original = SharedResults::from(vec![result_with_terms(&["a"])]);
        let copy = original.clone();
        assert!(copy.ptr_eq(&original));

        original.push(result_with_terms(&["b"]));
        assert!(!copy.ptr_eq(&original));
        assert_eq!((copy.len(), original.len()), (1, 2));
    }

    fn result_with_terms(terms: &[&str]) -> MatchResult {
        MatchResult {
            file_path: String::new(),
            file_name: String::new(),
            sheet_or_section: String::new(),
            location: String::new(),
            item_type: ItemType::Cell,
            highlighted: String::new(),
            full_value: String::new(),
            matched_terms: terms.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// 連結は `"; "` 区切り・入力順。語自体に `; ` を含んでも要素は崩さず連結だけする。
    #[test]
    fn matched_terms_label_joins_with_semicolon_space() {
        assert_eq!(result_with_terms(&[]).matched_terms_label(), "");
        assert_eq!(result_with_terms(&["a"]).matched_terms_label(), "a");
        assert_eq!(
            result_with_terms(&["apple", "banana"]).matched_terms_label(),
            "apple; banana"
        );
        assert_eq!(
            result_with_terms(&["a; b", "c"]).matched_terms_label(),
            "a; b; c"
        );
    }

    #[test]
    fn item_type_formula_as_str() {
        assert_eq!(ItemType::Formula.as_str(), "数式");
    }

    #[test]
    fn item_type_conditional_format_as_str() {
        assert_eq!(ItemType::ConditionalFormat.as_str(), "条件付き書式");
    }

    #[test]
    fn item_type_diagram_as_str() {
        assert_eq!(ItemType::Diagram.as_str(), "図表");
    }

    #[test]
    fn item_type_named_range_as_str() {
        assert_eq!(ItemType::NamedRange.as_str(), "名前付き範囲");
    }

    #[test]
    fn item_type_data_validation_as_str() {
        assert_eq!(ItemType::DataValidation.as_str(), "入力規則");
    }

    #[test]
    fn item_type_field_code_as_str() {
        assert_eq!(ItemType::FieldCode.as_str(), "フィールドコード");
    }

    #[test]
    fn item_type_table_name_as_str() {
        assert_eq!(ItemType::TableName.as_str(), "テーブル名");
    }

    #[test]
    fn item_type_slicer_as_str() {
        assert_eq!(ItemType::Slicer.as_str(), "スライサー");
    }

    #[test]
    fn item_type_alt_text_as_str() {
        assert_eq!(ItemType::AltText.as_str(), "代替テキスト");
    }

    #[test]
    fn item_type_section_name_as_str() {
        assert_eq!(ItemType::SectionName.as_str(), "セクション名");
    }

    #[test]
    fn item_type_building_block_as_str() {
        assert_eq!(ItemType::BuildingBlock.as_str(), "文書パーツ");
    }

    #[test]
    fn item_type_shape_name_as_str() {
        assert_eq!(ItemType::ShapeName.as_str(), "図形名");
    }

    #[test]
    fn item_type_all_variants_as_str() {
        // 既存テストで確認済みの10個（Formula/ConditionalFormat/Diagram/NamedRange/
        // DataValidation/FieldCode/TableName/Slicer/AltText/SectionName）は省略し、
        // 残り19 variant を検証
        assert_eq!(ItemType::Property.as_str(), "プロパティ");
        assert_eq!(ItemType::Paragraph.as_str(), "段落");
        assert_eq!(ItemType::TextBox.as_str(), "テキストボックス");
        assert_eq!(ItemType::DrawingTextBox.as_str(), "図形/テキストボックス");
        assert_eq!(ItemType::HeaderFooter.as_str(), "ヘッダー/フッター");
        assert_eq!(ItemType::TableCell.as_str(), "表セル");
        assert_eq!(ItemType::Comment.as_str(), "コメント");
        assert_eq!(ItemType::Footnote.as_str(), "脚注");
        assert_eq!(ItemType::Endnote.as_str(), "文末脚注");
        assert_eq!(ItemType::RevisionDeleted.as_str(), "変更履歴(削除)");
        assert_eq!(ItemType::Text.as_str(), "テキスト");
        assert_eq!(ItemType::Note.as_str(), "ノート");
        assert_eq!(ItemType::Chart.as_str(), "グラフ");
        assert_eq!(ItemType::Header.as_str(), "ヘッダー");
        assert_eq!(ItemType::Footer.as_str(), "フッター");
        assert_eq!(ItemType::Cell.as_str(), "セル");
        assert_eq!(ItemType::SheetName.as_str(), "シート名");
        assert_eq!(ItemType::TextLine.as_str(), "テキスト行");
        assert_eq!(ItemType::PdfContent.as_str(), "PDF本文");
    }

    /// `dir` で `name` を選んだとして保存する。
    fn save(
        dir: &Path,
        name: &str,
        results: &[MatchResult],
        skipped: &[(String, String)],
        search_folder: &Path,
    ) -> std::io::Result<SaveTargets> {
        let targets = save_targets(&dir.join(name));
        save_results(
            &targets,
            results,
            skipped,
            search_folder,
            &FormState::default(),
        )?;
        Ok(targets)
    }

    fn read_rows(path: &Path) -> std::io::Result<Vec<csv::StringRecord>> {
        let bytes = std::fs::read(path)?;
        assert!(
            bytes.starts_with(b"\xEF\xBB\xBF"),
            "{path:?} は UTF-8 BOM で始まるはず"
        );
        let mut rdr = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(&bytes[3..]);
        Ok(rdr.records().map(|r| r.unwrap()).collect())
    }

    fn one_skip(path: &str) -> Vec<(String, String)> {
        vec![(path.to_string(), "パスワード保護".to_string())]
    }

    #[test]
    fn save_targets_derives_companion_names_from_the_selected_csv() {
        for (selected, csv, base) in [
            ("x.csv", "x.csv", "x"),
            ("x.CSV", "x.CSV", "x"),
            ("report", "report.csv", "report"),
            ("v1.2", "v1.2.csv", "v1.2"),
            ("a.b.csv", "a.b.csv", "a.b"),
            ("結果 一覧.csv", "結果 一覧.csv", "結果 一覧"),
            ("結果一覧", "結果一覧.csv", "結果一覧"),
        ] {
            let dir = Path::new("C:\\out");
            let t = save_targets(&dir.join(selected));
            assert_eq!(t.results_csv, dir.join(csv), "{selected}");
            assert_eq!(
                t.skipped_csv,
                dir.join(format!("{base}_スキップ.csv")),
                "{selected}"
            );
            assert_eq!(
                t.criteria_json,
                dir.join(format!("{base}_条件.json")),
                "{selected}"
            );
        }
    }

    /// `files` を置いた一時フォルダで `selected` を選んだときの確認対象（ファイル名）。
    fn conflicts_in(selected: &str, files: &[&str]) -> Vec<String> {
        let dir = tempfile::TempDir::new().unwrap();
        for f in files {
            std::fs::write(dir.path().join(f), "old").unwrap();
        }
        let selected = dir.path().join(selected);
        existing_conflicts(&selected, &save_targets(&selected))
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn conflicts_are_the_existing_files_the_save_dialog_does_not_confirm() {
        assert!(conflicts_in("x.csv", &[]).is_empty());
        assert!(
            conflicts_in("x.csv", &["x.csv"]).is_empty(),
            "選んだ CSV そのものは保存画面が確認する"
        );
        assert_eq!(conflicts_in("x.csv", &["x_条件.json"]), ["x_条件.json"]);
        assert_eq!(
            conflicts_in("x.csv", &["x_スキップ.csv"]),
            ["x_スキップ.csv"]
        );
        assert_eq!(conflicts_in("x", &["x.csv"]), ["x.csv"]);
        assert_eq!(
            conflicts_in("x", &["x.csv", "x_スキップ.csv", "x_条件.json"]),
            ["x.csv", "x_スキップ.csv", "x_条件.json"]
        );
    }

    /// 有無を確かめられないファイルは、確認なしで書かないように「ある」とみなす。
    /// NUL を含むパスは OS に渡す前にエラーになるので、その代わりに使う。
    #[test]
    fn unverifiable_files_are_treated_as_conflicts() {
        let selected = Path::new("x\0.csv");
        let targets = save_targets(selected);
        assert_eq!(
            existing_conflicts(selected, &targets),
            [targets.skipped_csv.clone(), targets.criteria_json.clone()]
        );
    }

    /// 古いスキップ一覧は、今回のスキップが 0 件なら「削除」、1 件以上なら「置き換え」と示す。
    #[test]
    fn overwrite_message_says_whether_the_old_skip_list_is_deleted() {
        let targets = save_targets(Path::new("C:\\out\\x.csv"));
        let conflicts = vec![targets.skipped_csv.clone(), targets.criteria_json.clone()];

        let line = |msg: &str, name: &str| {
            msg.lines()
                .find(|l| l.contains(name))
                .unwrap_or_else(|| panic!("{name} が無い: {msg}"))
                .to_string()
        };
        let none = overwrite_message(&conflicts, &targets, 0);
        assert!(line(&none, "x_スキップ.csv").contains("削除"), "{none}");
        assert!(!line(&none, "x_条件.json").contains("削除"), "{none}");
        assert!(!none.contains("C:\\out"), "ファイル名だけを並べる: {none}");

        let some = overwrite_message(&conflicts, &targets, 2);
        assert!(!some.contains("削除"), "{some}");
        assert!(line(&some, "x_スキップ.csv").contains("置き換え"), "{some}");
    }

    #[test]
    fn save_writes_results_and_criteria_but_no_skip_list_without_skips() -> std::io::Result<()> {
        let dir = tempfile::TempDir::new()?;
        let form = FormState {
            search_pattern: "語句".to_string(),
            ..Default::default()
        };
        let targets = save_targets(&dir.path().join("x.csv"));

        save_results(
            &targets,
            &[result_with_terms(&["a"])],
            &[],
            dir.path(),
            &form,
        )?;

        assert_eq!(read_rows(&targets.results_csv)?.len(), 2);
        let saved = crate::session::load_session(&targets.criteria_json)?;
        assert_eq!(saved.search_pattern, "語句");
        assert!(!targets.skipped_csv.exists(), "スキップが空なら作らない");
        Ok(())
    }

    /// 条件 JSON を保存できないときは、CSV も書かない（新しい CSV と古い条件が組になって
    /// 残らないようにするため）。前回の 3 ファイルはそのまま残る。
    #[test]
    fn save_with_refused_criteria_writes_nothing_and_keeps_the_old_files() -> std::io::Result<()> {
        let dir = tempfile::TempDir::new()?;
        let form = FormState {
            search_pattern: "a".repeat(100_001),
            ..Default::default()
        };
        let targets = save_targets(&dir.path().join("x.csv"));
        let all = [
            &targets.results_csv,
            &targets.skipped_csv,
            &targets.criteria_json,
        ];
        for path in all {
            std::fs::write(path, "old")?;
        }

        let err = save_results(
            &targets,
            &[result_with_terms(&["a"])],
            &[],
            dir.path(),
            &form,
        )
        .expect_err("条件は保存できない");

        assert_eq!(
            err.to_string(),
            "検索パターンが長すぎます（上限 100,000 文字）"
        );
        for path in all {
            assert_eq!(std::fs::read_to_string(path)?, "old", "{path:?}");
        }
        Ok(())
    }

    #[test]
    fn save_without_skips_deletes_only_the_old_skip_list_of_the_same_name() -> std::io::Result<()> {
        let dir = tempfile::TempDir::new()?;
        for f in ["x_スキップ.csv", "other_スキップ.csv", "skipped.csv"] {
            std::fs::write(dir.path().join(f), "old")?;
        }

        save(dir.path(), "x.csv", &[], &[], dir.path())?;

        assert!(!dir.path().join("x_スキップ.csv").exists());
        assert!(dir.path().join("other_スキップ.csv").exists());
        assert!(dir.path().join("skipped.csv").exists());
        Ok(())
    }

    /// 付随ファイルが行き先のないリンクなら、リンク先を作らず、結果 CSV も書かない。
    #[cfg(windows)]
    #[test]
    fn save_writes_nothing_when_a_companion_file_is_a_dangling_link() {
        for companion in ["x_条件.json", "x_スキップ.csv"] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let victim = outside.path().join("victim");
            if !crate::test_links::symlink_file(&dir.path().join(companion), &victim) {
                return;
            }

            let skipped = one_skip("a.docx");
            let error = save(dir.path(), "x.csv", &[], &skipped, dir.path())
                .err()
                .expect("失敗するはず");

            assert!(error.to_string().contains(companion), "{error}");
            assert!(error.to_string().contains("リンク"), "{error}");
            assert!(!victim.exists(), "{companion}: リンク先ができた");
            assert!(!dir.path().join("x.csv").exists(), "{companion}");
        }
    }

    /// ジャンクションもリンクとして断る。スキップが 0 件でも、リンクは消さない。
    #[cfg(windows)]
    #[test]
    fn save_keeps_a_junction_in_place_of_a_companion_file() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("x_スキップ.csv");
        crate::test_links::junction(&link, &dir.path().join("missing"));

        assert!(save(dir.path(), "x.csv", &[], &[], dir.path()).is_err());

        assert!(std::fs::symlink_metadata(&link).is_ok(), "リンクを消した");
        assert!(!dir.path().join("x.csv").exists());
    }

    /// 保存の前の検査は、`.csv` を足して作った結果 CSV も対象にする。選んだパスは対象にしない。
    #[cfg(windows)]
    #[test]
    fn link_check_covers_the_files_the_user_did_not_select() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let check = |name: &str| {
            let selected = dir.path().join(name);
            reject_link_targets(&selected, &save_targets(&selected))
        };
        assert!(check("x").is_ok());

        crate::test_links::junction(&dir.path().join("x.csv"), &missing);
        let error = check("x").expect_err("足した .csv がリンク");
        assert!(error.to_string().contains("x.csv"), "{error}");
        assert!(check("x.csv").is_ok(), "選んだパスそのもの");

        for name in ["y_条件.json", "z_スキップ.csv"] {
            crate::test_links::junction(&dir.path().join(name), &missing);
        }
        assert!(check("y.csv").is_err());
        assert!(check("z.csv").is_err());
    }

    /// 属性を読めないリンクは `try_exists` が `false` になるので、確かめられなければ書かない。
    #[cfg(windows)]
    #[test]
    fn save_writes_nothing_when_a_companion_file_cannot_be_checked() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        let link = dir.path().join("x_条件.json");
        if !crate::test_links::symlink_file(&link, &victim) {
            return;
        }
        let mut denied = crate::test_links::Denied::default();
        denied.hide_attributes(&link);

        let error = save(dir.path(), "x.csv", &[], &[], dir.path())
            .err()
            .expect("失敗するはず");

        assert!(error.to_string().contains("x_条件.json"), "{error}");
        assert!(error.to_string().contains("確認できない"), "{error}");
        assert!(!victim.exists(), "リンク先ができた");
        assert!(!dir.path().join("x.csv").exists());
    }

    /// 古いスキップ一覧が消せないときは、保存エラーにする。
    #[test]
    fn save_reports_an_old_skip_list_that_cannot_be_deleted() -> std::io::Result<()> {
        let dir = tempfile::TempDir::new()?;
        // ディレクトリは remove_file で消せない
        std::fs::create_dir(dir.path().join("x_スキップ.csv"))?;

        assert!(save(dir.path(), "x.csv", &[], &[], dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn save_touches_nothing_else_when_the_results_csv_cannot_be_written() -> std::io::Result<()> {
        for skipped in [Vec::new(), one_skip("a.docx")] {
            let dir = tempfile::TempDir::new()?;
            // 同名のディレクトリがあると、結果 CSV は作れない
            std::fs::create_dir(dir.path().join("x.csv"))?;
            std::fs::write(dir.path().join("x_スキップ.csv"), "old skip")?;
            std::fs::write(dir.path().join("x_条件.json"), "old json")?;

            assert!(save(dir.path(), "x.csv", &[], &skipped, dir.path()).is_err());

            let read = |f: &str| std::fs::read_to_string(dir.path().join(f));
            assert_eq!(read("x_スキップ.csv")?, "old skip", "{skipped:?}");
            assert_eq!(read("x_条件.json")?, "old json", "{skipped:?}");
        }
        Ok(())
    }

    /// スキップ一覧のパスは検索フォルダを付けたフルパスにする。絶対パスの項目は変えない。
    #[test]
    fn skip_list_paths_are_joined_with_the_search_folder() -> std::io::Result<()> {
        let dir = tempfile::TempDir::new()?;
        let skipped = vec![
            ("sub\\a.docx".to_string(), "理由".to_string()),
            ("D:\\other\\b.docx".to_string(), "理由".to_string()),
            ("\\\\server\\share\\c.docx".to_string(), "理由".to_string()),
        ];

        let targets = save(
            dir.path(),
            "x.csv",
            &[],
            &skipped,
            Path::new("C:\\searched"),
        )?;

        let rows = read_rows(&targets.skipped_csv)?;
        let paths: Vec<&str> = rows.iter().skip(1).map(|r| &r[0]).collect();
        assert_eq!(
            paths,
            [
                "C:\\searched\\sub\\a.docx",
                "D:\\other\\b.docx",
                "\\\\server\\share\\c.docx",
            ]
        );
        Ok(())
    }

    #[test]
    fn sanitize_csv_quotes_fullwidth_formula_prefixes_and_line_feed() {
        for value in ["＝1+1", "＋1", "－1", "＠x", "\n=1+1"] {
            assert_eq!(sanitize_csv(value), format!("'{value}"), "{value:?}");
        }
        for value in ["a＝1", "a\nb", "ａ"] {
            assert_eq!(sanitize_csv(value), value, "{value:?}");
        }
    }

    /// S-3: 数式として解釈されうる値で始まるセルは、全列・両 CSV でシングルクォートが前置される。
    /// ファイル名は攻撃者が自由に付けられるため、ヒット内容の列だけでなくパス系の列も対象。
    /// スキップ一覧のパスは消毒の前にフルパスにするので、先頭が数式文字になるのは
    /// 検索フォルダが相対パス（`=root`）のとき。
    #[test]
    fn csv_formula_prefix_is_neutralized_in_every_column() -> std::io::Result<()> {
        let dir = tempfile::TempDir::new()?;
        let result = MatchResult {
            file_path: "=cmd|' /c calc'!A1".to_string(),
            file_name: "+evil.xlsx".to_string(),
            sheet_or_section: "-sheet".to_string(),
            location: "@A1".to_string(),
            item_type: ItemType::Cell,
            highlighted: "=1+1".to_string(),
            full_value: "\t=1+1".to_string(),
            matched_terms: vec!["\r=x".to_string()],
        };
        let skipped = vec![("bad.docx".to_string(), "@reason".to_string())];

        let targets = save(dir.path(), "x.csv", &[result], &skipped, Path::new("=root"))?;

        for (path, fixed_column) in [
            // item_type（種別）は固定ラベルなので対象外
            (&targets.results_csv, Some(4)),
            (&targets.skipped_csv, None),
        ] {
            let rows = read_rows(path)?;
            assert_eq!(rows.len(), 2, "{path:?}");
            for (i, cell) in rows[1].iter().enumerate() {
                if Some(i) == fixed_column {
                    continue;
                }
                assert!(
                    cell.starts_with('\''),
                    "{path:?} 列{i} にクォートが前置されていない: {cell:?}"
                );
            }
        }
        Ok(())
    }
}
