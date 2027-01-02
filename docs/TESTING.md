# OfficeGrep — テストガイド

## テストは tests/integration/ の1バイナリと src/ 内インライン単体テストの二層構造

統合テストは **`tests/integration/` 配下の 1 テストバイナリ**に束ねてある。
`tests/integration/main.rs` が各ファイルを `mod` で宣言する。**束ねている理由・
cargo のターゲット認識の仕組み・実測値は `tests/integration/main.rs` の
冒頭コメントが正典**（ここには再掲しない）。例外は `tests/match_memory.rs` で、確保量を数えるために
メモリの割り当て（`#[global_allocator]`）を差し替えるので、別のバイナリにしている。

```
tests/
├── match_memory.rs         # 照合で確保するメモリの量（DP-SEARCH-1）。単独のテストバイナリ
├── fixtures/               # テスト用 Office ファイル（既定は git 管理外。詳細は本ファイル末尾「fixtures ファイルの追加方法」）
│   ├── GIF/                # 実ファイルスモークテスト用（git 管理外、手動配置）
│   ├── external_corpus/    # Apache POI/LibreOffice core 由来の実ファイル（git 管理外、手動配置。詳細: 本ファイル末尾「外部OSS実ファイル fixture」）
│   └── test_sample.xls     # `.xls` パーサー用の唯一の実ファイル fixture（例外的に git 管理。理由は同上）
└── integration/                 # ← ここ全体で 1 テストバイナリ（--test integration）
    ├── main.rs                  # 束ね役（mod 宣言 + mod 漏れガード。束ねる理由もここ）
    ├── common.rs                # 共有ヘルパー（build_zip / write_tempfile / make_temp_txt）
    ├── office_integration.rs    # OOXML（docx/xlsx/pptx）横断の統合テスト
    ├── odf_integration.rs       # ODF（odt/ods/odp）横断の統合テスト
    ├── extraction_coverage.rs   # H&F・ノート・マスター等の抽出カバレッジ
    ├── xml_truncation.rs        # 途中で壊れた XML の警告・ファイル単位の失敗（6 形式、DP-XML-9）
    ├── search_conditions.rs     # 検索条件・大文字小文字・フィルタ・キャンセル・無効globパターン
    ├── search_progress_cancel.rs
    │                            # 進捗通知（Progress/CurrentFile）・キャンセル時に処理へ入らないこと
    │                            # 並列/逐次の両パスを踏むフィクスチャ（.doc を1件混ぜる）
    ├── file_not_contains.rs     # ファイル除外条件（2パス目検索）の統合テスト
    ├── exclude_pattern.rs       # 除外パターン（行内容フィルタ）動作テスト
    ├── external_corpus.rs       # 外部OSS実ファイルスモークテスト（ignored、要手動配置。GIF/と同様）
    ├── docx_parser.rs           # DOCX パーサー XML 入力単体テスト
    ├── pptx_parser.rs           # PPTX パーサー単体テスト
    ├── pdf_memory.rs            # pdf_oxide のフォントキャッシュを無効にしていること（DP-PDF-6）
    ├── pdf_table_duplicate.rs   # PDF 表の二重出力回帰テスト
    ├── text_encoding.rs         # UTF-8 BOM/SJIS/UTF-16LE エンコーディング判定
    ├── width_normalize.rs       # 全角半角正規化テスト
    ├── security.rs              # セキュリティ制約 S-9/S-12/S-13 の回帰テスト
    ├── csv_output.rs            # CSV 出力・マーカー変換・インジェクション対策
    ├── search_controller.rs     # SearchController ライフサイクルテスト
    ├── session_migration.rs     # セッション保存・読み込みテスト
    └── gif_realworld.rs         # 実ファイルスモークテスト（ignored、要手動配置）
```

**ファイルを追加したら `main.rs` に `mod` を 1 行足すこと。** 忘れると
そのファイルはコンパイルもされず、**エラーにもならず黙って無視される**。
これは `main.rs` のガードテスト `every_test_file_is_declared_as_a_mod`
が検出する（ディレクトリの `.rs` 一覧と `main.rs` 自身の `mod` 宣言を突き合わせる
ので、この検査自体の保守は不要）。

**`tests/` はここまで。** これとは別に `src/` 内の 22 ファイルに `#[cfg(test)]` インライン単体テストが数百件存在する（例: `src/matcher.rs` の ReDoS 対策境界値、`src/xml_util.rs` の run フィルタリング、`src/odf/odt.rs` の隠しテキスト等）。正確な件数は `cargo test` の実行結果を参照（ここに固定数値は書かない — 追加のたびにズレるため）。パーサー内部の非公開ヘルパーを直接検証したい場合はまず対象ファイルの `#[cfg(test)] mod tests` を確認する。

### `app_logic.rs` のテストは `src/` の中だけに置く

`app_logic.rs` の純粋関数のテストは `src/app_logic.rs` の `#[cfg(test)]` に置き、`tests/integration/` に同じ関数のテストを作らない。変異検査（cargo-mutants）は `--lib` のテストだけで判定するので、統合側に置いたテストは検査に使われないためである。GUI が使う関数を外から呼べることは、`crates/gui` のコンパイルで確かめられる。例外は S-9 の `is_unc_path` で、入力を網羅したテストは `security.rs` の `s9_*` に、変異検査用のテストは `src/` にある（`s9_*` を重複とみなして消さないこと）。以前は両方に置いていた経緯は `CHANGELOG.md`（2026-12-31）を参照。

---

## テスト実行コマンド

```bash
# 全テスト（通常）
cargo test

# 特定ファイルのみ（統合済みなので --test integration + モジュール名フィルタ）
cargo test --test integration docx_parser::
cargo test --test integration search_conditions::

# テスト名でフィルタ
cargo test paragraphs_plain_text

# スモークテスト（tests/fixtures/GIF/ が必要）
cargo test --test integration -- --ignored gif_realworld::

# ミューテーション検査（詳細は下記「ミューテーション検査」）
git diff > /tmp/d.diff
cargo mutants --list --in-diff /tmp/d.diff        # 候補の列挙（1 秒）
cargo mutants --in-diff /tmp/d.diff -f src/zip_util.rs   # 実行（1 候補 約 7〜8 秒）
```

---

## テストの種類と使い分け

### 1. XMLパーサー単体テスト（`docx_parser.rs` / `pptx_parser.rs`）

ファイルを使わず XML 文字列を直接渡してパーサー関数を検証する。
追加コストが最小で、エッジケースを網羅するのに適している。

```rust
use office_grep::word::docx::extract_paragraphs;

#[test]
fn 取り消し線テキストはスキップされる() {
    let xml = r#"<root>
        <w:p>
            <w:r><w:rPr><w:strike/></w:rPr><w:t>消えるべきテキスト</w:t></w:r>
            <w:r><w:t>残るべきテキスト</w:t></w:r>
        </w:p>
    </root>"#;
    let result = extract_paragraphs(xml, /* skip_strikethrough= */ true);
    assert_eq!(result, vec!["残るべきテキスト"]);
}
```

### 2. メモリ上 ZIP 構築テスト（`extraction_coverage.rs` / `odf_integration.rs`）

実ファイルを用意せず、`zip` クレートでメモリ上に最小構成の ZIP を構築して
パーサー関数を直接呼び出す手法。`extraction_coverage.rs` がこのパターンの主要な実装例。

`build_zip` / `write_tempfile` / `make_temp_txt` は `tests/integration/common.rs` に
共通化してある。新しいテストファイルでは複製せず `use crate::common::...` で使う。

```rust
use office_grep::excel::xlsx::search_xlsx_file;
use office_grep::matcher::build_pattern;

use crate::common::{build_zip, write_tempfile};

// ─── テスト例: include_formulas フラグの動作確認 ───────────
const SHEET_WITH_FORMULA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1"><f>SUM(A2:A3)</f><v>0</v></c></row>
  </sheetData>
</worksheet>"#;

#[test]
fn xlsx_formula_hit_when_include_formulas_true() {
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_FORMULA),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        include_formulas: true,     // ← 検証したいフラグ
        target_excel: true,
        search_timeout_secs: 10,
        ..Default::default()        // ← 必須: フィールド追加時のコンパイルエラー防止
    };
    let pattern = build_pattern("SUM", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(!results.is_empty());
    drop(dir); // ← 必須: TempDir を明示的に drop して一時ファイルを削除
}
```

**このパターンの利点:**
- 実ファイルを git に置かなくてよい（バイナリ追加不要）
- テストしたい分岐だけを含む最小 XML を定義できる
- フラグの ON/OFF、非表示属性、セキュリティ拒否パスを独立して検証できる

**ODF 形式の場合は `META-INF/manifest.xml` が必須:**

```rust
fn build_ods_with_hidden_sheet() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;
    build_zip(&[("META-INF/manifest.xml", manifest_xml), ("content.xml", CONTENT_XML)])
}
```

### 3. ファイルベース統合テスト（`office_integration.rs` / `extraction_coverage.rs`）

`tests/fixtures/` にある実際の Office ファイルを `SearchCriteria` 経由で検索し、
結果を検証する。

```rust
use office_grep::criteria::SearchCriteria;
use std::path::Path;

fn make_criteria(dir: &Path, pattern: &str) -> SearchCriteria {
    SearchCriteria {
        folder_path: dir.to_path_buf(),
        search_pattern: pattern.to_string(),
        target_excel: true,
        // フィールド追加に強いよう ..Default::default() を使う
        ..Default::default()
    }
}
```

> **重要:** `SearchCriteria` の構築は必ず `..Default::default()` を末尾に付ける。
> フィールドが追加された際に全テストでコンパイルエラーが出るのを防ぐため。

### 4. SearchController ライフサイクルテスト（`search_controller.rs`）

egui に依存しない `SearchController` の状態遷移を検証する。
`is_running()` / `reset()` / `poll()` の動作を単体で確認できる。

### 5. スモークテスト（`gif_realworld.rs`）

`tests/fixtures/GIF/` に配置した実ファイル群を走査して、パーサーがクラッシュしないことを確認する。
`#[ignore]` が付いているため通常の `cargo test` では実行されない。

**実行するには:**
1. 実際の Office ファイルを `tests/fixtures/GIF/` に配置する
2. `cargo test --test integration -- --ignored gif_realworld::` で実行

同じ位置づけの外部OSS実ファイル版は `external_corpus.rs`（下記「外部OSS実ファイル fixture
（external_corpus/）」参照）。

### 6. UI レイアウト・操作テスト（`crates/gui/src/` 各モジュールの `#[cfg(test)] mod tests` と、共通部品 `test_support.rs`）

egui_kittest でウィンドウのレイアウト回帰とウィジェットの sense を検証する。`tests/` には
出さない。検証対象は gui クレート内部のレイアウト計算であって公開 API ではないため。
テストは対象のモジュールに置く（`input_panel.rs` / `results_toolbar.rs` / `results_view.rs` /
`detail_pane.rs`）。複数のモジュールにまたがる最小ウィンドウの受け入れテストは `app.rs` にある。

**共通部品は `crates/gui/src/test_support.rs`（`#[cfg(test)]`）にある。** 各モジュールの
テストはここから使う。主なもの:

- `app_harness(size, state)`: ハーネスを組み立てる。本番と同じ設定
  （`theme::configure_context`。日本語フォントだけは `assets/NotoSansJP.ttf`。`ARCHITECTURE.md` DP-UI-18）を積み、`with_size` でウィンドウサイズを固定する。
- `default_window()` / `min_window()`: サイズ。`app.rs` の `DEFAULT_WINDOW_SIZE` /
  `MIN_WINDOW_SIZE` と同一（テスト側に literal を書かない）。
- `state_with_hits(&[(ファイル名, 件数)])`: 各ファイルに n 件ずつヒットを積んだ完了済みの状態。
  ヒット j 件目の場所は `段落 j`、該当箇所は `本文 g`（g は通し番号）。`state_with_one_excel_hit()` は
  Excel 1 件（場所の表示ラベルは `EXCEL_HIT_CELL_LABEL`）。
- `click_at` / `double_click_at` / `double_click_button_at`: 要素の外側の位置や、右ダブルクリックなど
  kittest の Node にない操作。
- `record_open` / `opened_paths` と `record_office_open` / `office_opens`: `AppState.open_path` /
  `open_office` に差し込む記録用の関数。実際にアプリや Excel を起動せず、渡された引数だけを検証する。
- `copied_text`: 直近フレームでコピーされた文字列。

ウィンドウサイズを変えられることがこの種のテストの要で、「低いウィンドウでボタン行が
消える」「結果があるのに行が 1 件も描画されない」といった回帰を再現できる。

パネルは AccessKit のノードにならないので、パネル内の最後のウィジェットの `rect()` を
代理基準にする（例: チップ行の `CHIP_ADVANCED`。「条件を保存」は ☰ メニューの中にあり、
閉じている間は描かれないので基準にならない）。セレクタに使う文字列は const に切り出して
UI 側と共有する（テスト側に literal を二重に書くと、文言変更でセレクタが黙って外れる）。
チップのアクセシブルな名前は要約（`すべて` など）が変わっても動かないよう、完全一致の
定数（`CHIP_TYPES` など）にしてあり、`get_by_label` で引く。

「上限式の言い換え」をアサーションにしない。実装が `x <= f(h)` で配置しているとき、
テストで `x <= f(h)` を検証しても実装式を書き写しただけで、その式が**目的を満たすか**は
何も見ていない。目的（例: 結果行が実際に見えるか）を直接観測する形に置き換える。
egui_table はビューポートに入る行だけを構築するので、行のノードの有無がその観測になる
（ヘッダー行は領域が潰れても描かれるため、ヘッダーでは検出できない）。
観測する位置も目的に合わせる。「見えているか」を見たいなら比較相手は画面下端ではなく
それを覆う下部パネルの上端で、画面下端と比べるとパネルの裏に隠れていても通ってしまう。

**判断基準**は「その式が境界として実在するか」で、実在しないなら言い換えである。
かつては、入力パネルの上限がパネルの `set_clip_rect` の境界そのもので（超えたウィジェットは
操作不能になる）、上限式との比較が例外として許されていた。入力パネルが `min_size` /
`max_size` を持たなくなって境界が無くなり、例外も無くなった。現在の
`input_panel_fits_its_budget_in_the_minimum_window` が比べる `INPUT_PANEL_BUDGET` は、
実装の式ではなく仕様の予算値（最小ウィンドウで入力部が使ってよい高さ）なので、
言い換えには当たらない。

振る舞いを直接観測すること。「ノードが存在する」だけの検証では、`sense` が
無くても緑になる（sense の無い `Label` でも AccessKit ノードは生成されるため）。
クリックの検証は `harness.output().platform_output.commands` に `OutputCommand` が
積まれたかを見る。

`run()` と `step()` の使い分け: 状態（rect・フォーカス）を確認する用途では `run()` を使う
（リペイント要求が収まるまでフレームを進める）。`click()` の直後は `run()` ではなく
`step()` を 1 回だけ呼ぶ。`run()` は複数フレーム進むため、`clicked()` が true になる
「離す」フレームの直後にもう1フレーム進んでしまい、クリップボードコマンドのような
単発の `platform_output` が次のフレームの出力で上書きされて消える。`click()` が積む
3 イベント（hover/press/release）は `step()` 1 回の内部ループで処理され切るため、
`step()` 1 回で「離す」フレームの出力がそのまま残る。

**書いたら必ず意図的に壊して、落ちることを確認する。** 通ることは、そのテストが
目的の壊れ方を捕まえる証拠にはならない（詳細な考え方は下記「テストを書く際の注意事項」の
「緑」と「弁別している」は別物）。

### 7. 性質テスト（proptest。`matcher.rs` の `property_tests`）

入力を機械に生成させ、「どんな入力でも成り立つべき性質」を確かめる。手書きの例は書いた人が
思いついた入力しか試さないので、仕様を決めた段階で想定しなかった入力（分解形の本文など）は
例のテストでは見つからない。今ある性質と仕様は `ARCHITECTURE.md` DP-SEARCH-1「正規化の単位」。

- **文字の生成は重み付けする。** 任意の Unicode（`any::<char>()`）だけでは、半角カナ＋濁点・
  結合文字・ハングル字母といった境目をほとんど引かない。`text_char()` のように境目の文字を混ぜる。
  それでも連続して初めて意味を持つ並び（字母 ᄀ + ᅡ）はめったに出ないので、そうした分岐は
  手書きの例でも押さえる（`normalized_with_map_composes_hangul_jamo` は、合成の判定を外すと
  性質テストは通ったままだったので足した。その後、オリヤ文字の母音記号の組を生成に足し、
  性質テストでも拾えるようになった）。
- **「見つかるか」と「どこに印が付くか」は別の性質。** `.is_some()` だけを見る性質テストは、
  印の位置の欠陥（まとまりの途中で終わる一致の印が空になる）を拾えなかった。出力の中身まで
  見る性質（`highlighted_mark_alone_matches_the_term`）を別に置く。
- **最小の反例は、最も重要な反例とは限らない。** proptest は失敗した入力を縮めるので、毎回いちばん
  単純な境目に落ち着き、ほかの種類の失敗が隠れる。落ちたら、文字の集合を絞った一時的なテストで
  分類してから直す。
- **失敗した入力は `proptest-regressions/` に保存される。** git 管理に含める（次回以降、先に再生される）。
- **件数を増やして回す:** `PROPTEST_CASES=5000 cargo test -p office_grep --lib property_tests`（既定は 256 件）。

---

## ミューテーション検査（テストが本当に守っているかの確認）

「書いたら意図的に壊して落ちることを確認する」（上記「6. UI レイアウト・操作テスト」末尾）
を、変更範囲に対して**選び漏らさず**行うための手順。`cargo-mutants` を使う。

必須ではない。パーサーの判定ロジックや、コンパイラが守れない意味論を触ったときに使う。

### 使い方

```bash
git diff > /tmp/d.diff          # 未コミットの変更を対象にする場合
git diff --cached > /tmp/d.diff # ステージ済みの変更を対象にする場合（レビュー依頼の前）
git show HEAD > /tmp/d.diff     # 直前のコミットを対象にする場合

# 候補の列挙（ビルドしないので 1 秒）
cargo mutants --list --in-diff /tmp/d.diff

# 実行。-f（ファイル）や -F（正規表現）で絞る
cargo mutants --in-diff /tmp/d.diff -f src/zip_util.rs
```

設定は `.cargo/mutants.toml`（GUI クレートと COM スタブを除外）。
生成物 `mutants.out/` は gitignore 済み。

**diff を取った後にソースを変えると、`--in-diff` は「diff の内容とソースが一致しない」で止まる。**
missed を潰すテストを足した後の再実行は `--in-diff` を外し、`-f`（ファイル）と `-F`（関数名の正規表現）で
対応前の missed をすべて含む範囲に絞る（2026-08-28 の実例は `CHANGELOG.md`「ミューテーション検査で名指しされたテストの不足を解消」）。

**missed を潰すテストは `src/` 内の `#[cfg(test)] mod tests` に置くこと。**
`.cargo/mutants.toml` の `additional_cargo_test_args = ["--lib"]` により判定は
lib テストだけで行われるため、`tests/integration/` にどれだけ手厚いテストがあっても
missed は missed のまま変わらない（2026-08-28、`WmlRunState` の `exclude_hidden`
分岐が実際にこれで missed だった）。

### コスト（2026-08-28 実測）

| 規模 | 所要 |
|------|------|
| `--list`（候補列挙のみ） | 1 秒（ビルドしない） |
| ベースラインビルド | 約 90 秒（実行 1 回につき 1 度） |
| 1 候補あたり | **約 7〜8 秒**（build + test の合計） |
| `src/zip_util.rs` の 43 候補 | 約 7 分 |
| `src/xml_util.rs` の 50 候補 | 約 8 分 |

1 ファイル分なら数分で終わるため、**変更したファイルを 1 つずつ回すのが基本**。
参考として、quick-xml 0.42 移行のコミット差分全体は 629 候補あり、上記単価からの
外挿で約 75〜85 分になる（実測ではなく外挿）。差分全体を一度に回すなら放置前提で。

この単価はパーサー層（ルートクレート）の値。ゼロからのベースラインビルドが
87〜104 秒に収まっていることが、eframe/egui がビルド対象に入っていない根拠になる。
GUI クレートを対象にすれば egui のビルドを伴うため単価は上がるはずだが、未計測
（`.cargo/mutants.toml` で除外しているため）。

### 結果の読み方

- **missed が出たら**、そのミューテーションを殺すテストが無いということ。
  「テストが弱い」ではなく「**具体的にどの入力が欠けているか**」の情報として読む。
  例（2026-08-28、`src/zip_util.rs`）: `parse_core_props` の対象 5 フィールドのうち
  `title` / `subject` / `creator` は caught だったが `keywords` / `description` は
  missed だった。この 2 つを削除しても気づけるテストが無い、と名指しされたことになる
  （この不足は同日中に解消済み。詳細は `CHANGELOG.md`）。
- **unviable** はコンパイルが通らないミューテーション。テストの問題ではないので無視してよい。
- **等価ミューテーション（観測可能な差が無く、殺せない missed）が混ざる。**
  missed を全滅させることを目標にしないこと。実例（2026-08-28、`src/xml_util.rs`）:
  `"r" if self.in_r => { self.in_r = false; None }` のガードを `true` に潰すもの。
  ガードが偽になるのは `in_r` がすでに `false` のときだけで、そのとき
  `self.in_r = false` は no-op、アームもフォールスルー `_` も等しく `None` を返す。
  こういう候補は「対応不能」と理由付きで記録して打ち切る。
- **caught の内訳は出ない。** `cargo-mutants` は caught / missed しか報告しないため、
  「どのテストが捕まえたか」を知りたいときは下記「手で潰す」で確認する。

### 手で潰す（どのテストが捕まえるかを知りたいとき）

`cargo-mutants` は「守られているか」しか答えない。**どのテストが守っているか**を知りたい
ときだけ手で潰す。狙うのは**コンパイラが検出できない意味論**（「エスケープ済み/解除済み」
「デコードの有無」「境界を含む/含まない」のような、型は同じまま結果だけ変わる箇所）。

1. 潰す変更に `// MUTATION` とコメントを付ける
2. `cargo test --lib` を回して**落ちたテスト名を記録する**
3. 元に戻す
4. `grep -rn "MUTATION" src/ crates/` で残留ゼロを確認する

4 を省かない。フォーマッタ（保存時の自動整形など）が編集後にファイルを書き換えることが
あり、その場合 3 の復元が意図した箇所に当たらないことがある。

**落ちたテストの顔ぶれを読む。** 実例（2026-08-27、quick-xml 0.42 移行）:
`zip_util::resolve_ref` を `None` に潰したところ、狙っていた `entity_ref_concatenated`
に加えて**条件付き書式のテスト 2 件**が落ちた。`<formula>A1&gt;100</formula>` の
比較演算子が `Event::GeneralRef` として届いており、この経路が稀なエッジケースではなく
xlsx の主要動線だと分かった。

### 補足: GUI クレートのモジュールは `--lib` では検証できない

`crates/gui` は **lib ターゲットを意図的に持たない**（bin のみ。理由は
`crates/gui/Cargo.toml` 冒頭のコメント）。したがって GUI 側のモジュールは
`cargo test --lib` の対象外で、残すとテストの質と無関係に必ず missed になる。
`.cargo/mutants.toml` の `exclude_globs` で除外してあるのはそのため
（UI の検証方針は上記「6. UI レイアウト・操作テスト」）。

### 補足: 設定ファイルに書けないオプションがある

`jobserver_tasks` を `.cargo/mutants.toml` に書くと `unknown field` で
**コマンド全体がエラー終了する**（除外設定だけが静かに外れるのではなく、
1 件も列挙・実行されない）。`--jobserver-tasks 1` はコマンドラインで渡すこと。

これは並列ビルドが `E0463 can't find crate` で失敗する場合の回避策。現在の構成では
発生しないが、再発したときの復旧経路として残しておく（経緯は `CHANGELOG.md` の
2026-08-27「ミューテーション検査に cargo-mutants を導入」）。

---

## fixtures ファイルの追加方法

**`tests/integration/` 配下の統合テストは実ファイル fixture を使わない。** XML 文字列直渡し
（`docx_parser.rs` / `pptx_parser.rs`）、メモリ上 ZIP 構築（`extraction_coverage.rs` /
`odf_integration.rs` 等、上記「2. メモリ上 ZIP 構築テスト」参照）、または PDF の場合は
最小構成のバイト列を直接組み立てる合成 PDF ビルダー（`pdf_table_duplicate::build_pdf`。
タグなし・非圧縮・Courier の最小 PDF を `content`（PDF コンテンツストリーム文字列）から
生成する。`pub(crate)` にしてあり `file_not_contains.rs` の DP-PDF-5 回帰テストからも再利用
している）のいずれかで完結しており、`tests/fixtures/` の実ファイルパスを参照する統合テストは、
`#[ignore]` の `gif_realworld.rs`（下記「スモークテスト用 fixture」参照）を除いて 0 件
（2026-09-09 確認、PDF 合成ビルダーは 2026-09-19 追加）。
新規に統合テストを追加する際も、まずこの3パターンで足りないか検討すること
（fixture 追加は `.gitignore` の例外指定というコストを伴う。下記参照）。

### `src/` 側の `#[cfg(test)]` で実ファイルがどうしても必要な場合

xlsx/docx/pptx はメモリ上 ZIP 構築で代替できるが、`.xls`（BIFF バイナリ形式）は
`calamine` クレートに渡す実ファイルが要る。この用途で `tests/fixtures/` に置いた
ファイルは**既定では git 管理外**（大容量バイナリを避ける方針。`.gitignore` 参照）ため、
このままでは **CI にそのファイルが存在せず、テストは「fixture が無い環境」を通ることになる**。
早期 `return` 等でこれを「スキップ」扱いにすると、CI は緑のまま何も検証しなくなる
（2026-09-09 の監査で `test_sample.xls` がこの状態になっていたと発覚。`src/excel/xls.rs`
参照）。

サイズが小さく（目安: 数十 KB 未満）内容に機密情報を含まない fixture に限り、
`.gitignore` に個別の否定パターンを足して git 管理対象にする:

```gitignore
/tests/fixtures/*
!/tests/fixtures/your_minimal_fixture.xls
```

（`/tests/fixtures/` のような末尾スラッシュのディレクトリ丸ごと除外パターンには
`!` 否定が効かない — Git はディレクトリ自体が除外対象だとその中を走査しない。
`/tests/fixtures/*` へ書き換えてから個別に否定すること。fixture をサブディレクトリに
置く場合はこの1階層下でも同じ問題が起きる。`/tests/fixtures/Sub/*` を追加してから
`!/tests/fixtures/Sub/your_fixture.xlsx` のように、除外対象を1段ずつ緩める必要がある。）

git 管理対象にしたら、テスト側の存在チェック（`if !fixture.exists() { return; }` 等）は
**削除する**。fixture は常に存在する前提が成立するので、チェックを残すと「fixture が
消えたことにテストが気づけない」という別の穴になる。

### スモークテスト用 fixture（GIF/）

実運用に近い本物の Office ファイル群を `tests/fixtures/GIF/` に配置する。
このディレクトリは大容量のバイナリを含むため **git 管理対象外のまま**。取得元は
[digital-go-jp/GIF](https://github.com/digital-go-jp/GIF)（デジタル庁、CC0-1.0）。
CI 環境では `.gitignore` により除外され、`#[ignore]` によって `cargo test` 通常実行の
対象にもならない（実行方法は上記「5. スモークテスト」）。**この構造上、実 Office
ファイルに対する検証は CI の合格判定に含まれない** — 「PR がグリーン」は「合成データ
（XML直渡し・メモリ上ZIP構築）に対して検証済み」を意味し、実ファイルでしか出ない
不具合（実例: `gif_smoke_pptx_smartart_is_searchable` 等）は手動実行でのみ捕捉できる。

### 外部OSS実ファイル fixture（external_corpus/）

`GIF/` と同じ位置づけ（git管理外・手動配置・`#[ignore]`）だが、デジタル庁の GIF ではなく
Apache POI / LibreOffice core の test-data から取得した他プロジェクト起因のファイル。
実行方法は `cargo test --test integration -- --ignored external_corpus::`。

**このセクションが出典・ライセンス・再取得コマンドの正典。** committed なドキュメント
からは常にここを参照すること（`tests/fixtures/external_corpus/` 配下に控えの README は
置かない — git 管理外のディレクトリに置くと fresh clone に存在せず、単一の真実源が
崩れるため）。

| ディレクトリ | 取得元 | ライセンス |
|---|---|---|
| `poi/` | [apache/poi](https://github.com/apache/poi) の `test-data/spreadsheet/` | Apache License 2.0（`legal/LICENSE` で確認） |
| `libreoffice/` | [LibreOffice/core](https://github.com/LibreOffice/core) の `sc/qa/unit/data/xlsx/`・`sd/qa/unit/data/pptx/`・`sw/qa/extras/ooxmlexport/data/` | 複数OSSライセンス混在（プロジェクト全体はMPLv2/LGPLv3+への貢献ライセンスを要求。[libreoffice.org/about-us/licenses](https://www.libreoffice.org/about-us/licenses/)） |

いずれも `raw.githubusercontent.com` の該当パスから直接取得した原本（改変していない、
取得日2026-09-14）。`libreoffice/` 配下のファイル名は取得元のモジュール名を接頭辞に
リネームしている（例: `sc_TableEmptyHeaders.xlsx` は元の `sc/qa/unit/data/xlsx/TableEmptyHeaders.xlsx`）。

**再取得コマンド**（git管理外のため、新しい環境ではこのコマンドで取得する）:

```bash
DEST="tests/fixtures/external_corpus"
mkdir -p "$DEST/poi" "$DEST/libreoffice"

POI_BASE="https://raw.githubusercontent.com/apache/poi/trunk/test-data/spreadsheet"
for f in Tables.xlsx ExcelTables.xlsx WithTable.xlsx TablesWithDifferentHeaders.xlsx table-sample.xlsx SingleCellTable.xlsx simple-table-named-range.xlsx; do
  curl -fsSL -o "$DEST/poi/$f" "$POI_BASE/$f"
done

LO_BASE="https://raw.githubusercontent.com/LibreOffice/core/master"
curl -fsSL -o "$DEST/libreoffice/sd_slide-sections.pptx" "$LO_BASE/sd/qa/unit/data/pptx/slide-sections.pptx"
curl -fsSL -o "$DEST/libreoffice/sd_slide-section-test.pptx" "$LO_BASE/sd/qa/unit/data/pptx/slide-section-test.pptx"
curl -fsSL -o "$DEST/libreoffice/sw_glossaryWithEmail.docx" "$LO_BASE/sw/qa/extras/ooxmlexport/data/glossaryWithEmail.docx"
curl -fsSL -o "$DEST/libreoffice/sc_PivotTable_CachedDefinitionAndDataInSync.xlsx" "$LO_BASE/sc/qa/unit/data/xlsx/PivotTable_CachedDefinitionAndDataInSync.xlsx"
curl -fsSL -o "$DEST/libreoffice/sc_TableStyleTest.xlsx" "$LO_BASE/sc/qa/unit/data/xlsx/TableStyleTest.xlsx"
curl -fsSL -o "$DEST/libreoffice/sc_TableEmptyHeaders.xlsx" "$LO_BASE/sc/qa/unit/data/xlsx/TableEmptyHeaders.xlsx"
```

`-fsSL` は必須。`-sL` だけだと404もHTTPエラー本文をそのままファイルに保存し、
終了コード0で成功扱いになる。取得元でパスが移動した場合、この不具合は
無関係な「zip解析失敗」としてテストが落ちる形で顕在化するため、原因の
特定が難しい。

**ファイルと確認済みの内容の対応**（常設テスト対象は各行に印を付けた。それ以外は
目視・一時テストでの確認に留まる）:

| ファイル | 対応する office_grep の機能 | 確認した実データ |
|---|---|---|
| `libreoffice/sd_slide-sections.pptx`（常設テスト対象） | pptx セクション名 | `ppt/presentation.xml` の `<p14:sectionLst>` 内 `<p14:section name="section-demo">` |
| `libreoffice/sd_slide-section-test.pptx` | 同上（同系統の別サンプル） | 同上 |
| `libreoffice/sw_glossaryWithEmail.docx`（常設テスト対象） | docx `word/glossary/`（文書パーツ、`ItemType::BuildingBlock`） | `word/glossary/document.xml` 内 `someone@example.com` |
| `libreoffice/sc_TableEmptyHeaders.xlsx`（常設テスト対象） / `sc_TableStyleTest.xlsx` | xlsx テーブル名 | `xl/tables/table1.xml` の `name`/`displayName` 属性（実ファイルでは常に同値） |
| `poi/ExcelTables.xlsx`（常設テスト対象） | 同上 | `xl/tables/table1.xml` に `name="TableName"` |
| `poi/WithTable.xlsx`, `TablesWithDifferentHeaders.xlsx`, `table-sample.xlsx`, `SingleCellTable.xlsx`, `simple-table-named-range.xlsx` | 同上（未常設化。目視確認のみ） | 同上のパターン |
| `poi/Tables.xlsx` | （テーブルなし。`xl/tables/*.xml` 自体が存在しない） | ファイル名に反してテーブル機能を含まない個体。誤って「テーブルあり」と早合点しないための記録 |
| `libreoffice/sc_PivotTable_CachedDefinitionAndDataInSync.xlsx` | xlsx `pivotCache`（**実装は見送り**。理由・実データの詳細: `docs/KNOWN_LIMITATIONS.md`） | `xl/pivotCache/pivotCacheDefinition1.xml` / `pivotCacheRecords1.xml` |

このうち3項目（xlsx テーブル名・pptx セクション名・docx `word/glossary/`）を
「実ファイルでの検証が未実施」から除外した経緯は `docs/KNOWN_LIMITATIONS.md`・
`docs/PARSERS.md` を参照。

---

## テストを書く際の注意事項

- **パーサーの新機能**: `docx_parser.rs` / `pptx_parser.rs` に XML 単体テストを追加してから実装する（TDD）
- **新しい検索オプション**: `search_conditions.rs` にテストケースを追加する
- **セキュリティ制約（S-1〜S-24、一覧は `docs/SECURITY.md`）の対応テスト:**

  | 制約 | 専用テスト |
  |---|---|
  | S-1 | `zip_util.rs`（`src/`内） |
  | S-3 | `csv_output.rs`、`result.rs`（`src/`内。全列・スキップ一覧 CSV の消毒） |
  | S-4 | `matcher.rs`（`src/`内） |
  | S-5 | `extraction_coverage.rs` |
  | S-6 / S-7 / S-14 | `search_conditions.rs` |
  | S-2 / S-12 / S-13 | `security.rs` |
  | S-9 | `security.rs`、`app_logic.rs`（ミューテーション検査用の lib テスト） |
  | S-10 | `app.rs`（`crates/gui/src/`内） |
  | S-11 | `app_logic.rs`（`src/`内） |
  | S-15 | `app_logic.rs`（判定）、`shell_open.rs`（`src/`内。PIDL と開く前の検査）、`results_view.rs`（`crates/gui/src/`内。開き方） |
  | S-16 | `odf/mod.rs`・`odt.rs`・`ods.rs`・`odp.rs`（`src/`内） |
  | S-17 | `hits.rs`、`parser_registry.rs` と各形式のパーサー（`src/`内の `hit_limit_tests` ほか） |
  | S-18 | `xml_util.rs`（`src/`内の `run_xml_loop_stops_beyond_max_depth` ほか） |
  | S-19 | `session.rs`・`searcher.rs`・`result.rs`・`app_logic.rs`（`src/`内）、`app.rs`（`crates/gui/src/`内。検索を始める前に断る動作） |
  | S-20 | `zip_util.rs`・`xml_util.rs`・`searcher.rs`（`src/`内） |
  | S-21 | `excel/xlsx.rs`・`excel/xlsx_xml.rs`・`odf/ods.rs`・`odf/odt.rs`（`src/`内） |
  | S-22 | `zip_util.rs`・`excel/xlsx.rs`・`powerpoint/pptx.rs`（`src/`内） |
  | S-23 | `zip_util.rs`・各形式のパーサー（`src/`内）、`security.rs` |
  | S-24 | `pdf.rs`（`src/`内） |

  S-8（`office_opener.rs`）のみ例外: `is_office_file` / `normalize_registry_path` 等の機能テストはあるが、シェル非経由起動・レジストリ読み取り専用アクセスという安全性そのものを検証する専用テストは無く、実装レビューでの妥当性確認に留まる。
  - **S-2（ZIP展開サイズ50MB上限）のテスト構成**（2026-09-09。実装は `ARCHITECTURE.md` DP-PARSER-11）: 2層に分かれている。(1) `s2_forged_header_size_does_not_bypass_entry_limit` は宣言サイズを偽った実寸 50MB の xlsx を `search_xlsx_file` に通し、**xlsx が防御を通っているかという配線**を見る（実際に壊れていたのはここ）。(2) 残りの `s2_*` は `read_zip_entry_result_with_limit()` に 64 バイトの上限を注入し、境界値・宣言値の偽装・「不在」と「読み取り失敗」の区別を `MAX_ENTRY_BYTES` に依存せず 0.02 秒で検証する。
  - **上限を超えたパートの通知**（2026-11-06。実装は `ARCHITECTURE.md` DP-PARSER-16）: `s2_oversized_*` などは宣言サイズだけを上限超にした手組みの ZIP を `start_search` に通す。本物の `MAX_ENTRY_BYTES` で、パーサーからスキップ一覧までの配線を見る。`s2_real_oversized_sheet_is_reported` だけは偽装なしの実寸（50MB 超）で、展開前に弾くので 0.2 秒ほどで終わる。
  - **(1) を `#[ignore]` にしていない理由**: 2026-08-12 に見送った根拠は「一時ファイルへの約50MB書き込みコスト」だったが、ZIP bomb はディスク上では小さく（このフィクスチャは約50KB）当てはまらない。実測（2026-09-09）は防御が効いていれば **0.98 秒**（上限で弾くので後続の XML パースと照合が走らない）、穴が開いていると **25.2 秒**。遅くなるのは壊れているときだけで、そのときこそ実行されてほしい
- **テスト名とメッセージの言語**: テスト関数名は英語の snake_case にし、何を検証しているかが名前から分かるようにする。コメントとアサートのメッセージは日本語で書く
- **「緑」と「弁別している」は別物**: リファクタリング前の安全網や、既存挙動を固定する特性化テストは書いた時点で通る。通ることは、そのテストが目的の壊れ方を捕まえる証拠にはならない。**プロダクションコードに一時的な変異を入れて RED になることを実測**し、確認後にバックアップと `diff` で完全一致を確認して復元する。実例として得られた教訓（`start_search` の進捗・キャンセル、`search_progress_cancel.rs`）:
  - **観測点が粗いと空振りする**: キャンセルは「結果0件」では弁別できない。並列パスでは判定がファイル単位と結果送信単位の二重にあり、片方を消しても結果は0件のままになる（逐次パスにはファイル単位のガードしかない）。「処理そのものに入らない」ことを見るには `SearchMsg::CurrentFile` を観測点にする必要がある
  - **フィクスチャが経路を網羅していないと固定できない**: `.doc`/`.ppt` は逐次パス、それ以外は rayon 並列パスへ振り分けられる。テキストのみのフィクスチャでは逐次側が空回りし、両パスで共有される完了カウンタや逐次側のキャンセルガードを一度も踏まない。`.doc` パーサーは即 `Err` を返すスタブなので、COM も実ファイルも不要で空ファイル1件を混ぜるだけで踏める
  - **値が数値的に区別できるフィクスチャにする**: 「総数」を検証するとき、全ファイル数と並列側だけの件数が同じ値になるフィクスチャでは取り違えを検知できない（実例: `tests/integration/search_progress_cancel.rs` の `progress_reaches_the_total_with_the_sequential_path`）
- **`tempfile` クレート**: ファイルを動的に生成するテストでは `tempfile::TempDir` を使う（用例: `tests/integration/csv_output.rs`。単一ファイルのみでよい場合は `NamedTempFile`、用例: `tests/integration/text_encoding.rs`）
