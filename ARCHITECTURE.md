# OfficeGrep アーキテクチャ

パーサー別対応範囲: `docs/PARSERS.md` / セキュリティ制約: `docs/SECURITY.md` / 変更履歴: `CHANGELOG.md`

---

## 解析パイプライン概要

OfficeGrep はファイル形式に依存しない統一結果モデル（`MatchResult`）への変換を中心に設計されている。各パーサーはフォーマット固有のアダプター層として機能し、最終的に同一のモデルへ正規化する。

```mermaid
flowchart LR
    subgraph input[" 入力層 "]
        FS["ファイルシステム\n(walk_folder)"]
        FMT["FileFormat\n(拡張子判定)"]
    end
    subgraph parsers[" パーサー層 "]
        XL["xlsx_xml.rs\n(Excel OOXML)"]
        WD["docx.rs\n(Word OOXML)"]
        PP["pptx.rs\n(PowerPoint OOXML)"]
        OD["ods/odt/odp.rs\n(ODF)"]
        PD["pdf.rs\n(PDF)"]
        TX["text.rs\n(テキスト)"]
    end
    subgraph state[" 状態管理層 "]
        WS["WmlRunState / DmlRunState\n(xml_util.rs)"]
        OS["ParagraphState\n(odf/context.rs)"]
    end
    subgraph output[" 出力層 "]
        MR["MatchResult\n(統一結果モデル)"]
        CH["mpsc channel\n(SearchMsg)"]
        UI["egui UI\n(結果テーブル)"]
    end
    FS --> FMT
    FMT --> XL & WD & PP & OD & PD & TX
    XL & WD & PP --> WS
    OD --> OS
    WS --> MR
    OS --> MR
    PD & TX --> MR
    MR --> CH --> UI
```

### 設計の核：状態管理層

各フォーマットの XML 構造は互いに異なるが、いずれも「ネスト深さに基づく文脈（コンテキスト）の追跡」という共通の課題を持つ。

| 状態管理クラス | 担当フォーマット | 追跡する文脈 |
|--------------|--------------|------------|
| `WmlRunState`（xml_util.rs） | .docx（WordprocessingML） | `<w:r>` 単位のテキスト収集・取り消し線状態・隠し文字状態（`RunFilter`） |
| `DmlRunState`（xml_util.rs） | .xlsx / .docx / .pptx（DrawingML） | `<a:r>`・`<a:fld>` 単位のテキスト収集・取り消し線状態 |
| `ParagraphState`（odf/context.rs） | .odt / .ods / .odp（ODF） | 脚注インライン要素の退避/復元・段落コンテキスト |

これらは「単純なタグ列挙」ではなく、ドキュメント構造内での**絶対位置**（どの要素の中にいるか）を保持することで、正確なコンテキスト付き結果を生成する。

---

## クレート構成（ワークスペース）

パーサー層と GUI 層は 2 つのクレートに分かれている。

| クレート | パス | ターゲット | 役割 |
|---------|------|-----------|------|
| `office_grep` | リポジトリルート | lib | パーサー層。egui / eframe に一切依存しない |
| `office_grep_gui` | `crates/gui/` | bin（exe 名は `office_grep`） | egui による UI 層 |

```
office_grep/                  ← workspace root ＝ office_grep (lib)
  src/lib.rs                  18 モジュール
  tests/integration/          統合テスト（main.rs が束ねる 1 バイナリ。共通ヘルパーは common.rs）
  tests/match_memory.rs       照合で確保するメモリの量のテスト（単独のバイナリ）
  assets/                     テスト用の日本語フォントとそのライセンス（exe には含めない。DP-UI-18）
  crates/gui/src/             main.rs / app.rs / input_panel.rs / results_toolbar.rs /
                              results_view.rs / detail_pane.rs / theme.rs / widgets.rs /
                              startup_error.rs / memory.rs / system_fonts.rs /
                              test_support.rs（#[cfg(test)]）
```

**分割の理由**（2026-08-28 実測、数値は今後の変更で増減する）: 分割前は `src/main.rs` が `src/lib.rs` と同じ全モジュールを `mod` で
再宣言しており、同じ 15,000 行が lib 用と bin 用で 2 回コンパイルされ、core の
319 テストが bin ターゲットでも二重実行されていた。統合テスト統合後の実測で、
パーサー 1 ファイル変更後の `cargo test` は分割なし 16〜18 秒（979 テスト）に対し
分割あり 11 秒（660 テスト）で、**約 35% の短縮**（数値の詳細は `CHANGELOG.md`）。
パーサー作業時はさらに `cargo test -p office_grep` で GUI をビルド対象から外せるが、
**定常状態の節約は約 1.6 秒（6.5 秒 → 4.9 秒）で、初回だけ 60〜120 秒かかる**
（2026-08-29 実測）。feature unification は「そのビルドで選択されたパッケージ集合」に
対してのみ働き、その集合には各メンバーの dev-dependencies も含まれる。ワークスペース側は
egui / eframe / egui_kittest 経由で `serde`（`alloc`/`rc`）・`syn`（`extra-traits`/`fold`/`visit`）・
`windows-sys`（Win32 系 約30 feature）・`smallvec`（`serde`）・`image`（`bmp`）を追加で
有効化する。`serde` と `syn` は依存グラフのハブなので、`-p` でこれらが外れると
**228 ユニットが再ビルド**される（2026-08-28 実測。うちコンパイル時間が非ゼロなのは約 60。`pdf_oxide` 68 秒を含む）。
両 feature 版がキャッシュされたあとの行き来は 5〜6 秒で済むが、新しい worktree では
毎回この初回コストを払う。元を取るには約 40 回の反復が必要。
なお `cargo tree -e features` は**既定で dev-dependencies を含まない**ため、この差分は
見えない（`image/bmp` しか出ない）。feature 起因のビルド差を調べるときは `-e all` を使うこと。

**この構成で守るべき制約:**

- `office_grep`（core）の `[dependencies]` / `[dev-dependencies]` に egui 系を入れない。
  dev-dependency に `egui_kittest` が混入すると、テストは全部通るのに core の
  テストビルドだけが egui を引き、分割の効果だけが消える。検証は
  `cargo tree -p office_grep -e all` で egui / eframe / egui_kittest がゼロ件であること
- `crates/gui` は bin のみで lib ターゲットを持たない（`--lib` の意味と
  `.cargo/mutants.toml` の前提を変えないため）
- bin 名は `office_grep` のまま維持する（`.github/workflows/release.yml` が
  `target/release/office_grep.exe` を固定パスで参照している）
- ルート `Cargo.toml` は `[workspace]` と `[package]` を両方持つため、
  `default-members` を明示しないとルートで叩いた `cargo test` / `cargo build` /
  `cargo clippy` が gui を対象外にする
- `#[cfg(test)]` はクレート単位で評価される。gui のテストから使う core の
  テスト用ヘルパは `#[doc(hidden)] pub` で公開する（feature で出し分けると
  `cargo test` と `cargo test -p office_grep` で core のフィンガープリントが変わり、
  行き来のたびに再ビルドが走って分割の目的と衝突する）
- `tests/fixtures/` は core 側に置いたまま動かさない。`tests/fixtures/GIF/` は
  git 管理外なので、`git mv tests/` すると `--ignored` スモークテスト 9 件が
  エラーにならず「0 件実行」になる

---

## モジュール依存関係

```
[office_grep_gui]
main.rs
  └─ app.rs [AppState, draw_app(), eframe::App::ui()]
       ├─ input_panel.rs / results_toolbar.rs / results_view.rs / detail_pane.rs  ← 画面の各領域（`draw_app` が呼ぶ）
       ├─ theme.rs / widgets.rs                        ← gui クレート内
       │
       │  ── クレート境界（ここから下は office_grep）──
       │
       ├─ app_logic.rs [build_criteria(), cancel_message(), sort_keys() / compare_sort_keys(), shorten_path(), location_copy_text(), location_label(), format_badge(), is_body_item(), kind_tag(), chip_summary() / reset_chip_groups() / apply_regex_toggle(), compute_folder_order() / bundle_grouped_rows() / build_grouped_rows(), parse_naive_date()] ← egui非依存純粋関数
       ├─ search_controller.rs [SearchController]（全文の印で matcher.rs・parser_registry.rs も直接使う）
       │    └─ searcher.rs [start_search() → compile_patterns()（主検索は main_search_patterns()） / enumerate_target_files() / build_thread_pool() / process_files(), search_file_with_timeout(), FileSearchError]
       │         ├─ criteria.rs [SearchCriteria]
       │         ├─ matcher.rs [build_pattern(), highlight()]
       │         ├─ result.rs [MatchResult, save_targets(), existing_conflicts(), reject_link_targets(), save_results()]
       │         ├─ hits.rs [HitList]（1 ファイルのヒットの合計の上限。DP-PARSER-21）← 全形式のパーサーが使う
       │         ├─ zip_util.rs [PartFailures, read_zip_entry_result(), zip_names(), read_doc_props(), parse_rels(), make_rels_path(), normalize_zip_path()]
       │         ├─ opc.rs [Package, kind]（rels の種類からパートを探す。DP-PARSER-18）← xlsx.rs・docx.rs・pptx.rs・zip_util.rs が使う
       │         ├─ xml_ns.rs [FilteringReader]                 ← xml_util.rs・xlsx_xml.rs・pptx.rs が XML を読むのに使う（DP-XML-14）
       │         ├─ xml_util.rs [wml_is_on, dml_is_strike, RunFilter, WmlRunState, DmlRunState, TextBuffer, XmlParseHandler, Truncated, XmlTruncated, run_xml_loop, collect_tag_texts, extract_dml_paragraphs, extract_chart_texts, extract_diagram_texts]
       │         ├─ parser_registry.rs [FileSearcher trait, all_parsers(), dispatch_with_warnings(), dispatch()]
       │         ├─ excel/ [xlsx.rs → xlsx_xml.rs, xls.rs, date_text.rs（xlsx.rs・xls.rs 共通。DP-PARSER-14）]
       │         ├─ word/ [docx.rs, doc.rs(stub)]
       │         ├─ powerpoint/ [pptx.rs, ppt.rs(stub)]
       │         ├─ pdf.rs
       │         └─ text.rs
       ├─ office_opener.rs [OfficeOpener → shell_open.rs, office_app()（拡張子の取り出しは parser_registry.rs の ext_key()）← app_logic.rs も使う]
       ├─ shell_open.rs [open_path]
       ├─ folder_check.rs [leads_to_network()（検索フォルダのリンクの行き先）, has_dot_or_space_suffix()（末尾が「.」か空白の名前）← shell_open.rs も使う]
       └─ session.rs [FormState, save/load]
```

**依存の方向（重要）:**

- クレート境界は gui の各モジュールと `app_logic.rs` / `search_controller.rs` の間に引かれている。
  依存は gui → core の一方向のみで、core から gui への参照は存在しない
- gui のモジュールが core から使うのは `app_logic.rs`（egui 非依存の純粋関数・変換関数）/
  `search_controller.rs` / `session.rs` / `office_opener.rs` / `shell_open.rs` / `folder_check.rs` / `result.rs`。チップの要約・場所ラベル・
  グループ行モデルなど「GUI に依存しない判定」は `app_logic.rs` に置き、画面側は描くだけにする（DP-UI-3）
- パーサー群は `parser_registry::dispatch_with_warnings()` / `dispatch()` 経由で呼ばれる（`searcher.rs` はこれらを呼ぶだけ）
- 新形式・新拡張子追加時の変更範囲は DP-PARSER-1 を参照
- `criteria.rs` / `result.rs` は全モジュールから参照される共通型

---

## 外部依存クレート一覧

| クレート | 用途 |
|---------|------|
| egui / eframe | 即時モードGUIフレームワーク・ウィンドウランナー（`default-features=false`。有効化は `accesskit`・`clipboard`・`default_fonts`・`glow`・`persistence` と egui の `monochrome_emoji_fonts`。→ DP-UI-9・DP-UI-17） |
| egui_inbox | UI スレッドへの非同期通知チャネル（CSV 保存結果の安全な受渡）。実体は mpsc + repaint 要求のラッパーで自前実装コストは低いが、置き換え動機は egui マイナー版結合の解消のみで緊急性なし（2026-07-23 検討・現状維持） |
| egui-notify | トースト通知ウィジェット（検索完了・保存成功・保存エラー・コピー）。自前実装はアニメーション/スタッキング実装コストが高く、外部クレートに委ねる方が合理的（2026-07-23 検討・現状維持） |
| egui_table | 仮想スクロールテーブル（rerun-io 製。結果テーブル・全件連続表示）。仮想スクロールの自作は高コストで代替クレートも実質デファクトのため代替なし（2026-07-23 検討・現状維持） |
| rfd | ネイティブのファイル/フォルダ選択ダイアログと、起動失敗のメッセージ（DP-UI-13） |
| windows-sys | 結果を保存するときの置き換え・削除の確認（`confirm_overwrite()`）。`rfd::MessageDialog` は既定のボタンを選べないため、`MessageBoxW` を `MB_DEFBUTTON2` 付きで直接呼ぶ。ファイル・フォルダを開く処理（`shell_open.rs`。DP-UI-14）と、フォントフォルダの取得とフォントのメモリマップ（`system_fonts.rs`。DP-UI-18）でも使う。`rfd` と同じ系列の版に揃える |
| mimalloc | GUI の exe のメモリの割り当て（DP-ASYNC-3）。C のソースを同梱し、ビルド時にコンパイルする |
| zip | ZIP展開（Office形式はすべてZIPベース） |
| quick-xml | XLSX/DOCX/PPTX の XMLストリーム解析（属性値の読み方は DP-XML-10）。直接依存は `encoding` feature なし。0.42 で全 API が `&[u8]` から `&str` ベースへ移行したため、タグ名比較は `local_name().as_ref() == "tag"`（文字列リテラル）で書く。0.41 以前の `b"tag"` 形式は使わない。`fastxml`（DOM/XPath/XSD検証ライブラリ）・`anyxml`（SAX/StAX/DOM/XPathを備えるフル仕様準拠パーサー）への置き換えを検討したが、fastxml は内部で `quick-xml ^0.37` をラップしているだけで quick-xml 依存自体は解消されず（直接依存の0.42・間接依存の0.41に続く3世代目の quick-xml が増えるだけ）、anyxml は初版公開が2025年と日が浅い新興クレート（最新の0.15.0も2026-08-31公開。累計DL数が quick-xml の桁違いに少なく実績なし）かつ `anyxml-datetime`/`anyxml-base64` 等 office_grep の用途に不要な子クレート群を引き込むため、いずれも不採用。`libxml`（libxml2 への FFI バインディング）も検討したが、C言語実装のため `.cargo/config.toml` の `crt-static` によるセットアップ不要のシングルバイナリ配布方針と衝突し、ビルドに `vcpkg`/`bindgen`(Clang/LLVM) が新たに必要になる上、safe Rust で得ていたメモリ安全性の保証も弱まるため不採用（2026-09-14 検討） |
| calamine | .xls (BIFF) 読み取り。0.41 を使う（`XlsOptions::max_cells` は 0.40 から。0.41 は、途中で切れたレコードなどでのパニックと、BIFF5 以前の書式文字列の読み違いを直した版）。0.39 未満は不可（RUSTSEC-2026-0628。壊れたファイルでのパニックと巨大な確保をまとめて直した版）。0.39 で CFB の処理が自前実装から `cfb` クレートに移り、鎖の循環はエラーになる。DIFAT は `lib.rs` の `open_internal` が既出のセクタを記録して重複を弾き、FAT は `internal/alloc.rs` の `validate` が同じセクタを 2 度指すエントリを弾く（`internal/chain.rs` は開始セクタへの戻りしか見ず、FAT の途中から輪に入る形は `validate` の検査に頼っている）。BIFF8 の Dimensions による `cells.reserve` も 8192 セルで頭打ちになった。残るのは、離れた位置のセルで配列を大きくする経路（利用者向けの説明は `docs/KNOWN_LIMITATIONS.md`）: `Xls` は開く時点で全シートを密な配列にして保持し（`parse_workbook`）、確保量はセル数ではなく、実在するセルの外接範囲で決まる。宣言された寸法（Dimensions）が効くのは上の `reserve` だけなので、寸法を検査しても塞げない。0.40 の `XlsOptions::max_cells` はブック全体の累計（値と数式の配列、空セルを含む）で、各シートの配列を確保する前に判定する。当方は calamine の既定（1 億セル）より低い 4,000 万セル（`excel/xls.rs::MAX_XLS_CELLS`）を指定し、超えるブックはスキップ一覧に載せる。上限の内側では、約 3,998 万セルの合成ファイルでピーク約 2.4GiB を確保する（2026-12-16、release のテストバイナリで実測。`worksheet_range` がシートの配列を複製する分を含む）。並列に開くと積み上がる。確保の失敗はパニックではなくプロセスの異常終了で、`catch_unwind` でも止まらない。0.37 で zip 9系に統一され、zip の重複共存はない（zip 8系は RUSTSEC-2026-0367〜0369 の対象のため、直接依存も 9 に上げた）。quick-xml は直接依存・calamine とも 0.42 で、0.41 が残るのは wayland-scanner（Linux/Wayland 限定チェーンのため Windows ビルドでは未使用）だけ（`cargo tree -i quick-xml@0.41.0 --target all`、2026-10-21 確認）。かつて wayland-scanner 経由で残存していた quick-xml 0.39.4（RUSTSEC-2026-0194/0195 の対象）はツリーから消えており、`deny.toml` の ignore も不要になっている |
| pdf_oxide | PDF テキスト抽出（テキストベースのみ）。純Rust実装で、CID埋め込み日本語フォント（ToUnicode CMap欠落）も抽出可能。純Rustの代替クレート `oxidize-pdf` はより軽量だが同条件下で抽出時に文字欠落・誤変換が確認されたため不採用（2026-07-23）。同クレートの `search` モジュール（`TextSearcher`）による検索置き換えも検討したが、`extract_spans()` を空白連結したテキストへの `find_iter` にすぎず語の分断は解消しない。加えて `SearchResult` の `start_index`/`end_index` が指す連結後テキストは `pub(crate)`（`SearchPageIndex`）で公開されておらず、文脈付きハイライトと `full_value` を組み立てられないため不採用（2026-08-18）。将来 PDF プレビュー上の矩形ハイライトを実装する場合のみ `bbox`/`span_boxes` 目的で再評価する |
| regex | 正規表現エンジン（DFA、ReDoSに強い）。後読み対応の `fancy-regex` はバックトラック型で ReDoS 耐性が低く不採用（2026-07-23 再確認） |
| encoding_rs / chardetng | Shift-JIS/EUC-JP/UTF-16 デコード・エンコーディング自動推定 |
| unicode-normalization | NFKC 正規化（全角半角統一） |
| glob | 除外パターンのグロブマッチ。`globset`（セット一括マッチ）への置き換えを検討したが、想定パターン数が少数で恩恵は薄いため現状維持（2026-07-23） |
| rayon | データ並列処理（other_files の par_iter） |
| csv | CSV 出力（フォーミュラインジェクション対策含む、S-3） |
| serde / serde_json | セッション JSON シリアライズ |
| chrono | タイムスタンプ（CSV出力ファイル名等）・日付範囲フィルタ（`modified_after`/`modified_before`）の `NaiveDate` 解析。`time` クレートへの置き換えを検討したが、`zip` 経由で依存ツリーに既に存在する点以外に明確な利点がなく、`calamine` も `chrono` feature を指定しているため置き換えれば calamine 側の構成変更も要る上、日付解析・ローカルタイムゾーン変換のコード書き換えコストにも見合わないため現状維持（2026-09-14 検討）。2026-09-14 付で chrono が unmaintained（RUSTSEC-2026-0543、推奨移行先は `jiff`/`time`）になったが、`pdf_oxide` が chrono を必須依存として持つため自前分を移行しても依存ツリーから消えず、`deny.toml` で ignore して上流待ちとした（2026-11-24）。移行時に最もコストが高いのは `src/excel/date_text.rs`（calamine の `ExcelDateTime::as_datetime()` が chrono feature 限定で、1900 年うるう年バグ・1904 年基準の換算を委ねている） |
| winreg（Windows専用） | レジストリからExcel/PowerPointパス取得。使用箇所は1関数のみで移行コストは低い。将来 `.doc` COM 対応時に有効化予定の `windows` クレートと同一エコシステムの `windows-registry`（Microsoft公式メンテ）への統一は検討価値があるが優先度低のため未実施（2026-07-23） |

**エコシステム結合の注意点**: `egui-notify` / `egui_table` / `egui_inbox` はいずれも `egui` の特定マイナーバージョンへ個別に固定する傾向がある。`egui` を単体でマイナー更新すると周辺クレートの依存要求と衝突し得るため、更新前に `cargo tree -i <crate>` または crates.io の `/dependencies` API で周辺クレートの対応バージョンを確認してから一括更新する。

### dev-dependencies

上表は実行時依存のみを列挙する方針のため、開発時専用の依存は別表にする（`tempfile` も同じ理由で上表には出てこない）。

| クレート | バージョン | 所属 | 用途 |
|---------|-----------|------|------|
| `egui_kittest` | 0.37.0 | **`office_grep_gui` のみ** | UI テストハーネス。**egui とバージョン完全結合**（0.37.0 ↔ 0.37.0）。feature 未指定で使うこと — `wgpu` / `snapshot` / `eframe` を付けると wgpu 29・image・dify・eframe を引き込む。**`office_grep`（core）の dev-dependencies には絶対に入れない** — 入れると core のテストビルドだけが egui を引き、テストは全部通るのにクレート分割の効果だけが消える |
| `tempfile` | 3 | `office_grep` | 動的生成した一時ファイル・一時ディレクトリのテスト用（`docs/TESTING.md`「tempfile クレート」） |
| `proptest` | 1 | `office_grep` | 性質テスト（`matcher::property_tests`）。`default-features = false, features = ["std"]` で、既定の `fork` / `timeout`（`rusty-fork`）は引き込まない。失敗した入力は `proptest-regressions/` に保存されるので git 管理に含める |

上表（実行時依存）のうち GUI 層に属するのは egui / eframe / egui-notify /
egui_inbox / egui_table / rfd / mimalloc で、それ以外はすべてパーサー層。`windows-sys` と `chrono` は
両方から参照される。バージョンはルート `Cargo.toml` の `[workspace.dependencies]` に集約。

---

## 準拠仕様

各パーサーは以下の公開仕様書に基づいて実装されている。処理順序・データ構造はそれぞれの仕様書が規定するものに従っている。

| 仕様 | 対象フォーマット | 主な参照箇所 |
|-----|---------------|------------|
| **ECMA-376 / ISO IEC 29500**（Office Open XML） | .xlsx / .xlsm / .xltx / .xltm / .docx / .docm / .dotx / .dotm / .pptx / .ppsx / .pptm / .ppsm / .potx / .potm | SpreadsheetML（セル・共有文字列・スタイル定義）、WordprocessingML（段落・表・ランプロパティ）、PresentationML（スライド・ノート・マスター構造）、DrawingML（テキストボックス・図形） |
| **OASIS ODF 1.2**（OpenDocument Format） | .ods / .odt / .odp | テキストコンテンツ（`text:p`・`text:span`）、表構造（`table:table`・`table:table-cell`）、スタイル参照（取り消し線の `text-line-through-style` / `-type`、非表示スライド・シートの判定） |
| **BIFF8**（Excel Binary Interchange File Format） | .xls | calamine クレートに委託。セル値・共有文字列の取り出しのみ使用 |

### 仕様由来の主要な処理パターン

以下の処理は仕様書が規定するデータ構造に従っており、各節の根拠を記録する。

- **xlsx 取り消し線判定**: `xl/styles.xml` の `<cellXfs>` → `fontId` → `<fonts>` の連鎖参照（ECMA-376 §18.8.10 / §18.8.23）
- **xlsx 共有文字列**: セルの `t="s"` 属性時に `<v>` の値を共有文字列インデックスとして解決（ECMA-376 §18.3.1.96）
- **docx ランテキスト**: `<w:r>` 内の `<w:rPr>/<w:strike>` によるテキスト単位の取り消し線判定（ECMA-376 §17.3.2.37）
- **pptx スライド順**: `ppt/presentation.xml` の `p:sldIdLst` の順（DP-PARSER-18）。発表者ノート（`notesSlideM.xml`）はパート番号 `M` がスライド番号と一致しないため、対応スライドを rels から決める（ECMA-376 §19.2.1.33 / §19.2.1.34）
- **ODF 脚注インライン**: `<text:note>` が `<text:p>` 内インライン要素として出現するため、外側段落のコンテキストを退避・復元（ODF 1.3 Part 3 §6.3.2）

---

## 主要な型・構造体

### `AppState`（app.rs）

UI フォーム入力・表示制御・ファイル保存通知のみを保持する。検索ライフサイクルは `search: SearchController` に委譲。

| フィールド | 型 | 意味 |
|-----------|---|------|
| `search` | `SearchController` | 検索ライフサイクル全体（状態・進捗・結果）を委譲 |
| `form` | `FormState` | 検索フォームの全入力値（永続化可能なスナップショット）。詳細は `session.rs` 参照 |
| `searched_form` | `FormState` | 直近に始めた検索の条件（検証で止まった検索では変わらない）。「結果を保存」の条件 JSON に使う |
| `drilldown_files` | `Vec<PathBuf>` | ドリルダウン対象ファイルリスト（空=通常検索）。結果ツールバーの「この N ファイルで再検索」が `view_cache.drilldown_files` から設定し、その場で再検索する（`start_drilldown_search`） |
| `regex_error` | `Option<String>` | 正規表現のコンパイルエラー文言（`input_panel::regex_error_band` が表示） |
| `input_error` | `Option<InputErrorField>` | 検索開始の検証で弾かれた欄（`Folder` / `Pattern`）。該当欄の枠を警告色にする。その欄を編集するか検索が始まるとクリア。詳細条件（更新日時・サイズ上限・タイムアウト）の不正な値も検索開始時に弾くが、枠は付けず `status_message` だけで知らせる（`advanced_value_error`。`build_criteria` は不正な値を既定値に倒すので、その前で止める） |
| `view_mode` | `ViewMode` | 結果の表示形式の希望（`Grouped` が既定 / `List`）。実際に描く表示は `results_view::effective_view`（DP-SORT-10） |
| `selected` | `Option<usize>` | 選択中のヒット（`results` のインデックス）。絞り込み・折りたたみで見えなくなっても保持し、新しい検索でクリア（DP-UI-6） |
| `collapsed` / `collapsed_rev` | `HashSet<String>` / `u64` | 折りたたんだグループの `file_path`、およびその変更のたびに増やす版番号（第3段キャッシュのキー）。ランタイムのみ・新しい検索でクリア |
| `sort_column` | `Option<ResultColumn>` | ソート列（`None`=ソートなし）。`app_logic.rs` の enum で、素の `usize` ではない。一覧表示のヘッダークリックだけが変える |
| `sort_ascending` | `bool` | 選択列の昇順/降順。タイブレークキーは常に昇順（DP-SORT-3 参照） |
| `ime` | `ImeState` | IME の状態（`widgets.rs`）。`composing` は変換中フラグ（Enter 誤起動防止）、`committed_this_frame` は IME 確定が今フレームで発生したフラグ |
| `field_left_by_click_this_frame` / `field_left_by_click_last_frame` | `Option<egui::Id>` | 今 / 直前のフレームに、マウスの押下かクリックでフォーカスを失った入力欄（「IME 制御」参照） |
| `skipped_tab` | `SkippedTab` | スキップ一覧ポップオーバーのタブの記憶（⚠ エラー / 📁 対象外）。開閉は egui が持つので開閉フラグは無い |
| `skipped_cache` | `SkippedCache` | エラー・対象外の一覧の並べ替え、表示行、開いている理由。件数か開閉が変わったときだけ作り直し、新しい検索で消す（DP-UI-16）。ランタイムのみ |
| `search_elapsed_secs` | `Option<f64>` | 検索にかかった秒数（完了・中断の時点で確定）。結果ツールバーの表示用 |
| `result_filename_filter` | `String` | 結果のファイル名絞り込み文字列（結果ツールバーの欄） |
| `open_path` / `open_office` | `fn` ポインタ | ファイル・フォルダ／Office を開く処理。テストが記録用の関数に差し替える（`test_support`） |
| `release_memory` | `fn` ポインタ | 検索スレッドが終わったときに空いたメモリを OS へ返す処理（DP-ASYNC-3）。テストが差し替える |
| `csv_inbox` | `egui_inbox::UiInbox<CsvResult>` | CSV 保存スレッドと、ファイル・フォルダを開くスレッドからの通知チャネル（保存の成功/エラー/条件保存/開けなかった理由）。旧 `Arc<Mutex>` 2本を統合 |
| `toasts` | `egui_notify::Toasts` | トースト通知ウィジェット（検索完了、CSV保存成功・エラー、コピーなど）。左下に出し、下の余白は `draw_app` がステータスバーの高さから毎フレーム決める（右上は検索ボタンなど、右下は詳細ペイン下端のボタンを隠すため）。egui-notify は文を折り返さないので、通知は `show_timed_toast`・`show_error_toast`・`show_copied_toast`（`app.rs`）から出す。文を折り返し、時間で消える通知を同時に 1 件までにするため（保存エラーを「❌」で閉じた後、通知がすべて消えるまでは 2 件になりうる） |
| `office_opener` | `OfficeOpener` | Excel/PowerPoint 起動ヘルパー（起動時に初期化済み） |
| `view_cache` | `ViewCache` | 表示順・集計・詳細ペインの全文のキャッシュ（下の表）。`start_search` が丸ごと既定値に戻す。ランタイムのみ・セッション保存なし |

### `ViewCache`（app.rs）

今の検索結果から作るキャッシュ。初期値はどれも `None` か空（`#[derive(Default)]`）。検索をまたいで残す値は入れない。

| フィールド | 型 | 意味 |
|-----------|---|------|
| `sort_key` | `Option<SortOrderKey>` | 第1段（並べ替え）のキャッシュキー |
| `sorted_order` | `Vec<usize>` | 第1段: 全結果をソートした並び順（絞り込み前） |
| `filter_key` | `Option<FilterOrderKey>` | 第2段（絞り込み）のキャッシュキー。`SortOrderKey` を構造として含む |
| `filtered_indices` | `Vec<usize>` | キャッシュ済みフィルタ済みインデックス列。キーが変化したフレームのみ再計算 |
| `drilldown_files` | `Vec<PathBuf>` | フィルタ変化時のみ再計算するドリルダウン対象ファイルセット |
| `folder_order_len` / `folder_order` | `Option<usize>` / `Vec<usize>` | ファイル別表示用: 全結果を Folder・昇順に並べた順序と、作った時点の件数（DP-SORT-10） |
| `folder_filter_key` / `folder_filtered` | `Option<FolderFilterKey>` / `Vec<usize>` | ファイル別表示用: 上の順序を絞り込んだものと、そのキャッシュキー（DP-SORT-10） |
| `group_key` / `rows` | `Option<GroupCacheKey>` / `Vec<ResultRow>` | 第3段: ファイル別表示の行（見出し行とヒット行）とそのキャッシュキー。ファイル別で描くときだけ計算し、一覧では空に戻す（DP-SORT-10） |
| `summary` | `Option<((usize, usize), Arc<SearchSummary>)>` | 結果ツールバーの集計と、計算した時点の（結果の件数, スキップの件数）。件数が変わったときだけ計算し直す（DP-UI-15） |
| `full_text` | `Option<FullTextCache>` | 詳細ペインに出す全文（印を付け、長さを切ったもの）。選択行が変わるか、新しい検索を始めるまで使い回す（DP-UI-15） |

条件チップの開閉状態を表すフィールドは無い。「詳細設定」を折りたたみで開閉する仕組み
（旧 `FormState::show_advanced`）は廃止した（DP-SESSION-3）。

### `SearchController`（search_controller.rs）

egui に非依存の検索ライフサイクル管理層。単体テスト可能（`tests/integration/search_controller.rs`）。

| フィールド/メソッド | 意味 |
|-------------------|------|
| `results` | 表示中の検索結果（絞り込み前）。型は `SharedResults`（`result.rs`。`Arc<Vec<MatchResult>>` を包み、共有中に変更したときだけ複製する）。「結果を保存」が複製せずに参照を持つため（DP-UI-15） |
| `is_running()` | バックグラウンド検索実行中かどうか（キャンセルするとすぐ `false`） |
| `is_awaiting_done()` | 検索スレッドの `Done` をまだ受け取っていないか（キャンセル後もスレッドが終わるまで `true`） |
| `start(criteria)` | バックグラウンド検索を開始（新 cancel_flag 生成・チャネル作成・スレッド起動） |
| `cancel()` | cancel_flag を true に + is_searching = false（status_message は AppState 側でセット） |
| `poll()` | try_recv() でメッセージ回収・内部状態更新（results に蓄積）。この呼び出しで `Done` を処理したら `true` |
| `search_had_error` | 今回の検索で `SearchMsg::Error` を受けたか。`reset()` と `start()` で false に戻る |
| `reset()` | 次の検索に備えて結果・進捗をクリア（is_searching/cancel_flag は start() が管理） |
| `search_folder()` | 直近の `start()` の検索フォルダ。フォーム欄は検索後に変えられるので、結果の保存ではこの値を使う（`reset()` で空になる） |
| `current_file` | 処理中ファイルの生パス（shorten_path は UI 側で呼ぶ） |
| `skipped_files` / `not_target_files` | エラー・対象外ファイル一覧 |
| `status_message` | 現在のステータス文字列（エラー・完了メッセージ含む） |
| `summary()` | 結果ツールバー用の集計（`SearchSummary`: 総ヒット・ファイル数・形式別内訳・スキップ数・`term_hits`）。`results` を全件走査するので、GUI は件数が変わったときだけ呼び、結果を使い回す（DP-UI-15） |
| `term_hits`（`SearchSummary`） | 検索パターンが `;` 区切りで 2 語以上のとき、語ごとの「その語を `matched_terms` に含む結果行数」（語の入力順、0 件の語も含む）。1 語以下では空。語一覧は `start()` が `matcher::split_search_terms` で保持する（searcher と同じ関数・同じ入力なので `TermPattern.text` と同一文字列。DP-SEARCH-1） |
| `full_text_markup(r, text)` | 詳細ペインに出す全文（`text`。長いときは先頭だけ）に、直近の `start()` で保存した主検索パターン（`searcher::main_search_patterns`）で印を付ける。PDF かどうかは `parser_registry::format_of` で選ぶ（DP-UI-7） |
| `was_cancelled()` | 直近の検索がキャンセルされたか（cancel_flag を読む。`start()` で新しいフラグに差し替わる） |

### `SearchCriteria`（criteria.rs）

検索実行時にバックグラウンドスレッドへクローンして渡す全条件。
ドリルダウンの対象（`restrict_to_files`）は保存しない。JSON の保存は `session.rs` の `FormState` が担い、`FormState` にフィールドが無いため。

**データ契約**: `search_pattern` / `exclude_pattern` / `file_not_contains` は常に**生の入力値**（エスケープなし）を格納する。エスケープ・正規化は `matcher::build_pattern`（`use_regex=false` 時に normalize → `regex::escape` → compile）が内部で担う。`app.rs` でエスケープしてから格納してはならない。

**`exclude_pattern` vs `file_not_contains`**: `exclude_pattern` は**行レベル除外**（マッチした個々のセル・段落を除去）、`file_not_contains` は**ファイルレベル除外**（パターンにヒットするファイルの全結果を破棄）。用途: `exclude_pattern` は「同じ行にワードBを含む結果を非表示」、`file_not_contains` は「ワードBをどこかに含むファイルを結果から除外」。

### `MatchResult`（result.rs）

| フィールド | 意味 |
|-----------|------|
| `file_path` | 絶対パス（CSV 出力・ファイルオープン用） |
| `file_name` | 検索ルートからの相対パス（テーブル表示用）※ searcher.rs が書き換える |
| `sheet_or_section` | シート名 / "本文" / "スライドN" / "スライドNノート" / "スライドNコメント" / "スライドマスター" / "レイアウト" / "ノートマスター" / "配布資料マスター" / "マスター" / "テキストボックス" / "コメント" / "脚注" / "文末脚注" / "ページN" / "-" |
| `location` | セル参照 / 段落番号 / 行番号 など |
| `item_type` | `ItemType` enum（`src/result.rs`）。`as_str()` で CSV 出力・UI 表示用日本語文字列を返す。主な variant: `Cell` / `Paragraph` / `Comment` / `TextLine` / `Footer` / `Header` / `HeaderFooter` / `TableCell` / `TextBox` / `Footnote` / `Endnote` / `RevisionDeleted` / `Text` / `Note` / `Chart` / `Property` / `SheetName` / `PdfContent` / `Diagram`（SmartArt） / `NamedRange`（名前付き範囲） / `DataValidation`（入力規則） / `FieldCode`（フィールドコード、HYPERLINK/XE のみ） / `ShapeName`（図形名、xlsx/docx/pptx の `cNvPr`/`docPr` の `name` 属性） |
| `highlighted` | マッチ箇所を「\x01...\x02」で囲んだ内部文字列（画面表示時にハイライトスパンへ、CSV出力時に【...】へ変換） |
| `full_value` | マッチした元テキスト全体（CSV 出力用） |
| `matched_terms` | A2（複数キーワード一括検索）: `;` 区切りで指定した語のうちこの行にヒットした語の `Vec<String>`（入力順）。表示・ソート・CSV 用の `"; "` 連結文字列は `matched_terms_label()` に一本化。各パーサーは `Vec::new()` で初期化するのみで、値の計算は `searcher.rs::search_file`（`compute_matched_terms`）だけが行う（DP-SEARCH-1） |

### `SearchMsg`（searcher.rs）

```
Result(MatchResult)          — 結果1件
Progress(usize, usize)       — (完了ファイル数, 総ファイル数)
CurrentFile(String)          — 現在処理中のファイルパス
Skipped(String, String)      — スキップ: (パス, 理由)（パースエラー等）
NotTarget(String, String)    — 対象外: (パス, 理由)（バイナリ拡張子・内容検出・対象外拡張子）
Done                         — 検索完了
Error(String)                — エラー通知（Done の前後に来る）
```

---

## パーサー内部フロー

### 呼び出しルーティング（parser_registry.rs）

```
searcher.rs::search_file()
  → parser_registry::dispatch(ext, path, criteria, patterns: &PatternSet)
       → all_parsers() を線形スキャン → FileSearcher::extensions() で一致を探す
       一致した場合: parser.format() == Pdf なら patterns.pdf、それ以外は patterns.general を
                     FileSearcher::search_with_warnings() に渡す（各パーサーの search_*_file_with_warnings()
                     などに委譲。警告は、読めなかったページやパートと、ヒットの合計の上限。
                     DP-PDF-4・DP-PDF-5・DP-PARSER-16）
       ※ searcher.rs が使うのは dispatch_with_warnings()。dispatch() は警告を捨てるラッパー
       一致しなかった場合: binary_or_text_fallback()（patterns.general を使う）
         → head_looks_binary()（先頭512バイト。DP-PARSER-12）
             先頭が UTF-16 BOM（UTF-32LE BOM `FF FE 00 00` を除く） → text::search_text_file()
             NULLバイトあり                                        → Binary（対象外）
             NULLバイトなし                                        → text::search_text_file()

登録パーサー（all_parsers() 配列順）:
  ExcelXlsxParser  → .xlsx/.xlsm/.xltx/.xltm      → excel::xlsx::search_xlsx_file()
  ExcelXlsParser   → .xls                          → excel::xls::search_xls_file()
  DocxParser       → .docx/.docm/.dotx/.dotm       → word::docx::search_docx_file()
  DocParser        → .doc                          → word::doc::search_doc_file()   ← stub (空結果)
  OdtParser        → .odt                          → odf::odt::search_odt_file()
  OdsParser        → .ods                          → odf::ods::search_ods_file()
  OdpParser        → .odp                          → odf::odp::search_odp_file()
  PptxParser       → .pptx/.ppsx/.pptm/.ppsm/.potx/.potm → powerpoint::pptx::search_pptx_file()
  PptParser        → .ppt                          → powerpoint::ppt::search_ppt_file() ← stub (空結果)
  PdfParser        → .pdf                          → pdf::search_pdf_file()
  TextParser       → .txt/.md/.markdown/.log/.csv  → text::search_text_file()

  ※ 拡張子の定義は各パーサーの extensions() が単一の真実源。
     FileFormat の分類は FileSearcher::format() から parser_registry::format_of() が導出する。
```

### XLSX（xlsx.rs + xlsx_xml.rs）

以下のパート名は Excel が書く通常の名前で、実際のパートは `_rels` の種類から探す（DP-PARSER-18）。

```
search_xlsx(path)
  → zip::ZipArchive を開く（各パートは zip_util 経由で読む。パーサー側での
    by_name / by_index の直読みは無く、src/ で呼ぶのは zip_util.rs 自身だけ。
    S-2 / DP-PARSER-11）
    ※ 読めなかったパートは PartFailures が記録して警告にし、残りの検索を続ける。
      共有文字列・スタイル・本体・本体の rels だけは
      read_zip_entry_result を使い、失敗（Err）でファイル全体を中断する。これらが
      欠けると結果全体を信用できないため（DP-PARSER-16）。共有文字列の不在
      （Ok(None)）は「文字列セルなし xlsx」で正常なので空で続行する
  → opc::Package::new()（ZIP のエントリ名の索引と _rels/.rels）
  → 本体（officeDocument。通常 xl/workbook.xml）とその rels
  → xl/workbook.xml → シート名リスト取得
      [include_formulas=true のとき] <definedNames> → parse_defined_names() → ItemType::NamedRange
          （sheet_or_section: ローカル名ならその参照先シート名、ブック全体スコープなら "(ブック全体)"、location: 参照範囲文字列）
  → xl/sharedStrings.xml → 共有文字列テーブル構築（ふりがな `<rPh>` は除外）
  → xl/styles.xml → 取り消し線スタイルインデックス収集（skip_strikethrough のとき）
  → xl/styles.xml → parse_date_xf_indices()（常に）、xl/workbook.xml → parse_date1904()
  → 各シート xl/worksheets/sheetN.xml:
      シートの XML は parse_sheet() で 1 回だけ解析する（DP-XML-17）
      セル値 ParseSheetCellsHandler → 取り消し線スキップ判定
        → date_text::cell_texts()（日付の書式の数値セルは日付の書き方の候補。DP-PARSER-14）
        → date_text::first_match() → MatchResult
        （inlineStr `<is>` 配下のふりがな `<rPh>` は sharedStrings と同様に除外）
      ハイパーリンク除外
      コメント xl/commentsN.xml
      図形テキスト xl/drawings/drawingN.xml → extract_drawing_texts()（段落ごと。DP-XML-16）
        図形の代替テキスト（<xdr:cNvPr descr="...">）→ collect_shape_attr_values() → ItemType::AltText（location: "図形(代替テキスト)"）
        図形名（<xdr:cNvPr name="...">）→ collect_shape_attr_values() → ItemType::ShapeName（location: "図形"）
      シート rels の種類が table（または Target に "tables/table"）→ parse_table_name() → ItemType::TableName（location: "(テーブル名)"）
      シート rels の種類が slicer（または Target に "slicers/slicer"）→ parse_slicer_names() → ItemType::Slicer（location: "(スライサー名)"）
      図形の rels の種類が chart・chartEx（または Target に "chart"）→ extract_chart_texts() → ItemType::Chart（location: "グラフ"）
      [include_formulas=true のとき]
        セル数式 <f> → ParseCellFormulasHandler → ItemType::Formula
        条件付き書式 <conditionalFormatting> → ParseConditionalFormatsHandler → ItemType::ConditionalFormat
        入力規則 <dataValidation> → ParseDataValidationsHandler → ItemType::DataValidation（location: sqref。数式（`<formula1>`等）を持つ要素のみ対象）
  → ヘッダー/フッター xl/worksheets/sheetN.xml 内 <headerFooter>
      oddHeader / oddFooter / evenHeader / evenFooter / firstHeader / firstFooter
      → split_hf_sections()（書式コードを除き左・中央・右に分割）→ 区画ごとに ItemType::HeaderFooter
        （location: "ヘッダー(左)" / "フッター(偶数ページ・中央)" 等。DP-XLSX-5）
  → docProps/{core,custom,app}.xml → read_doc_props()
      → タイトル/サブジェクト/作成者/キーワード/説明・カスタムプロパティ（ユーザー定義）・会社名/管理者
      ※ 実装では本文より先に処理する。3パートの連結順は DP-PARSER-10
```

### DOCX（docx.rs）

```
search_docx(path)
  → 本体（officeDocument。通常 word/document.xml）→ 本文段落・表セル
      図形の代替テキスト（<wp:docPr descr="...">）→ CollectShapeAttrValuesHandler → ItemType::AltText（location: "図形(代替テキスト)"）
      図形名（<wp:docPr name="...">）→ CollectShapeAttrValuesHandler → ItemType::ShapeName（location: "図形"）
      ※ docx は `docPr`（外側のDrawing要素）のみ対象。内側の `pic:cNvPr` は対象外（同一図形で descr/name が重複しうるため二重ヒット回避。xlsx/pptx は逆に `cNvPr` のみが descr/name を持つため対称的に正しい）
  ※ 以下のパート名は通常の名前。本体の rels の種類から探し、固定の名前のものも検索する（DP-PARSER-18）
  → word/header*.xml, footer*.xml → H&F（rels の順、残りは名前順。表示の「ヘッダー」「フッター」は、種類で見つけたものは種類で決める）
  → word/comments.xml → コメント
  → word/footnotes.xml → 脚注（表セルも TableCellHandler で ItemType::TableCell として配線）
  → word/endnotes.xml → 文末脚注（同上）
  → word/glossary/document.xml → 文書パーツ（ビルディングブロック）
      本文と同一スキーマとして parse_story()（ParagraphHandler と TableCellHandler）で読む → ItemType::BuildingBlock（location: "段落N" / "表N[行R列C]"。区分名は sheet_or_section の "文書パーツ" が持つので location に重ねない。ヘッダー/フッター・脚注・文末脚注も同じ形。コメントは通し番号 "N"）
  → word/document.xml <w:instrText> → FieldCodeHandler → ItemType::FieldCode（location: "フィールドコード"）
      HYPERLINK/XE のみ対象。TOC/PAGEREF/SEQ/REF 等の構造用フィールドコードは対象外
      （実データ調査（fixture 29件・instrText 861件）で無価値なノイズと確認済み。
      tests/integration/gif_realworld.rs::gif_smoke_docx_pagerefs_are_not_indexed_as_field_code で実fixture回帰検知）
      ※ word/document.xml の本文のみ走査（ヘッダー/フッターは対象外。コスト抑制のための意図的な非対応）
      ※ RunFilter（隠し文字/取り消し線スキップ）は適用されない。TrackedDeletionHandler と同じ既存パターン
      ※ 複数の run に分かれた instrText は、fldChar の begin から separate（なければ end）までを連結して読む。
        入れ子のフィールドは外側と別に読む。フィールドの外と結果の部分にある instrText は、1 要素ずつ読む。
        separate も end もないフィールドには、後ろにある、自分の begin を持たない instrText もつながる
      ※ `<w:fldSimple w:instr="…">` の形で書かれたフィールドは読まない（tests/fixtures の docx には無い）
  → 本体の rels（通常 word/_rels/document.xml.rels）を走査:
      種類が chart・chartEx（または Target に "chart"）→ word/charts/chartN.xml → extract_chart_texts() → ItemType::Chart（location: "グラフ"）
      種類が diagramData（または Target に "diagrams/data"）→ word/diagrams/dataN.xml → extract_diagram_texts() → ItemType::Diagram（location: "図表"、SmartArt）
      ※ S-5: normalize_zip_path() 後のパスが "word/" 始まりでない場合は拒否（docs/SECURITY.md 参照）
      ※ グラフの rels 構造（document.xml.rels に直接 chart 関係）は合成フィクスチャでのみ検証済み。実際に Word で作成したグラフ入り docx での確認は未実施（SmartArt は tests/integration/gif_realworld.rs の gif_smoke_pptx_smartart_is_searchable / gif_smoke_docx_smartart_is_searchable で実ファイル確認済み）
  → docProps/{core,custom,app}.xml → read_doc_props()
      → タイトル/サブジェクト/作成者/キーワード/説明・カスタムプロパティ（ユーザー定義）・会社名/管理者
      ※ 実装では本文より先に処理する。3パートの連結順は DP-PARSER-10
  ※ テキストボックス: <mc:AlternateContent> 内 <w:txbxContent>
  ※ 隠し文字（<w:vanish>）: RunFilter.exclude_hidden が真のとき run 単位で除外（WmlRunState が判定）。
    コメント（extract_comments）・変更履歴の削除テキスト（TrackedDeletionHandler）は対象外（意図的な非対応）
  ※ ParagraphHandler は <w:tbl> 内の <w:p> を段落として扱わない（in_table カウンタで判定）。
    表セルは TableCellHandler が別途担当するため、本文/H&F/脚注/文末脚注/グロッサリーの
    全パートで 2 つのハンドラーを対で使う（片方だけ使うとテーブル内容が欠落する）。
    TableCellHandler は <w:tbl> のネスト（表の中の表）を frames（TableCellFrame の
    スタック）で追跡し、ネスト表に入る前の外側セルの状態（in_row/row_idx/col_idx/in_cell/cell_buf）
    を退避・復元する。これによりネストしたテーブルを含むセルでも、ネスト前後の外側テキストが
    失われない（frames がない場合、ネスト表の開始/終了で外側セルの蓄積が破棄・未 push になる）。
  ※ テキストボックスは段落の中に段落が入れ子になる。ParagraphHandler は外側の段落の状態を退避し、
    前後の文字をつないだ 1 段落として、中の段落より後に返す（DP-XML-13）。
    <mc:Choice> と <mc:Fallback> に同じ段落・表がある場合は、1 回だけ返す（DP-XML-18）。
  ※ w:moveFrom/w:moveTo（変更履歴の移動）は通常の <w:t>（<w:delText> ではない）を使うため、
    特別扱いなしに ParagraphHandler で拾われる。移動元・移動先の両方に同じテキストが
    出現するため、検索結果には同じ移動文が2箇所（移動元段落・移動先段落）でヒットする
    （Word 自体が変更履歴表示時に両方表示する挙動と一致するため意図的に変更していない）。
```

### PPTX（pptx.rs）

以下のパート名は通常の名前で、実際のパートは `_rels` の種類から探す（DP-PARSER-18）。

```
search_pptx(path)
  → 本体（officeDocument。通常 ppt/presentation.xml）
      → <p:sectionLst>/<p:section> の name 属性 → collect_attr_values() → ItemType::SectionName（sheet_or_section: "プレゼンテーション", location: "セクション名"）
      → <p:sldIdLst> の <p:sldId r:id> → extract_slide_ids() → スライドの順番と番号
  → ppt/slides/slideN.xml → スライド本文（番号順。番号の決め方は DP-PARSER-18）
      exclude_hidden=true のとき <p:sld show="0"|"false"> のスライドを除外（is_slide_hidden()）
      除外したスライドをエントリ名で hidden_entries に記録
      図形の代替テキスト（<p:cNvPr descr="...">）→ CollectShapeAttrValuesHandler → ItemType::AltText（location: "図形(代替テキスト)"）
      図形名（<p:cNvPr name="...">）→ CollectShapeAttrValuesHandler → ItemType::ShapeName（location: "図形"）
      → 各スライドの rels を走査（非表示のスライドは notesSlide と slideLayout だけ）:
          種類が chart・chartEx（または Target に "chart"）→ extract_chart_texts() → ItemType::Chart（location: "グラフ"）
          種類が diagramData（または Target に "diagrams/data"）→ extract_diagram_texts() → ItemType::Diagram（location: "図表"、SmartArt）
          種類が comments（レガシーと 2018/10。または Target に "comment"）→ extract_pptx_comment_texts() → ItemType::Comment（location: "コメント"）
              レガシー形式（ppt/comments/commentN.xml、`<p:text>`）・モダン/365スレッド形式
              （ppt/commentThreads/commentN.xml、`<txBody>` 内の `<a:p>`、返信 `<p188:replyLst>` を含む）の
              両方に対応。両形式とも `<p:text>` と `<a:p>` を無条件に両方試すので、形式は判別しない
              ※ 実際に Office で作成したコメント付き pptx での検証は未実施（詳細: docs/KNOWN_LIMITATIONS.md）
          ※ S-5: normalize_zip_path() 後のパスが "ppt/" 始まりでない場合は拒否（docs/SECURITY.md 参照）
  → ppt/notesSlides/notesSlideN.xml → 発表者ノート
      notesSlideN.xml の N は「N番目に作成されたノートパート」の番号でありスライド番号ではない
      （OOXML ではパート名は不透明）。対応スライドの決め方と非表示の扱いは DP-PARSER-18。
      結果は対応するスライドの番号順
  → ppt/slideLayouts/slideLayoutN.xml → スライドレイアウト
  → ppt/slideMasters/slideMasterN.xml → スライドマスター
  → ppt/notesMasters/notesMasterN.xml → ノートマスター
  → ppt/handoutMasters/handoutMasterN.xml → 配布資料マスター
      ※ マスターは本体の rels、レイアウトはスライドマスターとスライドの rels から探し、固定の名前のものも検索する
  → docProps/{core,custom,app}.xml → read_doc_props()
      → タイトル/サブジェクト/作成者/キーワード/説明・カスタムプロパティ（ユーザー定義）・会社名/管理者
      ※ 実装では本文より先に処理する。3パートの連結順は DP-PARSER-10
```

### テキスト/エンコーディング（text.rs）

```
search_text(path)
  → ファイル全体読み込み (bytes)
  → UTF-16 BOM 手動判定 (FF FE / FE FF)
  → ESC（0x1B）を含まない正しい UTF-8: そのまま使う（BOM は除く）
  → それ以外: chardetng::EncodingDetector で推定
  → encoding_rs でデコード
  → 行単位で matcher に渡す
```

### ODF（odf/）

```
search_odt_file(path)        search_ods_file(path)         search_odp_file(path)
  → content.xml 解析           → content.xml 解析             → content.xml 解析
    本文段落                     シートのセル（A1記法）             <draw:page> 要素ごとに
    表セル（行R列C形式）           コメント                          ページのスタイルを引き、
    テキストボックス               非表示シート/行/列スキップ           非表示ならスキップ
    コメント・脚注/文末脚注         取り消し線スキップ                  スライド本文・ノート・コメント
    取り消し線スキップ                                             → styles.xml 解析
    隠しセクション/隠し段落/                                          マスタースライド
    隠しテキストフィールドスキップ
  ※ 脚注/文末脚注は <text:p> 内インライン → 外側段落コンテキスト退避/復元
  ※ 隠しセクション: <text:section text:display="none"> を hidden_section_stack（Vec<bool>）で
    入れ子追跡。exclude_hidden=true のとき、スタックに true が1つでもあれば配下のテキストを
    取り消し線と同じく文字の取り込みを止める（odt.rs のみ。ods/odp には該当概念なし）
  ※ 隠し段落: <text:hidden-paragraph> は ODF 仕様上、段落レベル要素ではなく
    段落に埋め込まれるインラインフィールド（正しい構造: <text:p><text:hidden-paragraph
    text:is-hidden="true"/>本文</text:p>）。段落開始トリガーとしては扱わず、
    Start/Empty いずれのイベントでも「現在開いている外側段落」（outer.depth > 0）に対して
    exclude_hidden=true かつ text:is-hidden="true" のとき hidden_para_suppressed フラグを立て、
    段落終了時に push_if_match を抑制するかどうかに使う。text:condition（条件式）自体は評価しない。
    text:is-hidden はアプリが保存時に条件式を評価した結果のキャッシュ値であり、
    属性が無ければ非表示と判断しない（安全側デフォルト。実際の LibreOffice 出力で
    text:is-hidden が付与されるかどうかは未検証、詳細: docs/KNOWN_LIMITATIONS.md）。
  ※ 隠しテキストフィールド: <text:hidden-text> は ODF 仕様（§7.7.4）上、hidden-paragraph とは
    異なり <text:span> と同様に開始/終了タグで囲まれた文字データ内容を持つインライン要素
    （"has character data content"。text:string-value 属性は条件が偽のときの表示テキストを
    任意に上書きするだけで、主な格納場所ではない。ODF 1.2/1.3 仕様書で直接確認済み）。
    hidden_text_skip_depth（u32）で Start/End を対称にカウントし、exclude_hidden=true かつ
    text:is-hidden="true" の間だけ文字・空白・タブ・改行の取り込みを止める。hidden-paragraph と
    異なり段落全体ではなくインラインの一部だけを隠す。属性が無ければ非表示と判断しない点、
    text:condition を評価しない点は hidden-paragraph と同じ。text:string-value は未使用
    （インデックス対象は要素の文字データ内容のみ）
  ※ 空白（text:s）・タブ（text:tab）・改行（text:line-break）は、3 形式とも push_whitespace()（mod.rs）が
    文字に直す。同じ種類の要素を増やすときは、4 つのハンドラーの分岐と、
    xml_ns.rs の一覧（DP-XML-14）にも名前を足す
  ※ スタイル（取り消し線・非表示スライド・非表示シート）は styles.rs が集める（DP-XML-15）。
    スパン・段落・セルの取り消し線は context.rs の StrikeStack が持ち、4 つのハンドラーで共用する
  ※ 3形式とも ZIP を開く→content.xml/styles.xml 読み出し→styles.xml の office:styles 収集
    までは search_odf_file()（mod.rs）が担い、各 search_od?_file() は
    形式別の解析クロージャを渡すだけ（DP-XML-7）
  ※ ods のシートに直接置いた図形（table:shapes）の段落は、中の表のセルも含めて
    ItemType::DrawingTextBox、図形のコメントは Comment（location はどちらも "図形"）
  col_to_label(): 列番号 → A1記法（ODS 用。col 1→"A", 26→"Z", 27→"AA"）
```

### ZIP セキュリティヘルパー（zip_util.rs）

ZIP まわりの防御は **2つの独立した関数**が担う。片方は ZIP エントリの中身を、
もう片方は rels の Target パス文字列を対象にしており、責務は重ならない。

```
read_zip_entry_result(archive, name) -> Result<Option<String>, String>  ← ZIP エントリを読む
  → エントリが存在しない                       → Ok(None)
  → エントリを開けない（ローカルヘッダー破損など） → Err
  → ヘッダー宣言の展開後サイズ > 50MB          → Err (S-2 の1段目)
  → take(50MB + 1) で読み、長さが 50MB 超      → Err (S-2 の2段目＝二重防御。zip 9 では到達しない)
  → 読めた場合のみ Ok(Some(String))（メモリ上）を返す

PartFailures::read(archive, name) -> Option<String>   ← 上を呼び、失敗を記録する
  → 不在と失敗はどちらも None。失敗は into_warnings() でスキップ一覧の警告になる
    （DP-PARSER-16）

normalize_zip_path(rels_path, target) -> String   ← ZIP 内パス文字列を正規化する
  → `_rels/.rels` の Target は ZIP のルートを基準にする
  → ".." は components が空でないときだけ pop する (S-1)
  → 結果が ZIP ルートより上に出ることはない
```

`normalize_zip_path()` が扱うのは **ZIP アーカイブ内のパス文字列**であって、
ファイルシステムのパスではない。**パート読み出しに使う**呼び出し元（xlsx / docx / pptx
の rels 解決。`opc::Package::locate()`）は、正規化した結果をさらに期待ディレクトリ配下かどうかで弾く（S-5）。
例外は 2 つある。文書のプロパティはフォルダを問わない（DP-PARSER-18）。`pptx.rs` の
ノートの rels の部分一致は、参照先を「どのスライドか」の判定にだけ使い、読み出さないためガードを持たない。

**シンボリックリンクの検査は無い（設計上の帰結であって漏れではない）。** ZIP エントリを
ファイルシステムへ展開する処理が存在しないため、リンクを辿る経路自体が無い
（`read_zip_entry_result` は `read_to_end` + `String::from_utf8` でメモリに読むだけ。**ZIP エントリ名を出力先パスに
使ってファイルを作る処理はどこにも無い** ── `result.rs` の CSV 保存も `session.rs` の
セッション保存も、出力先は利用者が選んだパスである。ここで数えているのは OfficeGrep
自身のコードによる書き出しだけで、eframe の `persistence` フィーチャ（`Cargo.toml` で
有効）が eframe/egui 側で行う状態永続化は含まない）。

### 対応コンテンツ早見表

| フォーマット | 本文 | H&F | コメント | 図形 | グラフ | SmartArt | 注釈 | 数式(opt) |
|------------|:---:|:---:|:-------:|:---:|:---:|:---:|:---:|:--------:|
| .xlsx | ✓ | ✓ | ✓ | ✓ | ✓ | — | — | ✓ |
| .xls | ✓ | — | — | — | — | — | — | — |
| .ods | ✓ | — | ✓ | ✓ | — | — | — | — |
| .docx | ✓ | ✓ | ✓ | ✓(TB) | ✓ | ✓ | ✓(脚注) | — |
| .doc | stub | — | — | — | — | — | — | — |
| .odt | ✓ | — | ✓ | ✓(TB) | — | — | ✓(脚注) | — |
| .pptx | ✓ | ✓(master) | ✓ | ✓ | ✓ | ✓ | ✓(notes) | — |
| .ppt | stub | — | — | — | — | — | — | — |
| .odp | ✓ | ✓(master) | ✓ | — | — | — | ✓(notes) | — |
| .pdf | text-only | — | — | — | — | — | — | — |
| .txt等 | ✓ | — | — | — | — | — | — | — |

※ 図形 `✓(TB)` はテキストボックス（`<w:txbxContent>` / ODF `<draw:text-box>`）のみ対応（図形全般ではない）。.pptx はスライド本文抽出がテキストを持つ図形を区別せず一律に拾うため注釈なし。
※ .xlsx の 数式(opt) 列には数式・条件付き書式に加え、名前付き範囲（`ItemType::NamedRange`）・入力規則（`ItemType::DataValidation`）を含む（いずれも `include_formulas` オプション ON が前提）。
※ .xlsx の 本文 列にふりがな（`<rPh>`）は含まない（意図的な除外。判断根拠: DP-XLSX-4）。
※ .docx の 本文 列にはフィールドコード（`ItemType::FieldCode`、HYPERLINK/XE のみ）を含む。
※ .pptx の コメント `✓` はレガシー・モダン/365スレッド両形式に対応（詳細: 「PPTX（pptx.rs）」）。実 Office ファイルでの検証状況は `docs/KNOWN_LIMITATIONS.md` 参照。
※ .xlsx / .docx / .pptx の 図形 列には、代替テキスト（`ItemType::AltText`）に加え図形名（`ItemType::ShapeName`、`cNvPr`/`docPr` の `name` 属性）を含む。ODF（.odt/.ods/.odp）は対象外。

---

## データフロー

```
ユーザー操作（「▶ 検索」ボタン / 入力欄の Enter キー / 「この N ファイルで再検索」）
  └─ AppState::start_search()
       ├─ AtomicBool をリセット
       ├─ mpsc::channel を新規作成
       └─ start_search(criteria, sender, cancel) でバックグラウンドスレッド起動

バックグラウンドスレッド（searcher.rs）
  ├─ walk_folder（走査エラーは Skipped、リンクは追跡せず NotTarget、`~$` のファイルも NotTarget: DP-PARSER-13。扱えない名前も NotTarget: DP-PARSER-17）→ 拡張子フィルタ（3層）→ サイズフィルタ（S-6。超過した未知拡張子は先頭でバイナリ判定: DP-PARSER-12）→ グロブフィルタ（S-7）
  │   拡張子フィルタ3層: ①既知Office→収集 ②BINARY_EXTS→「対象外」スキップ ③未知+target_text→収集（NULL判定は後段）
  ├─ .doc/.ppt を seq_files、それ以外を other_files に分離
  ├─ other_files: rayon par_iter → search_file_with_timeout()
  └─ seq_files: 逐次ループ → search_file_with_timeout()
       各ファイルごと: CurrentFile → [Result...] または Skipped → Progress
       完了時: Done

eframe::App::update() 毎フレーム
  └─ AppState::poll_receiver()
       ├─ SearchController::poll() に委譲（SearchMsg 処理・results 蓄積）
       ├─ poll() が true なら、空いたメモリを OS へ返す（キャンセルした検索も。DP-ASYNC-3）
       ├─ poll() が true なら経過秒を確定し、エラーが無ければ完了ステータスとトーストを出す（キャンセルした検索は除く）
       └─ csv_inbox.read(ui) で CSV 保存通知を回収 → toasts でトースト表示

結果操作
  ├─ 並べ替え（sort_column）→ dirty flag キャッシュ第1段（view_cache.sort_key）→ view_cache.sorted_order
  ├─ 絞り込み（result_filename_filter）→ dirty flag キャッシュ第2段（view_cache.filter_key）→ view_cache.filtered_indices
  │   ※ 二段に分ける理由は DP-SORT-5 参照
  │   → ファイル別表示のときだけ第3段（view_cache.group_key → view_cache.rows）: DP-SORT-10
  │   → egui_table の仮想スクロールで全件を連続描画（ページ送りなし）
  ├─ ドリルダウン: drilldown_files にファイルリストをセット → その場で再検索（start_drilldown_search）
  ├─ 検索結果保存: AppState::save_data() で結果・スキップ一覧・検索フォルダ・検索時の条件（searched_form）を複製し、別スレッドで実行
  │   → rfd の save_file() で結果 CSV のパスを選ぶ
  │   → save_targets() で同じフォルダの <基本名>.csv / <基本名>_スキップ.csv / <基本名>_条件.json を決める
  │   → existing_conflicts() が空でなければ confirm_overwrite() で 1 回確認する（既定は「いいえ」。いいえなら何もしない）。
  │      選んだ CSV の上書きは OS の保存画面が確認するので含めない
  │   → save_results(): 条件 JSON を組み立ててから（上限を超えていれば何も書かない）、結果 CSV、スキップ一覧（0 件なら古い同名ファイルを削除）、条件 JSON の順に書く
  │   → egui_inbox::Sender<CsvResult> で結果通知
  │   スキップ一覧 CSV のパスは SearchController::search_folder() を基準にフルパスにする（画面の表示は相対のまま）
  └─ 条件保存: save_session() / load_session()（FormState ↔ JSON）
```

---

## 非同期処理の仕組み

- **スレッド構成**: UI スレッド + 検索バックグラウンドスレッド（1本）。タイムアウト有効時はさらにファイルごとにワーカースレッドを追加生成。
- **チャネル**: `mpsc::channel`。バックグラウンドは `tx.send()` を逐次呼び出し（Rayon 内から並列送信）。
- **ポーリング**: `update()` 冒頭で `try_recv()` をノンブロッキングに呼ぶ。
- **中断**: `cancel_flag: Arc<AtomicBool>` を `true` にセット。searcher は `Ordering::Relaxed` でポーリングしてリターン。中断後も取得済みの結果は `results` に保持される。
- **タイムアウト**: `search_file_with_timeout()` が `run_with_bounded_timeout()`（ワーカースレッド + `recv_timeout`）で実装。タイムアウト時はスレッドを放棄（join しない）。放棄されたスレッドはプロセス全体で共有する `static LEAKED_TIMEOUT_THREAD_COUNT`（`AtomicUsize`）でカウントされ、`MAX_LEAKED_TIMEOUT_THREADS`（既定 64、仮値）に達している間は、新しいファイルを検索せずにスキップし、理由をスキップ一覧に載せる。制限時間内のスレッドは数えない。数えると、キャンセルした検索の処理が残っているだけで、次の検索のファイルがスキップされる。2026-12-27 より前は、タイムアウトなしで完了を待っていた。終わらないファイルが上限の本数を超えてあると、全ワーカーが待ち続けて検索が終わらなかった。カウンタを減らすのは spawn したスレッド内の `Drop` ガード（`std::mem::DropGuard`）で、放棄と同時にスレッドが終わっていたときだけ呼び出し側が減らす。そのため、スレッドが実際に終了するまで枠は空かない。応答しないファイル I/O・外部クレート（`pdf_oxide`/`calamine`）の異常系が連続しても OS スレッドが際限なく増え続けないためのセーフティネット（詳細: `docs/KNOWN_LIMITATIONS.md`「タイムアウト時にスレッドが残留する可能性がある」）。完了を待つ経路（タイムアウト 0）も `run_on_scoped_thread` で別スレッドにする。パニックが rayon へ伝わると検索スレッドごと終わり、残りのファイルが検索されない。`catch_unwind` で同じワーカーを使い続けないのは、パーサーのスレッドローカルが次のファイルに残るため（pdf_oxide の `load_object` は再帰の深さと解決中の参照をパニック時に戻さない）。それ以外の理由で `Done` の前に検索スレッドが終わったときは、`SearchController::poll` が切断を検知してエラーを表示し、検索を終える。
- **`file_not_contains` の第2パス**: `search_file()` 内で主検索が非空のときのみ実行する。`;` 区切りの N パターンは `matcher::build_combined_pattern()` が `(?:pat1)|(?:pat2)|...` の形で 1 本の正規表現に結合し、`dispatch()` の再呼び出しは N によらず常に 1 回になる（旧実装はパターンごとに `dispatch()` を再呼び出しし、N パターン指定時は主検索+最大N回のパース呼び出しが発生していた）。結合にあたっては次の制約が効く。
  - 各パターンは個別に `matcher::build_pattern()` で検証してから結合するため、無効な正規表現に対するエラーメッセージの帰属（どのパターンが原因かの粒度）は変わらない
  - パターン長上限（`docs/SECURITY.md` S-4、1000文字）は「パターン1本ごと」にのみ適用し、結合後の文字列には再適用しない（N パターンで人為的に超過させないため）
  - コンパイル後サイズ上限（`docs/SECURITY.md` S-4）は結合前の各パターンに加えて「結合後の1本」に対しても適用される（個々のパターンが上限内でも、合計すると上限超過でエラーになりうる）
  - 結合が起きるのは `use_regex=false` のときだけ（`use_regex=true` は `;` で分割せず常に1語。DP-SEARCH-1）。`use_regex=false` の各語は `regex::escape` 済みでキャプチャグループを持たないため、結合による名前重複は起きない

  `exclude_pattern`（行レベル除外）は結合の対象外で独立して動作し、`exclude_pattern` でフィルター済みの行も第2パスの判定対象に含まれる（第2パスは生の `dispatch()` 結果を使う）。PDF は主検索・第2パスとも `parser_registry::PatternSet`（`general` + `pdf`）経由で渡され、`pdf_fuzzy_whitespace` 有効時は `pdf` 側に `matcher::build_combined_fuzzy_pdf_pattern()` の結果が乗る（DP-PDF-5 対応、詳細は同 DP 参照）。

---

## UI 構造

```
eframe::App::ui(ui, frame)  [app.rs]  ※ egui 0.34: update→ui に移行
  └─ draw_app(ui, state)   ※ eframe::Frame に public コンストラクタが無く
                              テストから駆動できないため本体を分離している
       ├─ text_edit_focused_at_frame_start の記録（結果テーブルのキー操作用。DP-UI-8。enforce_min_window_size の直後）
       ├─ poll_receiver()             [毎フレーム: SearchMsg 回収]
       ├─ Esc キー: 検索中断 / IME イベント処理（ime.composing・ime.committed_this_frame）
       │
       ├─ Panel::top("input_panel_v2")  ※ min_size / max_size を付けない（内容の高さに追従）
       │      ※ パネル直下に ScrollArea は置かない（下記「永続化される UI 状態に注意」）
       │   └─ input_panel::show()                     [input_panel.rs]
       │        │  （行の縦の間隔は `INPUT_ROW_GAP` = 6。egui 既定の 3 では欄どうしが接して見える。
       │        │  `input_rows_are_separated_by_the_row_gap`）
       │        ├─ folder_row()      📁 TextEdit: 検索フォルダ / Button: 参照... [rfd] / ☰ メニュー
       │        │                    （フォルダ変更時にドリルダウン自動クリア・input_error の枠）
       │        ├─ menu()            ☰: 結果を保存（CSV＋条件）… / 条件を保存 / 条件を読み込み / テーマ切替
       │        ├─ pattern_row()     🔍 TextEdit: 検索パターン [Enter検索。検索中は起動しない]
       │        │                    / `.*` 正規表現トグル / Button: ▶ 検索
       │        ├─ chip_row()        条件チップ 4 つ（種別 / 除外 / オプション / 詳細）＋「既定に戻す」
       │        │    │               ＋正規表現 ON 中の「ℹ 正規表現」（ホバーで補足）。
       │        │    │               表示文言は `app_logic::chip_summary`、既定へのリセットは `reset_chip_groups`
       │        │    └─ 各チップは `Popup::from_toggle_button_response`（CloseOnClickOutside）のポップオーバー。
       │        │       中身（types_popover / exclude_popover / options_popover / advanced_popover）は
       │        │       Area に出るのでパネルの高さに影響しない。旧「詳細設定」の高さ制限・床打ちの問題は構造的に無い
       │        └─ regex_error_band() Frame+Label: 正規表現エラー（エラー時のみ・自前の背景色）
       │
       ├─ Panel::top("results_toolbar")  [exact_size = TOOLBAR_HEIGHT 28px。has_progress_content() が
       │      │                           false のときはパネルごと描かない]
       │      └─ results_toolbar::show()                [results_toolbar.rs]
       │           ├─ 検索中 running_row(): ProgressBar（塗りのみ、テキストは乗せない → DP-UI-4）
       │           │    + Label: 件数（N / M ファイル・K件ヒット）+ 処理中ファイル名（幅に余裕があるときだけ）
       │           │    + Button: キャンセル (Esc)（右寄せの子 Ui を `UiBuilder::scope_id` で id 固定。前の件数・処理中が出入りするため）
       │           └─ 完了後 done_row()（左から）: [🔍 N ファイルに限定中｜解除（ドリルダウン中）]
       │                件数 / 「N ファイル · X.X 秒」/ 語別の「⚠ ヒットなし N 語」「✔ 全 N 語ヒット」
       │                （term_hits_note()）/ 形式別内訳バッジ（XLS 84 …。表示のみ）/ 「⚠ エラー N 件 · 対象外 M 件」
       │                （ボタンは `UiBuilder::scope_id` で id 固定。前の形式バッジ・語別表示が幅で出入りするため。
       │                `push_id` は子の自動 id に親のカウンタが混ざるので効かない）
       │                （ポップオーバー: 2タブ（⚠ エラー: `show_skipped_list` / 📁 対象外: `show_not_target_list`、
       │                理由の見出しつき → DP-UI-16）。どちらも `ScrollArea::show_rows` で行仮想化 → DP-UI-1。
       │                高さの上限 SKIPPED_LIST_MAX_HEIGHT、幅は SKIPPED_LIST_WIDTH に固定）
       │                右寄せ: 絞り込み欄（widgets::ime_text_field に id を渡して固定。前に出入りする × で自動 id がずれないため）/ × / 「ファイル別｜一覧」トグル
       │                （選ばれていない側にも枠を描き、隙間なく並べて内側の角を落とした 1 組。`selectable_label` は選ばれていない側を
       │                枠のない文字で描き、押せる部品に見えないため。`view_toggle_is_a_segmented_pair`。選ばれている側は色に加えて
       │                `VIEW_SELECTED_STROKE_WIDTH`（2px）の `selection.stroke` 色の枠で示す。`Button::stroke` だと枠の分だけ
       │                ボタンが大きくなり切り替えで揺れるので、置いた後に矩形の内側へ描き足す。外側は右寄せだが、この 1 組だけは
       │                `allocate_ui_with_layout` で左から右に置き、Tab の順を見た目に合わせる。ロールはラジオボタン。
       │                `view_toggle_marks_the_selected_side_without_relying_on_color` / `view_toggle_tab_order_follows_the_visual_order`）/
       │                「この N ファイルで再検索」。右寄せの子 Ui ごと `UiBuilder::scope_id` で id 固定（左の部品が幅で出入りしても
       │                トグル・再検索のフォーカスが外れないため）。
       │                幅が足りないときの省略は純粋関数 `toolbar_plan`（`ToolbarWidths` は layout_no_wrap の実測）:
       │                形式バッジ → 語別表示 → 絞り込み欄を 110pt に縮める → 再検索をアイコン化 →
       │                エラーと対象外のボタンを「⚠ N · 📁 M」に縮める（読み上げる名前は変えない）の順。
       │                省いた情報は件数ラベルのホバーに回す。エラーと対象外の件数は省かない
       │
       ├─ Panel::bottom("status_bar")  Label: ステータス（⚠ 始まりは warn_fg_color）。件数は出さない
       │
       ├─ Panel::right("detail_pane")  ウィンドウ内寸の幅 ≥ 1000pt のときだけ（`ctx.content_rect()`。
       │    │                          既定幅 300・resizable・200〜600）。→ DP-UI-7
       │    └─ detail_pane::show()                      [detail_pane.rs]
       │         ├─ 見出し: 形式バッジ + ファイル名 → ScrollArea（フォルダ・場所・該当箇所の抜粋と全文）
       │         └─ Panel::bottom("detail_pane_buttons")（入れ子）: ファイルを開く / フォルダを開く / 場所をコピー
       │
       ├─ CentralPanel  → results_view::show()          [results_view.rs]
       │    ├─ 未検索/0件は中央にガイダンス表示（U-4）で早期 return
       │    ├─ 描く直前にも refresh_view_order() を呼び、`effective_view()` で表示を決める（DP-SORT-10）
       │    ├─ キー操作（↑↓・PageUp/PageDown・Home/End・Enter・Ctrl+C・Ctrl+E）の処理と `scroll_to_row` の指定（DP-UI-8）
       │    └─ egui_table::Table（egui_table 0.11 仮想スクロール、ResultsDelegate。見出し行とヒット行は同じ行高 24）
       │         （セル・見出し行の中身は `with_stable_id` で結果の番号から作った明示 id の子 Ui に描く。egui_table の
       │         行・セルの Ui は `id_salt` なので、中の自動 id が表示範囲の先頭からの位置でずれ、Tab で寄せたセルの
       │         フォーカスがスクロールや詳細ペインの出入りで外れるため。同じ理由で、一覧の並べ替えボタンは列から、
       │         ファイル別の一括トグルは固定の名前から明示 id を作る。見出し行のファイル名は、直前のフォルダが幅で
       │         出入りするので、見出し行の中でさらに結果の番号の明示 id に描く）
       │         （Tab で止まるセルの部品は、キーボードでフォーカスを受けたら `scroll_into_view_on_key_focus` で上下 2 行
       │         ＋上端の見出し行の高さを足した矩形までスクロールする。egui_table は見えている行しか描かず、描かれない行は
       │         Tab の候補にならないため。表のスクロール領域は見出し行の裏まで含むので、上側に見出しの高さを足さないと
       │         Shift+Tab が見出しの裏の行へ進んで表の外へ抜ける。ポインタのボタンが押されているフレームは動かさない
       │         （ダブルクリックの 2 回目が別の行に当たるため）。マウスのクリックでは egui が Label にフォーカスを渡さない。
       │         矩形の横幅は部品そのものなので、表が横にはみ出しているときは横方向にも部品が見える位置へスクロールする。
       │         egui_table は列も見えている分しか描かない（`table.rs` の `col_range`）ので、描かれていない列の部品へは
       │         同じ理由で Tab が届かないはずだが、横方向の Tab 送りはテストで確かめていない。部品が表示幅より広く
       │         両端がはみ出しているときは横には動かない。
       │         余白を 2 行にするのは、Tab を押しっぱなしにしたとき、スクロールのアニメーション中でも隣の行が描かれているため。
       │         1 行では、表示領域の端が行のどこで切れるか（ウィンドウ・入力部の高さ）によって、アニメーションの遅れが余白を
       │         上回り、隣の行がまだ描かれずにフォーカスが表の外へ抜けた（2026-10-25。ファイル別で、高さ 690〜740 の 2px 刻み
       │         のうち 14 通り。既定の 720 はたまたま通っていた。前進では下端の行の次が描かれず見出しの一括トグルへ、後退では
       │         見出しの裏の行の前が描かれず結果ツールバーへ抜けた）。60fps で 2 フレームに 1 回のリピートまでは、
       │         この範囲のどの高さでも追いつく（`held_tab_keeps_up_at_every_window_height_*` で固定。一覧とファイル別それぞれ、
       │         行ピッチ 24 の 1 周期ずつ 2 本。余白 1 行で落ちるのはファイル別の 2 本で、一覧は余白 1 行でも落ちない）。1 フレームに 1 回
       │         （30fps 前後）は、1 行のときに抜けるのを一時的な試験で観測した。2 行にしてからは確かめていない。
       │         アニメーションを切る（`ScrollAnimation::none()`）案は、前進は直ったが後退が全高さで抜けるようになった
       │         ので採らなかった（原因は調べていない）。代わりに、Tab でのスクロールが 1 行早く始まる。
       │         なお、egui_table の列幅のつまみ（`Sense::click_and_drag`。FOCUSABLE を含む）は名前もロールもない
       │         Tab の止まり先になっている（未対応））
       │         ├─ 一覧（id_salt "results_list_v2"）: 6列 = 種別（形式バッジ）/ フォルダ / ファイル / 場所 /
       │         │   ヒットした語 / 該当箇所。ヘッダークリックでソート切替（Match 以外。header_cell_ui()）。
       │         │   選択列を先頭に固定順のタイブレーク連鎖が効く（sort_keys / compare_sort_keys）。
       │         │   検索中は並べ替えを保留するため到着順 → 詳細: DP-SORT-1・DP-SORT-5
       │         ├─ ファイル別（id_salt "results_grouped_v2"）: 2列 = 場所 / 該当箇所。ヘッダーのソートは無い。
       │         │   行は `ResultRow`（見出し行 `FileHeader` とヒット行 `Hit`）。見出し行は row_ui() が全列に
       │         │   またがって描く: ▼/▶ ・形式バッジ・フォルダ`\`（控えめな色。DP-UI-5）・ファイル名・右寄せの「N 件」
       │         │   （基準は表の表示領域の右端。長い該当箇所で列が広がっても見える）。
       │         │   フォルダは「どこのファイルか」を先に読ませるためファイル名の左に置く。区切りの `\` はフォルダ側の文字列に含め、
       │         │   ファイル名との間に隙間を空けない。幅が足りないときはファイル名を優先する（`Label::truncate` は残りの幅を
       │         │   使い切るので、ファイル名の幅を先に測り、フォルダには残りだけを与えて省略。残りが `FOLDER_MIN_WIDTH` 未満なら
       │         │   フォルダを出さない）。検索ルート直下のファイルはフォルダを出さない
       │         │   「該当箇所」列のヘッダー右端に一括トグル（`bulk_toggle_ui`）。ラベルは `app_logic::any_group_expanded(view_cache.rows)`
       │         │   （開いた見出し行が 1 つでもあれば「▼ すべて折りたたむ」、全部閉じていれば「▶ すべて展開」）。折りたたみは
       │         │   `results` の全 `file_path` を `collapsed` に入れる（絞り込みで見えないファイルも含む。`AppState::collapse_all_groups`）、
       │         │   展開は `collapsed.clear()`（`expand_all_groups`）。どちらも `collapsed_rev` を進めるだけで全件ソートは走らず、`selected` も変えない
       │         │   該当箇所列の下限は `grouped_preview_min_width`（列名 + 一括トグルの広い方のラベル + 余白。`max(120, 実測)`）。一括トグルと列名が重ならないため（egui_table は初回に列を中身へ縮めて下限で止め、ヘッダーは幅を要求しない）。一覧の列は変えない
       │         └─ ファイル別のヒット行（一覧の行ではない。仮想スクロール・全件表示、cell_ui() で描画）
       │              ├─ 場所:     `location_label()`（例 `Sheet1!C14`・`スライド12`）。本文以外の種別は `kind_tag()`（本文と、表計算以外でタグが
       │              │            区分名か場所と完全一致する行は None）の控えめな色のタグを添える（ファイル別のヒット行は `subdued_text_color`、詳細ペインは weak。DP-UI-5。タグはファイル別のヒット行 results_view.rs と詳細ペイン
       │              │            detail_pane.rs だけ。一覧の場所列は location_cell のみでタグなし）。クリック=location_copy_text() をコピー（全行）。
       │              │            Excel のセル番地に紐づく種別（item_type の許可リスト）で場所がセル番地・範囲の行は
       │              │            「シート名!場所」、それ以外は「ファイル名 区分 場所」（空欄と "-" は省く）。
       │              │            ラベルが空の行は斜体の「コピー」（色指定なし、DP-UI-5）を押し場所として表示
       │              ├─ 該当箇所: build_row_highlight_job() で改行を空白にしてから \x01 \x02 マーカーを背景色ハイライトに変換
       │              │            （LayoutJob。下の「ハイライト描画パイプライン」）
       │              └─ クリックの意味づけ（選択・ダブルクリック・▼/▶）: DP-UI-5、選択の判定: DP-UI-6
       │
       └─ Toasts（egui-notify）
```

### ウィンドウ寸法は `app.rs` の定数が単一の真実源

`DEFAULT_WINDOW_SIZE`（1100×720）と `MIN_WINDOW_SIZE`（700×420）を `app.rs` に置き、
`main.rs` の `with_inner_size` / `with_min_inner_size` はこれを参照する。
レイアウトテストが同じ定数でハーネスを組むため、`main.rs` に literal を書くと
「テストが検証している寸法」と「実際に起動する寸法」が黙って乖離する。

**`with_min_inner_size` だけでは下限は保証されない**（2026-09-29 実画面で確認）。OS が
下限を守るのはマウスでのリサイズ（端のドラッグ）だけで、外部からのプログラム的な
サイズ変更（Win32 `SetWindowPos`、ウィンドウ配置ツール等）では内寸 684×381 まで縮み、
その状態で終了すると eframe の persistence が保存したサイズで次回も最小値未満で起動した。
そこで `app.rs::enforce_min_window_size` が `draw_app` の先頭で毎フレーム内寸を確認し、
不足している軸だけ `ViewportCommand::InnerSize` で最小値まで広げる（判定は純粋関数
`min_size_correction`）。安全装置: 最小化・最大化・フルスクリーン中と内寸不明時は何もしない
（最小化中の内寸 0×0 を補正すると復元を妨げる）／補正要求が無視されて同じ内寸が観測され
続ける場合は再送しない（`AppState::last_min_size_request`。補正が成功すれば保持はクリアされ、
外部が縮め直せばその都度再補正する。回数上限は設けていない）／再描画は要求しない
（egui はイベント時のみ描画するので常時の負荷はない）／DPI 換算の丸めを誤検知しないよう
0.5 ポイントの許容（`MIN_SIZE_EPSILON`）を置く。

**単位はズーム込みのポイントで、egui のズーム（Ctrl+=）に追従する**（ユーザー決定、2026-09-29）。
どの倍率でも 700×420 ポイント＝結果テーブルの 1 行目を保証する代わりに、拡大するとウィンドウが
広がり、倍率を戻しても縮めない（高倍率では画面外にはみ出しうる。承知のうえ）。
`with_min_inner_size` が OS に渡す下限は生成時の倍率で固定される（egui-winit 0.37.0
`lib.rs` の `LogicalSize(zoom_factor * size)`）ため、そのままだと倍率 ≠ 1 で OS の下限と補正の
目標がずれ、端のドラッグを補正が押し返し続ける（レビューで指摘・実画面で再現）。そこで
`ctx.pixels_per_point()`（＝zoom × DPI の scale_factor）が前回送信時（初回は未送信扱い）と異なる
フレームだけ `ViewportCommand::MinInnerSize(MIN_WINDOW_SIZE)` を送り直す。egui-winit はこれを
その時点の `pixels_per_point` 倍の物理 px として `set_min_inner_size` に渡し、winit は物理 px のまま
保存する（DPI が変わっても換算し直さない）。このため、きっかけを zoom だけにすると、DPI の異なる
モニタへ移したときに OS の下限が旧 DPI の物理 px のまま残り、倍率 1 でも同じ押し返しが起きる
（レビュー指摘）。ズームが変わったフレームは `viewport().inner_rect` が旧倍率のポイントのまま
残る（egui `context.rs` のズーム反映処理）ので、`pixels_per_point` が変わったフレームは
`InnerSize` の判定を見送り、`MinInnerSize` の送り直しだけを行う（DPI 変化では単位は混ざらないが、
一律に見送る。初回フレームも同じで、egui は起動直後に入力なしで次フレームを描くため補正は遅れない）。実画面（単一モニタ）: 倍率 2.0 で 1400×840 px に広がり、
その状態で端をドラッグしても 1400×840 で安定して止まる。倍率 1.0 に戻すと 700×420 まで縮められる。
DPI の異なるモニタ間の移動は、実機では検証していない（kittest とソースの読みで担保）。

`MIN_WINDOW_SIZE` の高さ 420 は、UI 再設計（2026-10）後に測り直した次の値から確認している。

**結果テーブルより上の積み上げはウィンドウ高に依存しない。** 結果 20 件・1 ファイルの状態を
700×420 と 1100×720 で測ると、入力部・結果ツールバー・テーブルのヘッダー・1 行目の縦座標は
同じ値になる（下表。2026-10-25、入力部の行間 `INPUT_ROW_GAP` を 6 にした後に測り直した。kittest のテキストラベルの rect で、セルの rect ではない。入力部の下端は
専用ノードがないため「詳細」チップの rect で代用しており、実際のパネル下端はそれより少し下にある）。

| 部位 | 700×420 | 1100×720 |
|---|---|---|
| 入力部（「詳細」チップ行）下端 | 84.2 | 84.2 |
| 結果ツールバー（「20 件」ラベル） | 上端 92.8 / 下端 108.8 | 同じ |
| テーブルヘッダー（「該当箇所」ラベル） | 上端 127.2 / 下端 143.2 | 同じ |
| 一覧の 1 行目（「本文 1」） | y = 151.0〜167.0 | 同じ |
| ファイル別の見出し行（`f1.docx`） | y = 151.0〜167.0 | 同じ |
| ファイル別の 1 つ目のヒット行 | y = 175.0〜191.0 | 同じ |
| ステータスバー（ラベル）上端 | 393.0（下端 409.0） | 693.0（下端 709.0） |
| 行ピッチ | 24 | 24 |

動くのは下部パネルのステータスバーだけで、その上端はウィンドウ高 − 27（393 = 420 − 27、
693 = 720 − 27）。ウィンドウを縦に広げた分がそのまま結果テーブルのビューポートになる。
700×420 では、一覧の 1 行目の下端 167 からステータスバー上端 393 までに行ピッチ 24 で
（1 行目を含めて）10 行が入る。egui_table は**ビューポートに行が入らないとヘッダーだけを描き、行を 1 件も
構築しない**（検索結果があるのに表が空に見える）ので、1 行目が出る条件は
「行下端 ≦ ステータスバー上端」で、最小ウィンドウでの余裕は 226px（行間を広げる前は 232px）。

最悪ケースは、上に積まれるものが伸びる経路を同時に出した状態（正規表現エラー帯・
ドリルダウン中の表示・「ℹ 正規表現」）でも固定している。
`min_window_list_view_shows_enough_hit_rows` は一覧でヒット行 8 行以上（同時に出した状態では
7 行以上）、`min_window_grouped_view_shows_header_and_seven_hits` はファイル別で見出し 1 行 +
ヒット 7 行以上（両状態とも）を要求する。`first_result_row_is_rendered_in_the_minimum_window` が
1 行目の描画を固定する。
スキップ一覧と条件チップのポップオーバーは Area に出るのでレイアウトを押さず、
これらの積み上げには入らない（`skipped_popover_does_not_move_the_first_row` が 1 行目の
位置の不変を固定する）。

入力部の高さがウィンドウ高に依存しないことは `input_panel_height_does_not_depend_on_window_height`、
チップ行の下端が予算 `INPUT_PANEL_BUDGET`（100px。spec の見込みに余裕を足した予算値で、
パネルの境界ではない）以内であることは `input_panel_fits_its_budget_in_the_minimum_window` が固定する。

この表の値は 20 件・1 ファイル・既定のフォームという測った状態のもので、境界値ではない。
上の「最悪ケース」の状態でも 1 行目が出ることはテストが固定するが、余裕の大きさ
（226px）は最悪ケースでは小さくなる（その値は測っていない）。見出し行の「N 件」は、
該当箇所が長くて列が広がっても表の表示領域の右端に置く
（`min_window_grouped_view_keeps_the_count_visible_*` が 700 幅で表示領域内に見えることを固定する）。

旧レイアウト（折りたたみ「詳細設定」とインラインのスキップ一覧がパネルの高さを押す構成）で
あった入力パネルの `max_size` と、結果テーブルの取り分を守るための予約定数
（`RESULTS_MIN_HEIGHT` など）は、入力部がポップオーバーに移って内容の高さが固定になったため
削除した。以前の「1 行目 y=363〜379」「405px で不成立・410px で成立」といった値は旧レイアウトの
ものであり、上表で置き換えた。

### 永続化される UI 状態に注意

egui は「前フレームの実測値」を `insert_persisted` で保存し、次フレームの入力にする箇所が
複数ある。eframe の `persistence` feature が有効なため、これらは**アプリを再起動しても残る**。

| 状態 | 保存元 | 影響 |
|------|--------|------|
| パネルの高さ・幅 | `PanelState`（`panel.rs`）。パネルの ID がキー | 既定値を変えても既存ユーザーには反映されない。詳細ペイン（`resizable`）の幅も再起動後に残る |
| 結果テーブルの列幅 | `egui_table::Table`（`table.rs`）。`id_salt` がキー | 同上。`LIST_COLUMNS` / `GROUPED_COLUMNS` の既定幅の変更は、ID が同じなら新規ユーザーのみ |

**UI 再設計（2026-10）で、パネルとテーブルの ID を付け替えた。** 古い高さや列幅を新しいレイアウトに
引き継がないため（列の構成が 8 列から 6 列／2 列に変わり、入力部の高さの決め方も変わった）。
未公開のアプリなので移行は考えず、旧 ID の保存値は読まれないまま残る。

| 対象 | 現在の ID | 旧 ID |
|---|---|---|
| 入力パネル | `input_panel_v2` | `input_panel` |
| 結果ツールバー | `results_toolbar` | `progress_panel`（役割が違うので別物） |
| 詳細ペイン（右）／その下端のボタン | `detail_pane` / `detail_pane_buttons` | なし（新規） |
| 結果テーブル（一覧） | `id_salt` = `results_list_v2` | `id_salt` なし（既定の ID） |
| 結果テーブル（ファイル別） | `id_salt` = `results_grouped_v2` | なし（新規） |

今後、列の構成やパネルの高さの決め方を変えるときも同じ手順で ID の接尾辞を上げる。`status_bar` は
高さの決め方を変えていないので ID を変えていない。

**パネル直下に `ScrollArea` を置いてはいけない。** パネルの高さは内容の実測 rect から決まる
ため、`ScrollArea` が可用領域を埋めると「内容の高さ = パネルの高さ」となり、パネルが
自分の現在の高さを再生産し続ける不動点にハマる。`set_clip_rect` ではみ出しが見えないので
症状が出ないまま、パネルが永久に伸びなくなる。高さを抑えたい場合は、
**内側の特定セクションだけ**を上限付き `ScrollArea` にし、その上限はパネルの外で算出して渡す。

その上限の計算に使う「ここまでに積まれた高さ」は**定数で見積もらず実測する**
（`ui.cursor().top() - panel_top`）。かつ**測定点は `ScrollArea` を作る直前**に置く
（呼び出し元で測ると、見出しなどの上に積まれる部品を取りこぼして、後続のボタン行が
パネル上限の外へ押し出されて消える）。`ScrollArea` より上に積まれるものは
その高さに依存しないため、同一フレームで実測してもループにはならない。
（現行で上限付き `ScrollArea` を内側に置くのは、詳細ペインとスキップ一覧のポップオーバーだけ。
入力パネルには置かない。）

**`ScrollArea` の `max_height` は `min_scrolled_size`（既定 `Vec2::splat(64.0)`）に床打ちされる。**
`inner_size[d].max(min_scrolled_size[d])`（`scroll_area.rs:345, 750`）により、`max_height` に
どれだけ小さい値を渡しても実際の高さは 64px を下回らない。かつてインラインで開いていた
「詳細設定」の中身の `ScrollArea` は、この床のせいで上限を絞ってもボタン行の到達不能を
解消できなかった（`.max(0.0)` は無効だった）。上限を 0 近くまで絞りたい場合は
`min_scrolled_height(0.0)` を明示する必要がある。現行の実例は詳細ペイン（`detail_pane.rs`）で、
ボタンを入れ子の下端パネルに固定したうえで、残りの領域の `ScrollArea` に
`min_scrolled_height(0.0)` を付けている。付けないと、低いウィンドウでこの床の 64px が
ボタンを下へ押し出す（`detail_pane_buttons_stay_above_the_status_bar_in_a_short_window`）。
（インラインの詳細設定そのものは、ポップオーバーへ移して廃止した。低いウィンドウで
中身の高さが 0 になる制限も、構造的に起きなくなった。）

**この床は「効かない上限」を症状なしで覆い隠す。** かつてのスキップ一覧（進捗パネルの中身）は
`max_height(120.0)` を渡していたが、`ScrollArea` が可用領域を埋める → パネル高が内容から
決まる、という上記の不動点にハマっており、実際の高さは常に床の 64px だった。ウィンドウを
どれだけ広げても 3 行しか出ず、`max_height(120.0)` は一度も効いていない。床が「それらしい
高さ」を与えるため、症状が「壊れている」ではなく「そういう仕様」に見えるのが厄介なところ。
現在のスキップ一覧はポップオーバー（Area）の中にあり、パネルの高さを決めないので
この不動点は無い。それでも上限（`SKIPPED_LIST_MAX_HEIGHT` = 240）が効くよう、次の手で
高さを固定している。

**内容の高さが自分で計算できるなら、可用領域に委ねず上下限を同じ値で挟んで固定する。**
`show_rows` を使う一覧は行高 × 件数が既知なので、

```
height = ((row_height + item_spacing.y) * len - item_spacing.y).min(上限)
```

を `max_height` と `min_scrolled_height` の両方へ渡せば、可用領域を参照しなくなって
不動点が消える。**行間（`item_spacing.y`）を必ず含めること。** これは `show_rows` が
内部で確定させる内容高そのもの（`scroll_area.rs:966`）で、`row_height * len` で
済ませるとビューポートが内容より `item_spacing.y * (len - 1)` px 短くなり、
上限に当たらない件数でも常にスクロールバーが出て最終行が切れる。

詳細ペインの本文のように内容高が事前に分からない場合はこの手が使えず、
`min_scrolled_height(0.0)` で床を外して、領域が小さければスクロールで読む形にするしかない。

**クリック可能な Label には `sense(Sense::click())` が必須。** egui の `Label` は既定 sense が
`Sense::hover()` なので、`sense` を付けないと `response.clicked()` は恒久的に false になる。

`selectable(true)` の場合は挙動が違う。select_sense として `click_and_drag` が OR される
ため `clicked()` / `double_clicked()` は**マウスでは成立する**が、`select_sense -= FOCUSABLE`
（`widgets/label.rs`）により Tab で到達できない。つまり欠けるのは**キーボード経路だけ**。

### 配色とコントラスト

配色の単一の真実源は `crates/gui/src/theme.rs`。egui 既定の上書き（`light_visuals()` / `dark_visuals()`）と、
呼び出し側に直書きされていた配色（ハイライト・検索ボタン・進捗バー・正規表現エラー枠など）を
すべてここに集約している。

`theme::configure_context()` が本番の `Context` 初期設定（フォント・配色）を集約する。
`OfficeGrepApp::new` とテストハーネスの双方から呼ぶことで、両者が同じ設定を積むことを保証する。

**文字サイズ（`text_styles`）はライト・ダークの両方の Style に設定する**（`ctx.all_styles_mut`）。egui 0.36 の
`set_global_style` / `global_style_mut` は、その時点で有効なテーマの Style にしか書かない（`context.rs`）。
以前はこれを使っていたため、起動時と違うテーマに ☰ メニューで切り替えると、Small が egui 既定の 9pt に戻っていた
（チップ・形式バッジ・統計・種別タグが小さくなる。2026-10-25 に実画面で発見）。`text_styles_apply_to_both_themes` が
両方の起動順で固定する。テーマごとに違ってよいのは `visuals` だけで、それは `set_visuals_of` で入れる。

**結果テーブルの列の区切り線は、入力欄・ボタンの輪郭（3:1）より弱い `table_column_line_color` で描く。**
egui_table はこの線（列幅のつまみ）を `noninteractive.bg_stroke` で描き、ファイル別の見出し行の帯も縦に貫くため。
`results_view::show` が `table.show` を呼ぶ間だけ同じ Ui の色を差し替えて戻す（`ui.scope` で包むと
`TableState::id` が変わり、永続化された列幅が読まれなくなる）。ホバー中・ドラッグ中は egui_table が
`hovered` / `active` の線に替えるので、つまみはポインタを載せれば強く見える。下限は `MIN_COLUMN_LINE`（1.5:1。
設計値で WCAG の基準ではない）で、WCAG 1.4.11 の 3:1 は満たさない（ユーザー決定、2026-10-25）。
`table_column_line_is_softer_than_outlines_but_visible` が値を、`column_lines_use_the_table_line_color` が実際に
描かれた縦線の色を固定する。

UI の記号は、実行時に読み込む日本語フォントの候補（DP-UI-18）のどれを使っても、egui の既定フォントと合わせて字形のあるものに限る（無い字は □ で描かれる）。`theme.rs` のテスト `ui_symbols_have_glyphs` と `ui_symbols_have_glyphs_with_each_installed_font` が、本番コードの文字列リテラルから記号を集めて字形の有無を検査する。後者は、テストを実行する PC に無いフォントを飛ばす。

`theme.rs` の `#[cfg(test)]` テストが WCAG（Web Content Accessibility Guidelines）のコントラスト比基準を検証する（通常テキスト 4.5:1、
UI コンポーネント境界 3:1）。半透明色は `blend_over()` で背景と合成してから測る。
交互行の縞については、本文コントラストを稼ぐために縞を消す方向へ逃げないよう
`MIN_STRIPE` のガードテストを併置している。

**色を呼び出し側に直書きしないこと。** テストから見えなくなり、
「テストは緑だが実画面は不合格」という状態になる。

なお、テストが検証するのは `theme.rs` が返す**値**であって、呼び出し側がその値を
実際に使っているかは検証していない。`search_button_colors()` の文字色を
`RichText::color()` に渡す配線が将来外れても、テストは緑のままになる。
配線を変えるときは実画面で確認すること。

自前で複合的に描画するウィジェット（egui の `ProgressBar` など）は、文字が乗る
下地が 1 つとは限らない点にも注意（DP-UI-4）。

### IME 制御

- `AppState::ime.composing: bool` — IME変換中フラグ（Enter誤起動防止 / Tab抑制）
- `AppState::ime.committed_this_frame: bool` — 確定フレームのみ検索トリガー
- `OfficeGrepApp::ime_text_filter: ImeTextFilter` — 変換中に二重に届く `Text` を捨てるための状態（下記）。`AppState::ime` とは独立で、`raw_input_hook` だけが触る

**変換中に二重に届く `Text` の除去**: 変換を始めたキーの直後に次のキーをすばやく打つと、そのキーが IME の Preedit に入ると同時に `Event::Text` としても届くことがある（非力なノートPCの実機ログで確認。1 つの RawInput に `Ime(Preedit "ｑ")`・`Key(W down)`・`Text("w")` が並び、IME 側の Preedit はその後 `"くぇ"` になる）。egui-winit 0.37 は IME が処理したキーを `VK_PROCESSKEY`（winit の `NamedKey::Process`）で見分けて除くが、このキーには印が付かずすり抜ける。TextEdit は `Text` を受けると変換中の範囲を消してから挿入するので、表示が「wくぇｒｔｙ」のように崩れる。対策として `eframe::App::raw_input_hook` で `drop_text_during_ime_composition`（`app.rs`）を通し、変換中（空でない Preedit から、`Commit`・空の Preedit・`WindowFocused(false)` まで。非推奨で egui-winit 0.37 は発行しない `Disabled` も防御のため終了扱い）に届いた `Text` だけを取り除く。日本語 IME は変換中の文字キーをすべて受けるので、変換中の `Text` は二重入力とみなせる。`Ime`・`Key` などほかのイベントは消さず、順序も変えない。変換中フラグが残ると以後の英字入力がすべて捨てられるため、バッチの先頭で直前フレームのフォーカス（`ctx.memory().focused()`）が変換開始時と違えば解除する。`raw_input_hook` を使うのは、ウィジェットの描画順と関係なく、フレームごとに 1 回、届いたイベントの並びのまま判定でき、状態も `AppState` の外に置けるため（TextEdit が読むのは `InputState.events` なので、TextEdit より前に `ctx.input_mut` で消しても効きはする。下の Tab 抑制で `ctx.input_mut` が効かないのは、フォーカス処理が Key を `begin_pass` で先に読むから）。修正版で同じ競合が起きたとき、`Text("w")` が捨てられて `Commit("くぇｒｔｙ")` だけが残り、IME オフの英字入力は全部届くことを実機ログで確かめた（2026-12-14）。

**Tab抑制の仕組み**: TextEdit に `.lock_focus(ime.composing)` を設定。IME変換中は `EventFilter { tab: true }` が有効になり、egui の `Focus::begin_pass()` が Tab をフォーカス移動として処理しなくなる。`ctx.input_mut` による InputState 操作は RawInput に届かないため無効（2026-04-08 根本修正済み）。

**確定直後のフォーカス引き戻しと、クリックで離れたときの例外**: `handle_input_field_enter`（`app.rs`）は、確定と同じフレームに欄がフォーカスを失ったら `request_focus()` で引き戻す（lock_focus 漏れへのフォールバック）。ただし欄の外をクリックして離れたときは引き戻さない。クリック先で、フォーカスが外れるフレームが違う。
- **空白・ボタンなど（フォーカスを奪わない所）**: egui 0.36 の既定（`SurrenderFocusOn::Clicks`）では、押下ではなく**クリック成立（解放）のフレーム**で外れる。`lost_focus()` は失った**次のフレームまで**真のまま（`id_two_frames_ago` の窓）。そこで、`lost_focus()` が真のフレームに押下かクリックがあったらその欄の `Id` を `field_left_by_click_this_frame` に記録し、フレーム先頭で `field_left_by_click_last_frame` へ送って 2 フレーム分見る。記録は欄ごとで、「直近のクリックの有無」では判定しない。そうすると、欄の中や別の欄をクリックした次のフレームに Enter で失った `lost_focus()` を「マウスで離れた」と取り違え、確定と同時の Enter で検索が起動する。また、クリックで離れた欄は引き戻さないだけで、確定のフレームの Enter では検索しない。離れた欄も次のフレームまで `lost_focus()` が真なので、移った先の欄で確定と Enter が同時に届くと、離れた欄の側が検索を起動してしまうため。
- **別のテキスト欄**: TextEdit は押下のフレームでフォーカスを奪う（`text_cursor_state.rs` の `pointer_interaction`）。移った先が離れる欄より**先に描かれる**なら、離れる欄はそのフレームで `lost_focus()` が真になり、押下があったので上の記録に載る。移った先が `ime_text_field` なら、その `gained_focus()` も `ime.committed_this_frame` を false に戻す（`widgets.rs`）が、`text_field`（日付・サイズ・タイムアウト）は戻さないので、押下の記録が要る。
- **守っていない並び**: 移った先が離れる欄より**後に描かれ**、確定が押下の**次のフレーム**に届き、解放がそれより後になる場合。離れる欄は押下のフレームではまだフォーカスを持っていて `lost_focus()` が立たず、記録されない（解放が次のフレームに届けば、そこでクリックとして記録される）。次のフレームの確定で引き戻される（解放のフレームで移った先がフォーカスを取り直すので一時的と見込むが、未確認）。2026-10-13 より前の押下での判定でも同じだった。
- **守っていない並び（入力エラー）**: 欄を離れた**次のフレーム**に、移った先の欄で Enter が届いて入力エラーになる場合。離れた欄もまだ `lost_focus()` が真なので、Shift+Tab で前の欄へ移ったときや、後に描かれる欄を押したときは、離れた欄へフォーカスが戻る。1 フレーム差の操作でしか起きない。

Enter で呼んだ `start_search()` が `false`（入力の検証で止まった）を返した場合も、同じ `request_focus()` で Enter を押した欄へ戻す。エラーの原因が別の欄でも移さない。クリックで離れた欄は戻さない。`input_error` は一部の検証でしか立たないので、判定には戻り値を使う。

### ハイライト描画パイプライン

```
MatchResult.highlighted  (\x01 match \x02 形式)
  → 結果の行（ファイル別・一覧とも。match_cell）: build_row_highlight_job()
       → \r\n・\n・\r を空白 1 つに置き換える（行の高さは 1 行分なので、2 行目が下端で切れないように）
       → build_highlight_job() へ
  → 詳細ペインの抜粋（detail_pane.rs）: build_highlight_job() をそのまま使い、改行を残す
build_highlight_job()
       → テキストを分割（マーカー位置で）
       → 通常部分: デフォルトフォント色
       → マッチ部分: 背景色（黄系）を LayoutJob に追加
       → egui::Label::new(LayoutJob) で表示
```

---

## 注意事項・設計判断

各項目に `DP-<サブシステム>-<連番>` の ID を振る。他ドキュメントからは
`` `ARCHITECTURE.md` DP-SORT-2 `` の形で参照し、説明は再掲しない。連番はサブシステム内で
閉じるため、項目を追加しても他サブシステムの番号は動かない。**ID は再利用しない**
（項目を削除しても欠番のまま残す）。

約800字を超える項目には `**結論**` / `**壊れ方**` / `**トレードオフ**` / `**回帰テスト**` /
`**関連**` の要約行を先頭に置く。頭の語は固定し、変化は括弧内に逃がす
（`grep '\*\*壊れ方'` で全件拾えるようにするため）。**800字は必須となる下限であり、それ以下の項目に要約行を置いてもよい**（本文の逐語コピーにならないことが条件）。

### セッション・検索条件の永続化

#### DP-SESSION-1: **ドリルダウンの対象（`restrict_to_files`）は保存しない**

ドリルダウンはセッション保存の対象外。保存する `FormState`（`session.rs`）に `restrict_to_files` のフィールドが無い。フォルダパス変更時に自動クリアする。

#### DP-SESSION-2: **`background_mode` は廃止した**（欠番ではなく廃止の記録。ID は再利用しない）

かつての「バックグラウンドモード」は、自動のスレッド数を半分にし、検索スレッドの CPU 優先度を下げる設定だった。既定の経路（タイムアウトあり）ではパースするスレッドに優先度が引き継がれず、実質の効果はスレッド数の制限だけだった。チェックボックスと「並列スレッド数」が同じもの（使うコアの数）を 2 か所で操作することになるので、2026-12-16 に廃止した。`max_search_threads=0`（自動）は常に `max(1, 論理コア数/2)`（`searcher.rs::auto_thread_count`）。セッションには元々保存していないので、旧セッションの読み込みに影響はない。

CPU の優先度は下げない。タイムアウトは経過時間で測るので、パースを低い優先度で動かすと、ほかの処理がコアを使い切っている間に、読めるはずのファイルがタイムアウトでスキップされる（2026-11-06、未マージの実験コミットでの計測、16 論理コアの合成コーパス: 全コア使用中は 1000 ファイルの検索が 900 秒で終わらず、単独では 5 秒の PDF が 60 秒のタイムアウトになった）。優先度を下げる案を再検討するときは、タイムアウトの測り方を先に見直す。

#### DP-SESSION-3: **`show_advanced` は廃止した**（欠番ではなく廃止の記録。ID は再利用しない）

かつての `FormState::show_advanced` は「詳細設定」の `CollapsingHeader` の開閉状態で、セッション保存対象だった。
UI 再設計（2026-10）で、詳細設定をインラインで開閉する仕組みごと廃止してポップオーバーへ移した。
ポップオーバーの開閉は egui の `Popup` が持つ一時的な状態で、検索条件ではないので `FormState` にも `AppState` にも置かない。
`FormState` のコンテナレベルの `#[serde(default)]` が効いているので、`show_advanced` を含む旧形式のセッション JSON も
読み込める（未知のフィールドは無視される。回帰テスト: `tests/integration/session_migration.rs::test_session_with_removed_show_advanced_field_still_loads`）。

#### DP-SESSION-4: **正規表現 ON/OFF 時のフラグ自動制御**

正規表現 ON → `case_sensitive` / `distinguish_width` を両方 `true` に強制（NFKC 正規化がパターンを変換するのを防ぐ）。正規表現 OFF → 両方 `false` にリセット。この副作用は `app_logic::apply_regex_toggle(form)` に集約してあり、`.*` トグル（`input_panel::pattern_row`）が呼ぶ。`apply_session` でも同様の補正を実施（セッション読み込み後の不整合を防ぐ）。正規表現 ON のときは、この 2 つが `true` の状態を条件チップの「既定」とみなす（`chip_summary` / `reset_chip_groups`。正規表現を ON にしただけでオプションが「変更あり」にならないように）。

#### DP-SESSION-5: **セッション JSON は第三者が作ったものとして、大きさと長さを読み込み時に調べる。保存できたファイルは必ず読み込める**

**結論**: `load_session` はファイルの大きさと文字列の欄の長さを調べ、超えていれば失敗にして画面の条件を変えない。`to_session_json` が保存の前に同じ上限を調べるので、保存できたのに読み込めないファイルはできない。値の意味（UNC パス・正規表現・語数など）は読み込み時には調べず、検索を始めるときに調べる。上限の値は `docs/SECURITY.md` S-19。
**欄を足すとき**: `check_field_lengths` は `FormState` を `..` なしで分割代入しているので、足した欄を検査するかどうかの判断がコンパイルエラーで強制される。
**結果の保存**: `save_results` は条件 JSON を先に組み立て、失敗したら CSV も書かない（新しい CSV と前回の条件が組になって残らないようにするため）。
**検索の開始**: `start_search` は `check_pattern_limits`（S-19）と `check_filter_lengths`（S-7）で上限を調べ、超えていれば検索を始めず、前回の結果を残す。検索側でも、正規表現を作る前とフォルダを列挙する前に同じ関数で調べる（二重の防御）。
**トレードオフ**: 上限が無かった版で保存した、上限を超えるファイルは読み込めない（DP-SESSION-7 の例外）。

値を読み込み時に調べない理由と回避策は `docs/KNOWN_LIMITATIONS.md`「セッション JSON 読み込み時の値は検索実行時のガード・読み込み時点のクランプに依存する」参照（既知の設計判断）。

#### DP-SESSION-6: **検索オプション追加時の変更箇所（3箇所＋条件チップ）**

**結論**: `FormState` → `SearchCriteria` → `build_criteria()` の 3 箇所に加え、`chip_summary()` の分割代入（コンパイルエラーでチップの割当てを強制）とポップオーバーの欄を足す。新規フィールドに `#[serde(default)]` を個別付与しない。
**壊れ方**: フィールドレベルの `#[serde(default)]` を付けると、旧セッション読み込み時に `FormState::default()` ではなく型既定へ静かに化ける。
**回帰テスト**: `missing_fields_fall_back_to_container_default`
**関連**: DP-SESSION-7（足した項目は、保存した名前を固定するテストにも足す）

`src/session.rs` の `FormState` にフィールド追加 → `src/criteria.rs` の `SearchCriteria` にフィールド追加 → `src/app_logic.rs` の `build_criteria()` に1行追加。`to_session()` / `apply_session()` / `AppState` struct は変更不要。

加えて、条件チップに関わる 2 箇所がある。`app_logic::chip_summary()` は `FormState` を `..` なしで分割代入しているので、フィールドを足すとここがコンパイルエラーになり、どのチップ（種別・除外・オプション・詳細）に属するか、あるいはどれにも属さない（`folder_path` など）かの判断を強制される。属するチップが決まったら、そのチップのポップオーバー（`input_panel::*_popover`）に欄を足す。

`FormState` はコンテナレベルの `#[serde(default)]`（struct 全体に付与）が既に効いているため、新規フィールドに `#[serde(default)]` を個別付与する必要はない。むしろ付けてはいけない: フィールドレベルの `#[serde(default)]` はコンテナレベルの既定値を上書きし、欠損時のフォールバック先を `FormState::default()` の値ではなく**フィールド型自身の `Default`**（`String` なら `""`）に変える。新規フィールドの `FormState::default()` 側の初期値が型既定と異なる場合（例: 空文字列以外を既定にしたい文字列フィールド）、フィールドレベル属性を付けると旧セッションファイルの読み込み時に意図しない値へ静かに化ける（2026-09-13 コード監査クリーンアップのレビューで発覚、`missing_fields_fall_back_to_container_default` テストで固定）。

#### DP-SESSION-7: **公開した版で保存したセッション JSON は、以後の版でも読めるようにする**（大きさと長さの上限を超えるものを除く。DP-SESSION-5）

**結論**: 公開した版（v0.1.0 以降）にある `FormState` の項目は、名前を変えるなら `#[serde(alias = "旧名")]` を付けて旧名でも読めるようにし、型と、値の意味（単位など）は変えない。守るのは古いファイルを新しい版で開く向きだけで、逆向きは守らない。
**壊れ方**: 名前だけを変えると、旧名の項目は知らない項目として無視され、エラーなしでその条件だけが既定値に戻る。「結果を保存」で CSV と一緒に書き出した条件ファイルも同じ形式なので、過去の検索をやり直したつもりで、違う条件の検索になる。型を変えるか、`alias` で 2 つの名前を 1 つの項目に入れると、旧ファイルを丸ごと読めなくなる。
**回帰テスト**: `tests/integration/session_migration.rs::test_every_saved_field_is_still_read`（保存した名前と今の項目の対応を、全項目について固定する。`FormState` に項目を足すと、このテストにも足すまで落ちる。検出できないのは、値の意味の変更、値の範囲を狭める型の変更、公開後に 2 回以上改名した項目の途中の名前）
**関連**: DP-SESSION-6（項目の追加）

検索条件の項目を廃止すると、旧ファイルは読めるが、その条件は黙って無視される。DP-SESSION-3 で廃止した `show_advanced` は検索条件ではないので、この問題は無かった。検索条件を廃止するときは、読み込み時に知らせるかどうかを、そのときに決める。

### パーサー共通機構

#### DP-PARSER-1: **`parser_registry.rs`（OCP: 拡張に開き修正に閉じる／DIP 準拠）**

`FileSearcher` trait（`extensions()` + `format()` + `search_with_warnings()`。DP-PDF-4）と `all_parsers()` 静的配列、`dispatch_with_warnings()` / `dispatch()` 関数、`format_of(ext)` を定義。新形式追加時に既存コードを変更せず登録だけで拡張できる設計（OCP: 開放閉鎖の原則）を、`FileSearcher` trait を介した抽象への依存（DIP: 依存性逆転の原則）で実現している。`extensions()` が拡張子（ドットなし・小文字）の単一の真実源であり、`FileFormat` の分類は各パーサーの `format()` から `format_of()` が導出する。`searcher.rs::search_file()` は `dispatch_with_warnings()`（`file_not_contains` の第 2 パスは `dispatch()`）を呼ぶだけで、拡張子ごとの分岐を持たない。`file_format.rs` は `FileFormat` enum の定義のみを持つ葉モジュール（他モジュールへの依存なし）。**既存フォーマットへの拡張子追加**は該当パーサーの `extensions()` を1行変更するだけで完結する（`file_format.rs` / `searcher.rs` とも修正不要）。**新規フォーマット追加**時のみ、新パーサー実装（`extensions()` / `format()` / `search_with_warnings()`）+ `file_format.rs` の `FileFormat` enum に variant 追加 + `all_parsers()` 配列への登録が必要。

#### DP-PARSER-2: **`FileSearchError` enum** (`src/searcher.rs`)

`search_file` / `search_file_with_timeout` の失敗型。`Binary(String)` → `SearchMsg::NotTarget`、`Skipped(String)` → `SearchMsg::Skipped` にルーティングされる。`From<String>` を実装しフォーマット別パーサーの `?` 演算子が自動変換。`parser_registry::dispatch()` が返す型でもある。

#### DP-PARSER-3: **`ItemType` enum** (`src/result.rs`)

`MatchResult::item_type` の型。30 variant を定義し `as_str()` で日本語文字列を返す。`#[derive(Clone, PartialEq, Eq)]` により `==` 比較とクローンが可能。`Default` は未実装（意味のあるデフォルト値がないため）。

#### DP-PARSER-4: **`file_name` は searcher.rs で上書き**

各パーサーは `file_name` に一時的に basename を入れるが、`search_file()` 最後でルートからの相対パスに差し替える。

相対パスは `searcher::relative_display_path` が作る（結果の `file_name`・スキップ／対象外の通知・走査エラーで共通）。検索ルート自体を指すと空になるので、通知では `notice_path` が絶対パスに替える。区切りは Windows の `\`（Windows 専用ツールで、検索フォルダ欄やエクスプローラーの表記と揃えるため。2026-10 に `/` から変更）。例: `subdir1\subdir2\報告書.xlsx`。ZIP 内のパス（`zip_util.rs`）は仕様どおり `/` のままで、別物。`\`（0x5C）は数字より大きいので、フォルダ順の並べ替えでは `a\b` が `a1` より後ろに来る（`/` だった頃は前。DP-SORT-1 の連鎖は文字列比較のまま）。

#### DP-PARSER-5: **ドリルダウン時はフォルダを走査しない**（リンクへの差し替えは調べる: DP-PARSER-17）

`restrict_to_files` が空でない場合はリストをそのまま使う。「対象外」スキップ通知が発生しない。

#### DP-PARSER-6: **COM（.doc/.ppt）は逐次処理**

`seq_files` に分離して rayon の外でループする。現状スタブだが、COM 実装時もこのフローを維持する。

#### DP-PARSER-7: **マッチマーカーに制御文字を使用**

`\x01...\x02` でマッチ箇所を囲む。データ中の `【】` との衝突を避けるため。

**データ中の生の `\x01`/`\x02`**: 抽出したテキスト自体に生の `\x01`/`\x02` があると（XML に生で書かれた制御文字、テキストファイルなど）、偽のマーカーとして表示され、CSV では `【】` になる。そこで、2 か所で U+FFFD に置き換える。(1) 印を付ける `matcher::highlight_match_from`・`mark_all_matches` の入口（`matcher::escape_marker_chars`）。(2) 結果を UI へ送る `searcher::search_file` の出口で、マーカーを持たない `sheet_or_section`・`location`・`full_value`（`escape_marker_chars_in_result`）。`highlighted` は出口の時点で本物のマーカーを含み、生の文字と区別できないので、(1) で印の前に処理する。取り除かずに置き換えるのは、1 文字を 1 文字にすれば char インデックス（`HighlightedMatch` の `start`/`end`）がそのまま使えるため。`file_path`・`file_name` はファイルシステム由来なので対象外。XML の参照経由（`&#1;`）は、文字に戻さない（DP-XML-10）。挙動の変化: 印付けは置き換え後のテキストを見るので、正規表現 `\x01` は生の制御文字にヒットせず、`\u{FFFD}`（`�`）が生の `\x01`/`\x02` の位置にヒットする。ファイル単位の判定（`compute_matched_terms` など）は置き換え前のテキストを見るので、こうしたパターンのときだけ、両者が見る文字列が食い違う（実害は小さいと見ている）。

#### DP-PARSER-8: **ハイライトのマッチ部分には表示上限がある**（`matcher.rs::MATCH_DISPLAY_MAX_CHARS`、120文字）

`MATCH_CONTEXT_CHARS` はマッチの**前後**しか制限しないため、マッチ部分自体が長大になるケース（PDF の fuzzy パターンは `\s*` が空行をまたいで数行先まで飲み込みうる）で該当箇所列の表示が破綻する。超過時は `elide_middle()` が中央を省略し両端を残す（何にマッチしたか分かるようにするため）。全パーサー共通。`full_value` は省略しない（CSV 出力の完全性を優先）。

#### DP-PARSER-9: **コメントの作成者（author）は意図的に非対応**

`word/docx.rs::extract_comments()` は `Vec<String>`（本文のみ）を、`excel/xlsx_xml.rs::parse_comments_xml()` は `Vec<(cell_ref, text)>` を返す。理由: (1) Office 側のユーザー名設定に依存し信頼できない値のため表示すると誤誘導になる、(2) マッチングは `full_value`（本文）のみに対して行われ `location` 列は照合対象外のため、作成者表示は検索用途を満たさない装飾でしかない、(3) `location` 列は「どこ」を表す列（xlsx なら `A1`、docx なら段落番号）であり、作成者名を混ぜると列の意味が不均質になり並べ替え・絞り込みが効かなくなる。xlsx 側は `<authors>` 解析の状態機械（`in_authors` / `author_map` 等）ごと削除済み。docx 側は `location` がコメントの通し番号（`extract_comments` が返す順の 1 始まり。本文が空のコメントは数えないので `w:id` とは一致しない）になる。

#### DP-PARSER-10: **OOXML のドキュメントプロパティ読み出しは `zip_util::read_doc_props()` に集約**

**結論**: core / custom / app のプロパティの読み出しは `read_doc_props()`（パーサーは作成済みの索引を渡す `read_package_doc_props()`）に集約し、xlsx / docx / pptx は「返ってきた (フィールド名, 値) を検索するだけ」にする。
**壊れ方**: 3パーサーが同じ 3 パートを個別に `read_zip_entry` + `parse_*_props` していたため、対象プロパティを1つ増やす修正が3ファイル同時修正になり、片方だけ直す取りこぼしが起きやすかった。

`read_doc_props()` は `MatchResult` を作らず `(フィールド名, 値)` の `Vec` を返す。マッチング側（`highlight_match` / `ItemType`）を持ち込まないのは、`zip_util.rs` が `matcher.rs` / `result.rs` に依存すると上の依存グラフに無い辺が増えるため。3パートはいずれも省略可能で、パートは `_rels/.rels` の種類で探し、無ければ `docProps/` の固定の名前を読む（DP-PARSER-18）。存在するものだけを **core → custom → app の順**に連結する（並び順を固定しないと検索結果の行順がファイルごとにぶれる）。`core.xml` と `app.xml` は「決まった要素のテキストをそのまま拾う」点が同一なので、タグ名→表示ラベルの対応表を受け取る `parse_labeled_props()` を共有する。`custom.xml` は `name` 属性がキーになる別構造のため `parse_custom_props()` が独立した実装を持つ。

#### DP-PARSER-11: **ZIP エントリの読み出しは `zip_util` に集約し、「不在」と「読み取り失敗」は `read_zip_entry_result()` で区別する**

**結論**: パーサーが `by_name` / `by_index` で ZIP エントリを直接開くことはしない（`src/` でこれらを呼ぶのは `zip_util.rs` 自身だけ）。名前から項目を探すときも `by_name` は使わず、`Archive` の索引を使う（DP-PARSER-23）。以下は `zip` クレート経由で読む OOXML / ODF についての話で、`.xls` は calamine の BIFF リーダーが扱う別コンテナ（ZIP ではない）ため対象外。失敗を警告にして続行する側は `PartFailures::read()`（DP-PARSER-16）、「不在なら空で続行・失敗なら中断」を分けたい側は `read_zip_entry_result()`（`Ok(None)` / `Ok(Some)` / `Err`）を使う。S-2 の上限判定は両者の下にある1つの実装だけが持つ。
**壊れ方**: `xlsx.rs` は `xl/sharedStrings.xml` だけ `by_name` で直読みしていた。`read_zip_entry()` が `Option<String>` しか返さず「不在」と「読み取り失敗」を区別できなかったためで、使い分けの必要そのものは正当だった。しかし直読みに伴って S-2 の防御も自前で持つことになり、`e.size()`（ヘッダー宣言値）の検査だけで実読み取り量の制限が落ちていた。宣言値は攻撃者が自由に書ける数値で、実際の deflate ストリーム長とは独立している。当時（zip 8.6）の `zip` クレートの deflate 経路は展開後サイズを一切バウンドしなかった。`compression.rs` の `Decompressor::new()` は deflate 分岐で `flate2::bufread::DeflateDecoder` を上限なしで生成し、`uncompressed_size` 引数には `allow(unused)` が付いている。`Crc32Reader` もバイト数を数えず、CRC 検証は全量を展開し終えた EOF 後にしか走らなかった。そのため、サイズを偽った 1 エントリで 50MB 上限を無制限に踏み越えられた。**zip 9 では `ZipArchive` 経由の読み取りが宣言値で打ち切られ（宣言値より大きく展開されるとライブラリが Err を返す）、2 段目は今の経路では到達しない多重防御になった**（2026-10-21、zip 9.0.4 のソースで確認。2 段目を発火させるテストはなく、`s2_forged_*` の 2 件はライブラリ側の Err でも合格する）。S-6（ファイルサイズ上限）は OS メタデータで判定するので、deflate の圧縮率上限 1032:1 を使えば 4MB のファイルが 4GB に展開され、この防御も素通りする。
**トレードオフ**: 上限超過を「黙って切り詰めて成功扱い」にせず `Err` にした。切り詰めた結果を正常な結果として流すと検索ヒットが静かに漏れる ── これは `xlsx.rs` が直読みしてまで避けようとしていたものそのもの。正常な ZIP では到達しない経路なので well-formed なファイルの挙動は変わらない。実読み取りは `take(50MB + 1)`。ちょうど `50MB` にすると「上限ちょうどの正当なエントリ」と「切り詰められた巨大エントリ」が区別できない。
**回帰テスト**: `tests/integration/security.rs` の `s2_*`。上限判定そのものは `read_zip_entry_result_with_limit()` に 64 バイトを渡す高速テスト（常時実行）で、xlsx 経路が実際にその防御を通っているかは実寸 50MB のフィクスチャを `search_xlsx_file` に通すテストで見る（常時実行する。`#[ignore]` にしない理由は `docs/TESTING.md` の S-2）。上限を超えたパートの通知のテストは DP-PARSER-16。

#### DP-PARSER-12: **`BINARY_EXTS` は「開かずに済ませる」ための表で、正しさは中身の NUL 判定が担う**（`searcher.rs::BINARY_EXTS` / `searcher.rs::enumerate_target_files` のサイズ判定 / `parser_registry.rs::head_looks_binary` / `binary_or_text_fallback`）

**結論**: `BINARY_EXTS` に載せるのは、同じ拡張子を使う有名なテキスト形式が存在しないものだけ。`obj`（Wavefront OBJ）・`pdb`（Protein Data Bank）・`lib`（SPICE/KiCad ライブラリ）・`db`・`class`（独自形式の日本語テキストとしての利用例がある）は載せず、未知拡張子として中身で判定する。中身の判定は「先頭 512 バイトに NUL があればバイナリ」だが、先頭が UTF-16 BOM（`FF FE` / `FE FF`）のときは NUL 判定を飛ばして `text::decode_bytes()` に渡す。
**理由**: 未知拡張子には NUL 判定という安全網があるため、表から外しても本物のバイナリは除外される（理由の表示が「バイナリ形式（拡張子）」から「バイナリファイル（テキスト検索対象外）」に変わるだけ）。逆に表に載っているテキストには安全網がなく、取りこぼしを利用者が知る手段がない。誤りのコストが非対称なので、迷う拡張子は載せない側に倒す。MSVC の `.pdb`・`.lib` は実ファイルで最初の NUL がそれぞれオフセット 29・68（0 始まり。2026-09-28 `target/` 内で確認）、Java class は `CA FE BA BE 00`、SQLite は `SQLite format 3\0` で、いずれも 512 バイト以内に NUL がある。UTF-16 は ASCII 文字が必ず `xx 00` になるので、BOM の例外がないと `decode_bytes()` が対応しているのに手前で落ちていた（regedit の `.reg` 等）。
サイズ上限（S-6）は中身の判定より先に走るため、そのままだと上限を超えた未知拡張子のバイナリ（50MB を超えるデバッグビルドの `.pdb` 等）は中身を見ずに「スキップ（サイズ超過）」になり、スキップ一覧とその CSV を埋めてしまう。そこでサイズ判定で上限を超えた未知拡張子のファイルに限り `head_looks_binary()` で先頭 512 バイトを読み、バイナリなら対象外（`BINARY_CONTENT_REASON`）として通知する。テキストなら従来どおりサイズ超過でスキップ。
**トレードオフ**: 表から外した拡張子はファイルを開いて 512 バイト読むぶん遅くなる（ビルドフォルダの `.obj`/`.pdb` など）。S-6 の「本体は読まない」は、上限超過の未知拡張子ファイルについて先頭 512 バイトの読み込みだけ緩む（S-13 と同じ上限つきの読み込みで、メモリ量は増えない）。BOM のない UTF-16 は引き続きバイナリ扱い（`docs/KNOWN_LIMITATIONS.md`）。UTF-32LE BOM（`FF FE 00 00`）は先頭が UTF-16LE BOM と同じだが、`decode_bytes()` が UTF-16LE として化けさせるため例外から外し、バイナリ扱いにする。
**回帰テスト**: `tests/integration/search_conditions.rs` の `test_ambiguous_ext_with_text_content_is_searched` / `test_ambiguous_ext_with_binary_content_is_not_target_by_content` / `test_utf16_with_bom_unknown_ext_is_searched` / `test_utf16_without_bom_and_utf32le_bom_are_not_target` / `test_oversized_unknown_ext_binary_is_not_target_not_skipped` / `test_oversized_known_format_is_skipped_not_binary`（例外が未知拡張子に限られること）。

#### DP-PARSER-13: **フォルダ走査で拾えなかったものは必ず通知する**（`searcher.rs::enumerate_target_files` / `walk_error_msg`）

走査エラー（アクセス拒否のサブフォルダ・存在しないルート等）は `Skipped`（理由「フォルダを読み取れません（OS のエラー文）」）として通知する。以前は `filter_map(|e| e.ok())` で捨てていたため、読めなかったフォルダが「該当なし」と区別できなかった（DP-PARSER-11 と同じ「無言の取りこぼしを作らない」原則）。
シンボリックリンク・ジャンクションは追跡しない。リンク先が `\\server\share` だと S-9（UNC 拒否）を迂回して SMB 認証が走るため。ツリー内を指すリンクによる重複ヒットも防げる。追跡しないリンクは `NotTarget`（理由「リンク（シンボリックリンク・ジャンクションは追跡しない）」）として通知する。ジャンクションの `file_type` は dir ではなく symlink なので、フォルダ除外パターンはリンクにも名前で適用する（除外したリンクで対象外一覧を埋めないため）。検索ルート自体がリンクの場合は、行き先がローカルのフォルダなら中を検索し、対象外には載せない（ネットワーク上なら検索を始めない: DP-PARSER-17）。
`~$` で始まるファイル（Office の一時ファイル）は、種別の設定に関わらず読まずに `NotTarget` として通知する。拡張子の判定より先に調べる。`~$` で始まるフォルダは走査する。
**回帰テスト**: `tests/integration/search_conditions.rs` の `test_unreadable_folder_is_reported_as_skipped` / `test_junction_is_not_followed_and_reported_as_not_target` / `test_excluded_junction_is_not_reported`（ジャンクションは管理者権限なしで作れるため、こちらで検証する）。走査エラーのテストは「存在しないルート」で代用しており、サブフォルダのエラーを相対パスで表示する分岐は未テスト（アクセス拒否フォルダを移植性のある形で作れないため）。

#### DP-PARSER-14: **表計算の数値セルは格納値で、日付・時刻の書式のセルは日付の書き方で照合する**（`excel/date_text.rs` / `excel/xlsx_xml.rs::parse_date_xf_indices`・`is_date_format_code`・`parse_date1904`・`parse_sheet_cells_with_dates` / `excel/xls.rs::cell_search_texts`）

**結論**: 数値セルは、xlsx は `<v>` の格納値、xls は calamine の値を `f64`/`i64` の `Display`（最短の往復表記。`1001.0` は `"1001"`）で文字列化して照合する。日付・時刻の表示形式を持つ数値セルだけは、シリアル値の代わりに `date_text::date_texts` の候補（`2026/4/1`・`2026/04/01`・`2026年4月1日`。時刻があれば ` 9:00`（ゼロ埋めの候補は ` 09:00`）を付け、整数部が 0 の値は時刻だけの `9:00`・`09:00`。秒は 0 でなければ付ける。負の値・非有限の値・9999/12/31 より後は日付にせず格納値で照合する）を先頭から照合し、最初にヒットした候補を全文にする。シリアル値ではヒットしない（候補の書き方とシリアル値を外すことはユーザー決定 2026-10-13）。xlsx と xls は同じ関数で候補を作るので、同じ日付セルは形式によらず同じ書き方でヒットする。`1,000` や `10%`、和暦などのその他の表示形式は反映しない（書式エンジンの再実装に近いため 2026-09-28 に見送った判断を維持）。
**日付の判定**: xlsx は styles.xml の `cellXfs` の `numFmtId` から決める（`parse_date_xf_indices`。取り消し線の集合と違い、オプションに関係なく常に読む）。`numFmt` 要素を書かずに番号だけで参照できる組み込み書式は ISO/IEC 29500-1 の numFmt の一覧（Microsoft Learn の `DocumentFormat.OpenXml.Spreadsheet.NumberingFormat` の Remarks に転載）に基づき、全言語共通の 14〜22・45・47 と、ja-JP / zh-TW / zh-CN / ko-KR の一覧で日付・時刻になっている 27〜36・50〜58 を日付とする。46 `[h]:mm:ss` は経過時間なので日付にしない。`numFmt` で書式文字列が明示された番号は明示を優先する（ハンガリー語の通貨書式を 34 で明示したファイルが external_corpus にある）。明示として読むのは `numFmts` の中の `numFmt` だけで、`dxfs`（条件付き書式の差分書式）の `numFmt` は番号の意味を変えない。書式文字列の判定（`is_date_format_code`）は、最初の区画に `y m d h s` があれば日付で、引用符・`\`・`_`・`*` の次の文字・`[…]` の中は除き、`[h]` などの経過時間は日付にしない。セルの `s` 省略時は xf 0。1904 年基準は `workbookPr/@date1904`（`1`/`true`）。xls は calamine が書式から判定した `Data::DateTime` のうち `is_datetime()` のものを日付にする（経過時間 `is_duration()` は格納値のまま）。
xlsx の `t="n"` と `t` 省略は ECMA-376 `ST_CellType` の既定値により同じ意味なので同じ扱いにする。以前は `t` 省略だけを照合し、`t="n"` を明示する生成ツールのファイルや xls では数値セルが照合されなかった。真偽値（`b`）・エラー（`e`）・ISO 日付（`d`）は照合しない（`d` を日付の書き方にするのは今回の範囲外）。
ods は `<text:p>` の表示文字列を読むため、この項目の対象外（表示値で照合される）。
**トレードオフ**: 日付・日時・時刻の区別は書式ではなく値で決める（整数部 0 なら時刻だけ、小数部 0 なら日付だけ）。そのため、日付だけの書式のセルに時刻を含む値が入っていると、画面に出ない時刻も候補に付く（`2026/4/1` は部分一致するので日付の検索には影響しない）。逆に `yyyy"年"m"月"` のように日を出さない書式でも `2026/4/1` でヒットする。
**未検証の限界**: (1) `f64` の `Display` は指数表記を使わない（`1e20` は `"100000000000000000000"`）。Excel が `<v>` に `1E+20` のような指数表記を書く場合、極端に大きい・小さい値だけ xlsx と xls でヒットが食い違う可能性がある（Excel の実出力は未確認）。(2) xls の 27〜36・50〜58 は、FORMAT レコードに書式文字列がなければ calamine が組み込み書式として日付と判定する（`builtin_format_by_code`。0.41 のソースで確認）。この番号だけで参照した .xls の実ファイルでは未確認。(3) 実ファイルで確認したのは、日本語版 Excel が `numFmt` を書かずに 31 で参照した xlsx（GIF fixture）だけ。明示の `numFmt` が組み込みより優先されることは合成 fixture でのみ確認（external_corpus の該当ファイルは 34 を使うセルが無い）。(4) 日付への変換は calamine の `ExcelDateTime::as_datetime` に揃えるので、その癖も引き継ぐ。シリアル値 60（Excel が架空の 1900/2/29 と表示する値）は 1900/2/28 になり、59 と同じ書き方になる。秒はミリ秒に丸めたあと切り捨てる（Excel の表示の丸めと一致するかは未確認）。1904 年基準のブックでも整数部が 0 の値は時刻だけにする（Excel の日付書式なら 1904/1/1 が付く）。(5) xls の `search_xls_file` が `has_1904_epoch()` を候補の作成に渡す 1 行は、1904 年基準の .xls fixture が無いためテストで守っていない（候補を作る関数の 1904 年基準は単体テストで確認）。(6) calamine 0.41 は、日付の記号が `aaa`/`aaaa`（曜日）・`bb`（仏暦）・`e`（和暦の年）・`g`（元号）だけの書式も日付と判定するが、xlsx の `is_date_format_code` は `y` `m` `d` `h` `s` だけを見る。こうした書式のセルは、xls では日付の書き方で、xlsx では格納値で照合される（ソースで確認。該当する実ファイルは未確認）。
**回帰テスト**: `excel::date_text::tests`（7 本）、`excel::xlsx_xml::tests` の `date_and_time_format_codes_are_dates` / `number_text_and_elapsed_time_format_codes_are_not_dates` / `date_xf_indices_follow_implied_and_explicit_number_formats` / `date_xf_indices_ignore_number_formats_of_conditional_formatting` / `date1904_is_read_from_workbook_pr` / `number_cell_without_a_style_uses_xf_0_for_the_date_check` / `explicit_numeric_type_is_searched_like_omitted_type`、`excel::xls::tests::numeric_cells_use_stored_value_and_date_cells_use_date_texts_like_xlsx` / `date_cells_of_a_1904_workbook_use_the_1904_epoch`、`tests/integration/extraction_coverage.rs` の `xlsx_date_cells_*`（2 本）、実ファイルの `gif_realworld::gif_xlsx_japanese_builtin_date_format_is_searched_as_a_date`（ignored）。

#### DP-PARSER-15: **抜粋の範囲は最初の一致で決め、その中にある一致すべてに印を付ける**（`matcher.rs::highlight_match_from`）

**結論**: 抜粋（`highlighted`）の範囲は、従来どおり最初の一致の前後 `MATCH_CONTEXT_CHARS` 文字で決める。その範囲に収まる 2 つ目以降の一致にも `\x01…\x02` を付ける。`;` 区切りの複数語（結合した 1 本の正規表現。DP-SEARCH-1）も、同じ語の繰り返しも対象になる。範囲の端にかかる一致・範囲の外の一致・0 幅の一致には付けない（抜粋の長さを変えないため）。範囲は正規化後の文字で数えるが、元テキストでも最初の一致の前後それぞれ 4 倍（160 文字）までに切る。結合文字の長い連続は正規化の 1 つのまとまりになり、範囲の端をまとまりの端まで広げると、抜粋が全文に近い長さになるため（一覧は行ごとに毎フレーム描くので、画面が固まる）。4 倍は、ハングルの字母（3 文字が 1 文字になる）を切らない値。各印の中身は DP-PARSER-8 の上限で個別に省略する。`start` / `end` は最初の一致のままで、PDF の行番号の逆算（DP-PDF-1）は変わらない。
**壊れ方**: 2 つ目以降の一致は、正規化後のテキスト全体に `Regex::find_at` を位置をずらして当てて探す。残りの部分文字列を切り出して `find` すると、`\b` や `^` が切り出し位置を先頭とみなして誤判定する。位置は `matcher::Locator` で元テキストに戻す（DP-SEARCH-1「位置の戻し方」）。戻さないと、半角カナの濁点のように正規化で文字数が変わるテキストで、印が別の文字にずれる。
**トレードオフ**: 1 ページを 1 本の文字列として照合する PDF（DP-PDF-1）では、ある結果の抜粋に、別の行として別の結果になっている一致の印も入りうる。全文（詳細ペイン）の印は範囲で切らずに全部付ける別の関数（`mark_all_matches`。DP-UI-7）。2 つ目以降の一致を探す `find_at` は、範囲の中に一致が無いと範囲の端を越えてテキストの末尾まで走査する。テキストを範囲の端で切って探すと末尾の `\b` / `$` の判定が変わるので、正しさを優先した。1 回の呼び出しは元々正規化などでテキスト長に比例するため計算量の次数は変わらないが、PDF のページ単位の照合では一致ごとに 1 回ぶんの走査が増える（未計測）。正規化のまとまり（`㍻` → `平成`、`à` + U+0301。DP-SEARCH-1「正規化の単位」）の途中で一致が終わると、印はまとまりの終わりまで広げる（`matcher::Locator::end`）。2026-10-20 より前は終端がまとまりの先頭に戻り、印が空（`\x01\x02`）や短くなっていた。前の印がまとまりの終わりまで広がった結果、同じまとまりの中の 2 つ目以降の一致がその印に含まれる場合は、印を付けない（回帰テスト: `matcher::property_tests::highlighted_mark_alone_matches_the_term`、`matcher::tests::highlight_match_extends_the_mark_to_the_end_of_a_normalization_cluster` / `mark_all_matches_extends_marks_to_the_end_of_a_normalization_cluster` / `matches_inside_an_already_marked_cluster_get_no_extra_mark`）。
**回帰テスト**: `matcher::tests` の `highlight_match_marks_every_match_inside_the_excerpt` / `highlight_match_keeps_the_leading_ellipsis_with_several_marks` / `highlight_match_elides_a_long_later_match_on_its_own` / `highlight_match_does_not_mark_matches_outside_or_across_the_excerpt_end` / `highlight_match_marks_each_keyword_of_a_combined_pattern` / `highlight_match_marks_later_matches_with_original_width_characters` / `highlight_match_maps_later_matches_back_when_normalization_shortens_the_text` / `highlight_match_does_not_mark_zero_width_matches_after_the_first` / `excerpt_is_bounded_when_combining_marks_form_a_long_cluster` / `later_match_extending_past_the_original_text_limit_is_not_marked` / `excerpt_context_of_decomposed_hangul_is_not_cut`。

#### DP-PARSER-16: **読めなかったパートは警告としてスキップ一覧に載せ、読めた部分の検索は続ける**（`zip_util.rs::PartFailures`）

**結論**: OOXML / ODF のパートは `PartFailures::read()` で読む。読み取りに失敗したパート（S-2 の上限超過、不正な UTF-8 など）は記録し、そのパートだけを飛ばして検索を続け、最後に `into_warnings()` で警告にする。警告はファイルにつき 1 件で、同じパートは 1 回だけ、先頭 5 パートと残りの件数を示す。保持する理由は 100 件までで、超えた分は保持しない（参照を大量に持つファイルで、理由の文字列が際限なく増えないようにするため）。超えた分は重複を除けないので「ほか 96 件以上」と表示する（保持した残りの 95 件に、確かな 1 件を足した数）。理由の文は中ほどを省いて長さを抑える（S-20）。パート名やシート名の後に失敗の内容が続くので、末尾も残す。キーも同じ長さに切り、別のパートが 1 件にまとまらないように元の名前のハッシュ値を付ける。経路は DP-PDF-4 の警告と同じで、ヒットの有無にかかわらず出る。XML が途中で壊れていたパートも、同じ経路で通知する（DP-XML-9）。
**例外**: 失敗するとファイル全体の結果を信用できないパートは `read_zip_entry_result()` で読み、ファイル全体を `Err` にする。xlsx の共有文字列・スタイル・本体（通常は `xl/sharedStrings.xml`・`xl/styles.xml`・`xl/workbook.xml`。探し方は DP-PARSER-18）と本体の rels、ODF の `content.xml` が該当する。`xl/styles.xml` が欠けると全セルの日付と取り消し線の判定が効かず、通し番号での誤ヒット、日付での取りこぼし、除外したはずのセルのヒットが出る。ODF の `styles.xml` は用途で分かれる。`skip_strikethrough` のときは同じ理由で `Err`、それ以外は失うのが ODP のマスターの内容だけなので警告にする（odt / ods では内容を失わなくても警告が出る。壊れたファイルでだけ起きるので許容した。ここでの「警告」は、パートを読めなかったとき（S-2 の上限超過・不正な UTF-8）の話。XML が途中で切れていた場合の通知は DP-XML-9 で、odt / ods は `skip_strikethrough` でなければ `styles.xml` を解析しないので、切れていても通知しない）。
**壊れ方**: 以前は `read_zip_entry()` が失敗を `None` に潰し、シート・本文・スライドなどを通知なしで読み飛ばしていた。上限超のシートを含む xlsx は、ヒットする語があっても「ヒット 0 件・スキップ 0 件」で完了した（実測: 52MB のシート、ファイルは約 7MB、8ms。宣言サイズの検査で展開前に弾くので速い）。`xl/workbook.xml` と ODF の `content.xml` は通知されたが、上限超過でも理由が「見つかりません」になっていた。
**トレードオフ**: ファイル全体を `Err` にすれば変更は小さいが、大きなシートが 1 枚あるだけで他のシートのヒットも失う。PDF の読めないページ（DP-PDF-4）と同じく、読めた部分の結果を残して理由を出す方を選んだ。そのため、結果とスキップ一覧の両方に同じファイルが出ることがある。
**不在と失敗の区別**: `read_zip_entry_result()` が `Ok(None)` にするのは、その名前の項目が目次に無いときだけで（DP-PARSER-23）、ローカルヘッダーの破損などは `Err` にする。`zip_names()` はエントリを開かず中央ディレクトリから列挙する。開いて列挙すると、壊れたエントリが読みに行く前に一覧から消えるため。
**誤警告の防止**: rels の Target は部分一致で判定しているので、`flowchart.png` や `chart_logo.png` のような画像も読みに行き、以前は黙って `None` になっていた。警告を出すと正常なファイルが載るので、chart・drawing・comment の名前による判定は `.xml` で終わる Target に絞った（種類が一致する参照は拡張子を問わない）。`vmlDrawing*.vml` も読まなくなる（抽出するのは DrawingML の要素なので、検索結果は変わらない見込み。実ファイルでは未確認）。
**シートへの参照**: シートのパスは `normalize_zip_path()` で正規化し、DP-PARSER-18 の方法でエントリを探す。以前は `xl/` を前置していたので、絶対パスの Target（`/xl/worksheets/sheet1.xml`。openpyxl 3.1.5 が書く形式。`worksheet.py` の `_path`）が `xl/xl/worksheets/sheet1.xml` になり、全シートが無通知で検索されなかった。シートの中身に辿り着けない場合（r:id が rels に無い、Target が `xl/` の外か External、パスが長すぎる、指すパートが ZIP に無い）は `PartFailures::record()` で通知する。外部コーパスの 13 ファイルでは警告は出なかった。
**再発防止**: `read_zip_entry()` は削除した。失敗を潰す読み取り関数が無いので、新しいパーサーでも `PartFailures` か `Result` を扱うことになる。`read_doc_props()` も `PartFailures` を受け取る。
**回帰テスト**: `tests/integration/security.rs` の `s2_oversized_*` ほか。宣言サイズだけを上限超にした手組みの ZIP を `start_search` に通し、本物の `MAX_ENTRY_BYTES` で、パーサーからスキップ一覧までを見る（`s2_real_oversized_sheet_is_reported` だけは偽装なしの実寸）。全パートの呼び出し箇所をテストで見てはおらず、`read_zip_entry()` が無いことで守っている。
**残る限界**: (1) UTF-16 の XML パートは読めず「不正な UTF-8」と表示される（中身が不正なわけではないが、検索できていないのは事実）。(2) pptx のノートの rels を読めないと、ファイル名の番号でスライドを推定するので（DP-PARSER-18）、`exclude_hidden` のときに非表示スライドのノートがヒットすることがある（警告は出る）。(3) 名前の部分一致だけで拾う参照は、パスが長すぎる場合を除き、読めなくても通知しない（DP-PARSER-18）。

#### DP-PARSER-17: **フォルダは、名前とリンクを調べてから開く**（`searcher.rs::walk_folder` / `rejected_name_reason` / `has_link_below`、`folder_check.rs::leads_to_network`）

**結論**: 走査は `std::fs::read_dir` の自前のループで行い、フォルダ除外・名前・リンクの検査を通ったフォルダだけを開く。`walkdir` は使わない。
**壊れ方**: Windows はパスの末尾の `.` を無視するので、フォルダ `link.` を開くと、隣のリンク `link` の行き先が開かれる。行き先が UNC なら、開いた時点で SMB 認証が走る（S-9 の迂回）。`walkdir` 2.5.1 は `filter_entry` の判定より先にフォルダを開くので、除外しても接続は防げない。また、`x` と `x.` を各階層に置くと、走査の量が階層ごとに倍になる。
**扱わない名前**: 末尾が `.` か空白の名前と、Windows の予約名（`NUL`・`COM3`・`AUX.txt` など）は `NotTarget` にする。Windows 11 では、`NUL` 以外の予約名は普通のファイルとして読めた（2026-12-26 実測）が、デバイスとして開く版で読み取りが止まるのを避けるため、まとめて外す。
**検索フォルダ**: `start_search` が `std::path::absolute` で正規化し、`leads_to_network` で途中の要素も含めてリンクの行き先を 1 段ずつ調べる。行き先を開く API（`metadata`・`canonicalize` など）はそれだけで接続になるので、`symlink_metadata` と `read_link` だけを使う。名前が読み替えられないように、`\\?\` を付けて調べる。行き先がローカルだと確かめられたリンクだけを検索できる。
**確かめられずに断る検索フォルダ**: (1) 正規化しても、末尾が `.` か空白の名前が途中に残るもの。(2) `\` で始まりドライブのない行き先のリンク。`\Device\Mup\...` のような、ネットワークに届く NT のパスと区別できない。(3) ほかのリンクをたどった先にある、`..` を含む相対リンク。Windows は、たどる前のパスから `..` を数える。(4) `..` を含む絶対パスの行き先と、`C:dir` のようなドライブ相対の行き先。(5) 属性や行き先を読めないもの（「存在しない」以外のエラー）。(6) たどるリンクが 40 個を超えるもの。(7) 名前に `:` などの使えない文字を含むもの（リンクの行き先も同じ）。`link:s` は代替データストリームの指定で、リンク自体を調べると「存在しない」になるが、開くとリンクをたどる。
**ドリルダウン**: 前回の検索の後にファイルや途中のフォルダがリンクへ差し替わっていれば、読まずに `NotTarget` にする。リンクかどうかを確認できなければ `Skipped` にする。フォルダの欄を書き換えていても、結果を出した検索のフォルダ（`SearchController::search_folder`）を基準にする。欄のフォルダを基準にすると、結果のフォルダがローカルのリンクだったときに、全件が「リンク」と判定されて外れる。
**残る限界**: 調べてから開くまでの間に差し替えられると防げない（`docs/KNOWN_LIMITATIONS.md`「検索中にリンクへ差し替えられたファイルは、リンク先が読まれることがある」）。ドライブ文字はローカルとして扱うので、ネットワークドライブを指すリンクは断らない（ドライブ文字での指定を認めているのと同じ）。
**トレードオフ**: 1 万ファイル（100 フォルダ）の列挙は、`walkdir` の約 304ms に対して約 331ms（2026-12-26、release、中央値。前後を交互には測っていない）。並列走査のクレート `jwalk`（非推奨）・`dua-core`（特定アプリ専用）・`ignore`（書き換えの割に効果が見込めない）は 2026-09-14 に検討し、不採用とした。
**回帰テスト**: `searcher.rs` の `walk_never_opens_*`・`walk_does_not_connect_through_a_trailing_dot_folder_beside_a_unc_link`・`drilldown_*`、`folder_check.rs` の `tests`、`app.rs` の `start_search_refuses_*`・`drilldown_search_uses_the_folder_of_the_results`

#### DP-PARSER-18: **OOXML のパートは、`_rels` の関係の種類で探す**（`opc.rs`）

**結論**: docx・xlsx・pptx のパートの名前は規格上自由で、Office は `_rels` の種類（`Type`）でパートを探す。パーサーも `_rels/.rels` から本体を、本体とその下の rels から各パートを探す。種類の URI は、Transitional・Strict・Microsoft 拡張の URI（一覧は `opc.rs` の `kind`）と、ASCII の大文字小文字を区別せずに全体を比べる。末尾だけを比べると、別の URI を付けたおとりのパートを先に拾う。
**参照先の解決**: ZIP の全エントリ名の索引をファイルごとに 1 回作る（`opc::Package`）。バイト単位で一致するエントリを先に使い、無ければ `%XX` を復号して ASCII の大文字小文字をそろえた名前で一致するものを使う（OPC では同じパートを指す。該当が複数あれば ZIP の中で最初のもの）。`_rels` のファイルも同じ方法で探す。`TargetMode="External"` の参照はパートとして読まない。`Target` が空の参照は無いものとして扱い（`Id` でも引けない）、`Type` は前後の空白を除いて比べる。ZIP に、そろえると同じになる別々の名前のエントリがあるときは、どれを指すのか決められないので、ファイルにつき 1 件通知する（フォルダのエントリは数えない）。
**パスの長さの上限**: 相対の `Target` は rels のパスの長さとの合計、`/` で始まる `Target` はその長さが 4,096 バイトを超えたら、正規化も検索もせず「参照先のパスが長すぎます」と通知する。長い名前のパートの rels に参照が大量にあると、参照の数だけ長い文字列を組み立てて時間がかかるため。今まで読めていたパートを読まなくなることがあるので、名前の部分一致だけで拾う参照でも通知する。External の判定はこれより先に行う。
**S-5**: 解決した参照先は、今までどおり形式のフォルダ（`xl/`・`word/`・`ppt/`）の外なら読まない。フォルダ名の大文字小文字は区別しない。文書のプロパティだけはフォルダを問わない（形式のフォルダの外に置かれるのが普通で、.NET の `System.IO.Packaging` は `package/services/metadata/core-properties/*.psmdcp` に書く）。コア・カスタム・拡張のそれぞれで、読むのは最初の読める参照の 1 つだけとし、別々のパートを指す参照が 2 つ以上あれば通知する（値をまとめて持つので、何個でも読むと小さなファイルでメモリを使い切るため）。
**通知**: 種類が一致する参照（xlsx のシートと pptx のスライドは `r:id` が指す参照）は、参照先がフォルダの外、ZIP に無い、External、パスが長すぎるのいずれかなら、スキップ一覧に理由を出す（DP-PARSER-16）。
**役割の重複**: その rels で扱う種類のどれかに一致した参照には、別の役割の部分一致を使わない（スライドの rels で種類が `chart` なら、名前に `comment` があってもコメントとしては読まない）。扱わない種類（`image` など）の参照には部分一致を使う。docx の固定の名前の収集では、本体と、種類で見つけたパートを除く。同じパートを 2 つの種類の参照が指していれば、両方の役割で読む。
**1 つしか使わないパート**（本体・共有文字列・スタイル）: 文書順で最初の読める参照を使い、無ければ固定の名前を読む。同じ種類の参照が別々のパートを 2 つ以上指していたら通知する。
**固定の名前と部分一致を残す理由**: rels が無いファイルや種類を書かないファイル、種類の URI が想定と違うファイルで、今まで検索できていた内容を減らさないため。複数ありうるパート（ヘッダー・コメント・脚注・スライド・マスターなど）は、種類で見つけたものを先に、固定の名前（`word/header*.xml`・`ppt/slides/slide*.xml` など）と Target の部分一致で見つかる残りを後に検索する。同じ役割では同じパートを 2 回読まない。例外として pptx のマスターとレイアウトは、固定の名前のパートを参照の有無にかかわらず ZIP の中の順で並べ、別名のパートをその前に置く（通常のファイルで結果の順が参照の書き順に左右されないようにするため）。部分一致だけで拾う参照は、パスが長すぎる場合を除き通知しない（画像やハイパーリンクの Target が一致することがあるため）。文書のプロパティは、種類で見つからないときだけ固定の名前を読む。
**スライドの番号と非表示**: 番号は `p:sldIdLst` の中の順番（1 から）で、参照先を読めない `p:sldId` も 1 つと数える。一覧に無いスライドは、その後にファイル名の番号で検索する。非表示かどうかは番号ではなくエントリ名で覚える（番号は重なることがあるため）。ノートに対応するスライドは、ノートを参照するスライド、ノートの rels の参照先、ノートのファイル名と番号が同じ `ppt/slides/slideN.xml` の順で決め、そのスライドの番号と非表示の状態を使う。どれも無ければ、ノートのファイル名の番号で検索する（除外しない）。表示するスライドが 1 つでも参照していれば検索する。
**残る限界**: (1) 種類の URI が `opc.rs` の一覧に無く、名前も一致しないパートは、通知なしに漏れる。(2) ヘッダーや脚注の rels が指すグラフ・SmartArt、pptx のマスター・レイアウト・ノートの rels が指すグラフ・SmartArt、グラフの中の図形（`chartUserShapes`）は、検索しない。(3) xlsx のスレッド形式のコメント（`threadedComments`）は、本文を取り出さない。Excel は同じ内容を旧形式のコメントにも書くので、両方を検索すると同じコメントが 2 件ヒットするため。(4) 細工したファイルを Office で開いたときの扱いとは突き合わせていない。(5) 非表示のスライドだけが参照するノートは、ノートの rels が表示中のスライドを指していても、`exclude_hidden` のときに通知なしに除外する（スライドからの参照を優先するため。PowerPoint がどちらのノートとして扱うかは未確認）。
**回帰テスト**: `tests/integration/part_names.rs`。

#### DP-PARSER-19: **結果に付ける名前と場所は、読み取るときに長さを切る**（`zip_util.rs::shorten_name`、`excel/xlsx_xml.rs::is_cell_address`）

**結論**: ファイルに書かれたシート名・表名・番地・範囲（`sqref`）は、ヒットごとに `sheet_or_section` と `location` に複製される。そこで、読み取った時点で上限（S-21）まで切り、複製するのは切った後の文字列だけにする。
**シート名の検索**: 照合、`(シート名)` のヒットの `full_value`、ods の外部参照の控えの判定（`is_external_reference_cache`）には、切る前の名前を使う。1 シートで 1 回しか複製しないので、長くても増えない。
**xlsx のセルの番地**: 途中を省くと列番号を読めなくなるので、切らずに、番地が無いセルと同じく位置から決める（DP-XLSX-9）。
**読めなかったシートの記録**: `PartFailures` のキーには切る前の名前を渡す。切った名前だと、中ほどだけが違うシートが 1 件にまとまる（キーの長さは `PartFailures` が抑える）。
**対象外**: xls は形式の上で名前が 255 文字までなので切らない。名前付き範囲の参照先とカスタムプロパティの名前は上限なしで「場所」の列に出るが、1 つの要素から 1 回しか出力しないので切らない。
**残る限界**: 1 件あたりの長さだけを抑える。1 ファイルのヒットの合計は DP-PARSER-21 で抑える。

#### DP-PARSER-20: **同じパートは、参照元が違っても 1 ファイルで 1 回だけ読む**（`zip_util.rs::ReadParts`）

**結論**: xlsx のシート・コメント・図形・テーブル・スライサー・グラフと、pptx のグラフ・図表・コメントは、（役割, パート名）の組ごとに最初の 1 回だけ読む。2 回目以降は読まず、スキップ一覧に載せる（S-22）。図形を読まないときは、その図形の rels が指すグラフもたどらない。
**壊れ方**: 参照は数十バイトで増やせるので、上限（S-2）に近い大きさのパート 1 つを多数の箇所から参照すると、小さなファイルでも、参照の数だけ展開・解析・ヒットの複製を繰り返した。
**1 つの rels の中の重複**: 種類と名前の部分一致の両方で同じパートに当たることがあるので、通知せずに除く（DP-PARSER-18）。通知するのは、別の rels からの参照（1 枚のシートの 2 つの図形が同じグラフを指す場合を含む）と、同じパートを指す 2 枚目以降のシート。サイズの上限や壊れた XML で失敗を記録済みのパートには、重ねて通知しない。
**数え方**: 「非表示を除く」で飛ばしたシートやスライドの参照は、読んだことにしない。先に数えると、表示中のシートの内容が検索から漏れる。
**rels のパート**: rels は参照元の名前から探し、大文字小文字と `%XX` の違いを区別しない（DP-PARSER-18）。そのため、名前の大文字小文字だけが違うパートを並べると、同じ rels に当たる。`Package::rels_of` は同じ rels を 1 回だけ読み、2 回目以降は空の rels を返す。該当するパートがあることは `Package::new` が通知する。この組の先のスライドが非表示だと、「非表示を除く」のときも rels は先のスライドで読んだことになり、後の表示中のスライドのコメント・グラフ・図表・ノートは検索しない。
**通知しないもの**: pptx のスライド一覧で同じスライドを指す 2 つ目以降の `p:sldId` は、通知せずに除く。pptx のノート・レイアウト・マスターは、複数のスライドから同じものを指すのが普通なので、通知せずに 1 回だけ読む。docx は、対象のパートを参照する rels が本体の 1 つだけなので、`ReadParts` を使わない。
**トレードオフ**: 正常なファイルでも、複数のシートやスライドがパートを共有していると、2 か所目以降のヒットは出ない。内容は最初の 1 か所で検索しているので、語がそのファイルにあることは分かる。
**残る限界**: 重複はパート名で判定するので、別々の名前が ZIP の中の同じデータを指すと、名前の数だけ読む。その展開量は DP-PARSER-22 で、ヒットの合計は DP-PARSER-21 で抑える。

#### DP-PARSER-21: **1 ファイルのヒットの合計に上限を設ける**（`hits.rs::HitList`）

**結論**: どの形式のパーサーも、ヒットは `HitList` を通して結果に加える。1 件の大きさを「`MatchResult` の構造体 + 各欄の文字列のバイト数」と数え、1 ファイルの合計が `MAX_HIT_BYTES`（256MB）を超えるヒットは加えない（S-17）。一度超えたら、以降は小さいヒットも加えず、照合もしない。省いたときは、スキップ一覧に理由を 1 件載せる。
**壊れ方**: 以前の上限は、xlsx の共有文字列のセルの `full_value` だけを数えていた。ほかの形式や種別では、短い段落や行を大量に並べた小さなファイルでも、ヒットごとに複製するパスと構造体で数 GB になった。
**パスの数え方**: `file_name` は後で検索フォルダからの相対パスに置き換わる（DP-PARSER-4）ので、`file_path` と同じ長さとして数える。
**最初の 1 件**: 大きさによらず加える。0 件にすると、ファイル除外パターンの判定（`searcher.rs::search_file` の第 2 パス）が「ヒットなし」とみなし、除外するはずのファイルの結果が出る。
**警告**: `PartFailures` に入れず、独立した警告にする。`PartFailures` は理由を 5 件までしか載せないので、読めないパートが多いと埋もれるため。上限に達した後も、XML の抽出は最後まで行い、読めないパートの警告を集める（xls はパートごとの警告が無いので、残りのシートを読まない）。
**トレードオフ**: 正常なファイルでも、ヒットが非常に多いと後半が出ない。1 件を 500 バイトとすると約 53 万件に当たる。検索全体の合計には上限を設けない（検索は途中でキャンセルできるため）。
**残る限界**: (1) 次のものは合計に数えない: 照合の前に抽出した文字列、「ヒットした語」（`matched_terms`）、`Vec` の余分な容量。(2) 除外パターンは結果を集めた後に適用するので、除外される行も合計に数える。(3) ファイルを並列に検索するので、同時に使うメモリは、ファイルの数だけ増える。(4) ファイル除外パターンの判定（第 2 パス）は、第 1 パスの結果を持ったまま別に集めるので、1 ファイルで最大で上限の約 2 倍になる。(5) 生の `\x01`・`\x02` は、数えた後に 1 バイトから 3 バイトの U+FFFD に置き換える（DP-PARSER-7）ので、これらが大半を占めるファイルでは最大で約 3 倍になる。
**回帰テスト**: `hits.rs` の単体テストと、各形式の `hit_limit_tests`。

#### DP-PARSER-22: **1 ファイルで展開するパートの合計に上限を設ける**（`zip_util.rs::Archive`）

**結論**: ZIP 形式のパーサーは `Archive` を通してパートを読む。`Archive` は、読む前にヘッダーの宣言サイズを残量から引き、合計が `MAX_TOTAL_BYTES`（512MB）を超えるパートを読まない（S-23）。圧縮されたデータのサイズも、別の残量で同じ値まで数える。無圧縮と Deflate 以外の圧縮方式のパートは読まない。読まなかったパートは、読み取りの失敗と同じに扱う（DP-PARSER-16）。残量に収まる後のパートは読む。
**壊れ方**: 1 パートの上限（S-2）だけでは、大きく展開されるパートの数に比例して時間が延びる。ZIP の目次では複数の名前が同じデータを指せる（`zip` クレートも受け付ける）ので、49MB に展開されるパートを 20 個持つファイルを 80KB ほどで作れる。タイムアウトの後もスレッドは残る（DP-ASYNC-2）ので、タイムアウトだけでは CPU の使用を止められない。
**数え方**: 宣言サイズで数える。`zip` クレートは宣言値を超える展開をエラーにする（DP-PARSER-11）ので、実際に出力される量がこれを超えることはない。読み取りに失敗したパートと、読み直したパートも数える。読まずに断ったパートと、存在しないパートは数えない。
**圧縮されたデータも数える理由**: 何も出力しない Deflate のブロックを並べたデータは、展開後のサイズが 0 なので、多数の名前から指しても展開後の合計は増えない。展開後のサイズだけを数えていた段階では、2.65MB の docx（2MB のデータを 1 万の名前から指す）に 48 秒かかり、通知も出なかった。
**圧縮方式を限る理由**: bzip2 は 1 バイトを返す前に最大 900KB のブロックを展開するので、どちらのサイズを数えても処理の量を抑えられない。OPC と ODF が認める圧縮方式は無圧縮と Deflate だけなので、正常なファイルには影響しない。
**値の根拠**: S-2 の上限いっぱいのパート約 10 個分。上のファイルは、この上限があると docx で約 10 秒、pptx で約 13 秒、xlsx で約 31 秒で終わる（2026-12-27 に測定。上限が無いと、ほかの測定と並行で動かした xlsx が 80 秒で終わらなかった）。圧縮されたデータの上限に達する場合は、何も出力しない Deflate のブロック（動的ハフマン符号）を並べた 2MB の docx で約 24 秒かかる（同じ日に測定）。
**トレードオフ**: XML の合計が 512MB を超えるファイルは、正常なものでも後半のパートを検索しない。
**残る限界**: ファイル除外パターンの判定（`searcher.rs::search_file` の第 2 パス）は、残量を作り直してファイルを読み直すので、1 ファイルで最大で上限の約 2 倍を読む。DP-PDF-7 の上限も同じ。
**回帰テスト**: `zip_util.rs` と各形式の `total_limit_tests`、`tests/integration/security.rs` の `s23_*`。

#### DP-PARSER-23: **ZIP の項目は `Archive` の索引で探し、`by_name` を使わない**（`zip_util.rs::Archive::index_of`）

**結論**: 目次の生の名前をハッシュで引き、無ければ、復号すると変わる名前（UTF-8 として読めず、CP437 として復号される名前）だけを集めた索引を引く。索引は `Archive` を作るときに 1 回だけ作る。見つかる項目は `by_name` と同じ。
**壊れ方**: `zip` クレートの `by_name` は、生の名前で見つからないと全項目を順に調べる（9.9.0 の `index_for_name`）。無い名前と CP437 の名前を項目の数だけ探すと、時間が項目数の 2 乗で延びる。rels の無いスライド 6 万枚の pptx（4.25MB）で約 35 秒、CP437 の名前の項目を 2 万個持つ pptx（2.2MB）で約 81 秒かかり、通知も出なかった。索引を使うと 1.3 秒と 0.6 秒で終わる（2026-12-27 に測定）。
**回帰テスト**: `zip_util.rs` の `looking_up_names_does_not_scan_every_entry`・`a_part_is_found_by_its_decoded_name`・`a_raw_name_takes_precedence_over_a_decoded_one`。


### 非同期処理・スレッド

#### DP-ASYNC-1: **`start_search()` は4段階のオーケストレーターに徹する**（`searcher.rs`）

**結論**: `start_search()` は4段階を順に呼ぶオーケストレーターに徹し、**`Done` と `Progress(0, total)` の送出をここに集約する**。
**壊れ方**: 終了通知が経路ごとに散らばると UI が「検索中」のまま固まる。実際、総数通知を `process_files()` の先頭へ移したところ、`build_thread_pool()` 失敗経路で `Progress` が丸ごと欠落する回帰を作った。

`compile_patterns()`（正規表現一式）→ `enumerate_target_files()`（列挙 + サイズ/日時/グロブのふるい）→ `build_thread_pool()`（rayon プール）→ `process_files()`（並列 + 逐次の実処理）の順に呼び、最後に `Done` を送る。**`Done` の送出は `start_search()` に集約する**（各段階は `Error` を送って `None` を返すだけ）。理由: 検索の終了通知が経路ごとに散らばると、UI が「検索中」のまま固まる不具合を作りやすいため。同様に**総数の通知 `Progress(0, total)` も `start_search()` が送る**（`process_files()` ではない）: `build_thread_pool()` が失敗して `Error` → `Done` で終わる経路でも UI が総数を受け取れる状態を保つため（上記「壊れ方」で踏んだ回帰の再発防止として、この集約設計に固定している）。`process_files()` は完了カウンタ `done_count: Arc<AtomicUsize>` と総数 `total` を並列パス・逐次パスで共有する（進捗は両者を合算して総数に到達する）。**キャンセルの見方は両パスで意図的に非対称**で、並列パスはファイル単位に加えて結果送信中もガードするが、逐次パスはファイル単位のみ。`.doc`/`.ppt` が常に `Err` を返す現状では逐次側の `batch` が空なので実害はないが、将来 COM 実装が入る場合は非対称として扱うこと。この非対称ゆえ `Err` 側のみ `send_file_error()` に集約し、`Ok` 側は両パスに書き下している。

#### DP-ASYNC-2: **タイムアウトスレッド漏れ**

詳細は「非同期処理の仕組み」節のタイムアウト説明を参照（既知の制限）。

#### DP-ASYNC-3: **割り当てには mimalloc を使い、検索が終わるたびに空きメモリを OS へ返す**（`crates/gui/src/memory.rs`）

**結論**: GUI の exe の `#[global_allocator]` を mimalloc にする。`AppState::poll_receiver()` は、`SearchController::poll()` が `true`（検索スレッドの完了）を返すたびに `memory::release_unused()` を呼ぶ。キャンセルした検索でも呼ぶ。
**例外（次の検索が終わるまで残りうる）**: キャンセルの直後に次の検索を始め、前の検索のスレッドより先に終わったとき。`start()` が受信側を差し替えるので、前の検索の完了は受け取らない。タイムアウトで放棄したスレッド（DP-ASYNC-2）が、検索の完了より後に終わったときも同じ。残るのは次の検索までなので、終了の検知は足していない。
**理由**: 検索は多数のスレッドが小さな確保と解放を繰り返すので、割り当ての速さが検索時間に出る（実測値は `docs/PERFORMANCE.md`「メモリの割り当て（mimalloc）」）。
**壊れ方**: mimalloc は、終わったスレッドが使っていたメモリを抱え続ける。`release_unused()` を呼ばないと、検索中の最大量に近いメモリが次の検索まで残る。完了を受け取るのは画面の更新のときなので、キャンセルの直後に再描画を止めても同じことが起きる。`draw_app()` は、`SearchController::is_awaiting_done()` が `false` になるまで再描画を続ける。
**採らなかった選択肢**: 環境変数 `MIMALLOC_PURGE_DELAY=0`（解放のたびに OS へ返す）でも残らないが、短い PDF が多いフォルダなどで検索が遅くなる。
**トレードオフ**: 検索中の最大メモリは増える。ビルドに C コンパイラが要る。タイムアウトを無制限にしていて、読み終わらないファイルがあるときは、キャンセルしても次の検索を始めるまで 100ms ごとの再描画が続く。
**回帰テスト**: `memory.rs` の `memory_of_finished_threads_goes_back_to_the_os`、`app.rs` の `keeps_repainting_after_cancel_until_done_arrives` / `releases_memory_once_when_done_arrives_even_after_cancel`。

### PDF

#### DP-PDF-1: **PDF の fuzzy モードはページ単位でマッチする**（`pdf.rs::collect_pdf_hits`）

従来 PDF は行単位でマッチしていたが、`pdf_fuzzy_whitespace=true` かつ非正規表現モードのときだけ、`\x0C` で区切ったページ全体を1つの文字列としてマッチさせる。理由: `build_fuzzy_pdf_pattern` が挿入する `\s*` は改行にもマッチするが、先に行単位へ切ってしまうと改行が消えて跨げないため。pdf_oxide は視覚的に一続きの語を別行として出力することがあり（実ファイルで確認。`extract_text_lines()` は同じ入力を1行にまとめる）、行単位のままではその語がヒットしない。マッチ位置は `matcher::highlight_match_from`（元テキストの char インデックスを返す）で取得する。`location` の行番号を逆算するのは `\x0C` を含まない**単一ページのときのみ**で、複数ページ時は従来どおり `sheet_or_section` に `ページN` を入れ `location` は空にする。1ページ内の複数マッチは行範囲ごとに1件。同一行範囲内の2件目以降は報告しない（行モードと同じ粒度。A2 で複数語が同じ行にあるとき1行にまとめるため。次の検索開始位置はマッチ末尾ではなく `pdf.rs::line_range_end`（`spanning_lines` と共有）が返す行範囲の末尾まで進める。Important 2, 2026-09-20）。別の行にある複数出現は引き続き別々の行として報告される。`highlighted` / `full_value` は改行を空白に潰す（該当箇所列が1行ラベル、`full_value` が CSV の1セルのため）。**正規表現モードは対象外** — `build_fuzzy_pdf_pattern` が `\s*` を挿入しないためページ単位にする利点がなく、`^` `$` がページ先頭/末尾を指して行アンカーが壊れる副作用だけが残る。

#### DP-PDF-2: **PDF 抽出は `extract_tables: false` で行う**（`pdf.rs::search_pdf_file`）

**結論**: `pdf.rs::search_pdf_file` は表抽出を無効化する。確実に発生する重複ヒットを避けるため、未再現の取りこぼしリスクを承知で受容したトレードオフであり、**「コストなし」ではない**。
**壊れ方（有効に戻すと）**: **タグなし PDF で**、1個の `Tj` が複数セルにまたがる span が本文にも表にも出力され、同じ語が2件ヒットする（固定幅フォントで1行を空白整列して描く帳票系 PDF が該当）。タグ付き PDF は構造ツリー側の分岐に入るため元から無影響。
**トレードオフ**: タグなし PDF の分岐で上流の並び順ゲートの第2項が死に、「多段組シグナルの出所が表だけ」のページで row-aware ソートが走らない可能性がある。再現ファイルは入手できず未再現。
**回帰テスト**: `tests/integration/pdf_table_duplicate.rs`

`pdf_oxide` の `extract_text()` は `extract_tables: true` を内部で固定しており、検出した表領域を `Table::render_text()` で再出力する。二重出力を防ぐ「表セルに属する span を本文フローから除去する」判定は **セル bbox への包含（±0.1pt）** と **セルテキストとの完全一致** の2段しかないため、**1個の `Tj` が複数セルにまたがる span** はどちらの網にもかからず本文にも表にも出て、同じ語が2件ヒットしていた（固定幅フォントで1行を空白整列して描く帳票系 PDF が該当。1つの `TJ` 配列でオフセット指定する場合は span が分割されるので発生しない）。**これは「コストなし」ではなく受容したトレードオフである**。タグ付き PDF（`/MarkInfo /Marked true` か `/StructTreeRoot` あり、かつ `/MarkInfo /Suspects true` でない）では構造ツリー側の分岐に入り `tables` は計算後に捨てられるため元から無影響。一方タグなし（および Suspects=true）分岐では、上流の並び順選択が `!is_multi_column_page(&spans) || (!tables.is_empty() && multicol_signal_is_tabular(&spans, &tables))` というゲートを持ち（0.3.77 時点。行番号は `cargo update` で腐るので `multicol_signal_is_tabular` の名前で辿ること）、`tables` が常に空になることで**第2項が死ぬ**。「多段組シグナルの出所が表だけ」のページで row-aware ソートが走らず content-stream 順のまま残る可能性があり、その場合は語の間にセルテキストが割り込んで fuzzy パスでも取りこぼしうる。上流コメントが挙げる再現ファイル（PMC8078162）は入手できず、4列12行の表が支配的な合成ページでは劣化を再現できなかった。**未再現のリスクを承知のうえで、確実に発生する重複ヒットの方を優先して無効化している**。なお通常のページで観測できる差は行間の空行が増えることだけで、検索結果には影響しない（行単位パスは `collect_pdf_hits` が `line.trim()` で空行を捨てる。既定の fuzzy パスは行で切らないが、増えるのは空白文字なので `build_fuzzy_pdf_pattern` の `\s*` が吸収する）。回帰テスト: `tests/integration/pdf_table_duplicate.rs`（合成 PDF。実ファイルでの発生頻度の証拠ではない点はテスト冒頭のコメント参照）。

#### DP-PDF-3: **`pdf_fuzzy_whitespace` の既定値は `true`**（`session.rs::FormState::default`）

上記の分断は利用者から見て原因が分からず、OFF のままだと気づかないまま取りこぼす。`SearchCriteria::default()`（derive）は `false` のままなので、テストで `..Default::default()` を使うと行単位パスになる点に注意。

#### DP-PDF-4: **ページ抽出の失敗はファイル全体を落とさず、失敗ページを空スロットとして読み飛ばす**（`pdf.rs::assemble_pages_text_with_limit` / `resolve_extraction_result`）

ページループは純粋関数 `assemble_pages_text_with_limit(page_count, max_bytes, extract)` に切り出してあり、失敗ページは空文字列のまま `\x0C` 区切りのスロットを維持する（詰めない）。`collect_pdf_hits` は `split('\x0C')` の位置でページ番号を復元するため、スロットを詰めると後続ページの「ページN」がずれる。戻り値は `(連結テキスト, 最初の失敗理由, 上限で抽出しなかった最初のページ)` で、全ページ失敗時のみ `Err`（上限は DP-PDF-7）。

`resolve_extraction_result` はスキャン PDF 判定（`is_scan_pdf`）と部分失敗の優先順位を決める: 成功ページに文字が無く、かつ失敗ページがある場合は「スキャンPDF（テキスト未検出）」ではなく抽出失敗理由を返す（破損ページを画像 PDF と誤診断しない）。失敗ページがあっても成功ページに文字があれば通常どおり検索し、失敗したページ番号を警告としてスキップ一覧（「エラー」タブ）に載せる（2026-10-13。以前は上位へ伝わらなかった）。

**警告の経路**: ページ番号はページごとの抽出のクロージャが記録し（`assemble_pages_text_with_limit` の戻り値には含めない）、`partial_failure_warning` が文にする（6 ページ以上は先頭 5 ページと残りの数）。`search_pdf_file_with_warnings` → `FileSearcher::search_with_warnings`（全形式が実装する。DP-PARSER-16・DP-PARSER-21）→ `parser_registry::dispatch_with_warnings` → `searcher::search_file`（`Ok((results, warnings))`）→ `process_files` が結果を送ったあと `send_file_warnings` で `SearchMsg::Skipped` にする。**警告はヒットの有無にかかわらず送る**（探している語が読めなかったページにあるかもしれないので、0 件のときこそ必要）。`file_not_contains` でファイルごと除外したときは警告も出さない。`dispatch`・`search_pdf_file` は警告を捨てる薄いラッパーとして残す（テストと `file_not_contains` の第 2 パス用）。スキップ一覧に載るので、同じファイルが結果と「エラー」タブの両方に出ることがある。
**未検証の限界**: (1) 通知されるのは pdf_oxide がそのページで `Err` を返したときだけ。内容ストリームが壊れた（不正な FlateDecode）ページと、存在しないオブジェクトを `/Contents` で参照するページを合成して試したところ、どちらも `Err` ではなく空文字列を返した（2026-10-13、pdf_oxide 0.3.77）。このように空として返るページは、文字の無いページと区別できず通知されない。(2) 上の理由で一部のページだけが `Err` になる PDF を作れず、PDF の上書き（`search_with_warnings`）から検索ループまでの配線は端から端までのテストで守っていない。単体テストは `partial_failure_warning_*`（文）と `searcher::tests::file_warnings_are_sent_to_the_skipped_list_with_the_relative_path`（送信）。

#### DP-PDF-5: **「照合するパターン」は `parser_registry::PatternSet` に一本化し、PDF fuzzy 変換は呼び出し側（`compile_patterns`）が行う**（解消済み、2026-09-19）

**旧設計の問題**: `pdf_fuzzy_whitespace` 有効時、`pdf.rs::search_pdf_text`（今の `collect_pdf_hits`）は `dispatch()` から渡された `Regex` 引数を無視し、`criteria.search_pattern`（生文字列）から `matcher::build_fuzzy_pdf_pattern()` で独自にパターンを再構築していた。「照合するパターン」は `dispatch()` の引数 `pattern` と `criteria.search_pattern` の2経路に分かれていた。そのため `file_not_contains` の第2パス（`searcher.rs::search_file` が除外パターンを `dispatch()` に渡す経路）でも、常に主検索語（`criteria.search_pattern`）で照合されてしまっていた。結果として、主検索にヒットした PDF はファイル除外パターンが非空なら常に除外されていた。

**解消した設計**: パターンを渡す経路を `parser_registry::PatternSet<'a> { general: &'a Regex, pdf: &'a Regex }` の1本に統一した。`searcher.rs::compile_patterns()` が主検索・`file_not_contains` それぞれについて「通常版」と「PDF fuzzy 変換版」の組を事前に構築し（`pdf_fuzzy_whitespace` が有効なら `matcher::build_fuzzy_pdf_pattern()` / `build_combined_fuzzy_pdf_pattern()` で変換、無効なら通常版のクローン）、`CompiledPatterns` に両方保持する。保持には所有型 `parser_registry::OwnedPatternSet { general, pdf }` を使い（`as_ref()` で借用版 `PatternSet` に変換）、`file_not_contains: Option<OwnedPatternSet>` とすることで「通常版だけあって PDF 版が無い」状態を型で作れなくしている（フォールバック分岐を持たない）。`dispatch()` は `parser.format() == FileFormat::Pdf` のときだけ `patterns.pdf` を、それ以外は `patterns.general` を `FileSearcher::search_with_warnings()` に渡す。`pdf.rs::collect_pdf_hits` は渡された `pattern` 引数をそのまま `effective_pattern` として使い、`criteria.search_pattern` からの再構築は行わない。

**PDF 版を選ぶ場所**（2026-10-13 時点で 3 か所）: `parser_registry::dispatch_with_warnings`（照合）、`searcher.rs::search_file` の語ごとの後判定（DP-SEARCH-1）、`SearchController::full_text_markup`（詳細ペインの全文の印。DP-UI-7）。後の 2 か所は拡張子から `parser_registry::format_of` で判定し、`dispatch` と同じく PDF なら `pdf`、それ以外と未知の拡張子は `general` を使う。判定を変えるときは 3 か所をそろえる。

`matcher::build_combined_fuzzy_pdf_pattern()` を新設した理由: `build_combined_pattern()` が返す結合後文字列（`(?:pat1)|(?:pat2)`）は既にエスケープ済みのため、これを `build_fuzzy_pdf_pattern()`（文字ごとに再エスケープして `\s*` を挿む）に通すと二重エスケープで壊れる。そのため `file_not_contains` の `;` 区切り生パターンから個別に fuzzy 変換してから結合する専用関数にした（`build_combined_pattern` と共通の内部ヘルパー `build_combined_pattern_with` を介して重複を避けている）。

#### DP-PDF-6: **pdf_oxide のフォントキャッシュは無効にする**（`searcher.rs::start_search`）

**結論**: `start_search()` は検索スレッドの先頭で `pdf_oxide::set_global_font_cache_capacity(0)` を呼び、プロセス全体で共有されるフォントキャッシュを使わない。
**壊れ方（有効に戻すと）**: 既定の上限（1024 件）まで埋まったキャッシュが検索後も解放されず、PDF の多いフォルダでは数百 MB が残る（実測値は `docs/PERFORMANCE.md`「PDF のフォントキャッシュ」）。
**トレードオフ**: 同じフォントを使う PDF でも毎回フォントを解析し直す。上の実測では所要時間は延びなかったが、フォントを丸ごと埋め込んだ PDF がもっと多いフォルダでは遅くなる可能性がある。
**回帰テスト**: `tests/integration/pdf_memory.rs`（上限が 0 になっていることを見る。件数は並行する他のテストの PDF 解析で揺れるので見ない）

キャッシュに入るのは、Type3 でなく、`/BaseFont` があり、それがサブセット（`ABCDEF+` の接頭辞つき）でないフォントだけ（pdf_oxide 0.3.78 の `document.rs::font_is_document_local`）。日本語 PDF に多いサブセットフォントは元から入らないので、テスト用フィクスチャでは件数が 0 のままで症状を再現できない。もう一つの全体キャッシュである CMap キャッシュ（上限 1024 件、上限の変更 API なし）は残している。検索完了時に `pdf_oxide::clear_cmap_cache()` で捨てることはできるが、件数は並行する他のテストの PDF 解析で揺れるため、捨てたことを確かめるテストが書けない。見込める効果も小さい（実測は `docs/PERFORMANCE.md` の同じ節）。

#### DP-PDF-7: **PDF から抽出する文字の合計に上限を設ける**（`pdf.rs::MAX_TEXT_BYTES`）

**結論**: ページを順に抽出し、文字の合計が 64MB を超えたら、残りのページを抽出しない（S-24）。超えたページ自体は検索する。打ち切ったときは、抽出しなかった最初のページの番号をスキップ一覧に載せる。読めた分が空白だけなら、スキャン PDF とはせず、打ち切ったことを理由にしてファイルをスキップする。
**壊れ方**: 複数のページが同じ内容ストリームを共有できるので、286KB・2,000 ページの PDF で約 15 秒かかり、時間はページ数に比例して延びる（この PDF から抽出される文字は約 62.5MB なので、上限があっても最後まで抽出する。同じ作り方では 2,050 ページ目から打ち切る）。全ページの文字を 1 つの文字列にためるので、ページ数に応じてメモリも使う。
**残る限界**: 文字がほとんど出ないのに解析に時間がかかるページは抑えられない。この場合はタイムアウトだけが働く。1 ページだけで上限を大きく超える PDF でも、そのページは最後まで抽出する。

#### DP-SEARCH-1: **複数キーワード一括検索（A2）は結合 regex 1本でパーサーに渡し、語の帰属は `searcher.rs` の後判定で決める**（`searcher.rs::compile_patterns` / `search_file`）

**結論**: 検索パターン欄の `;` 区切り語は `matcher::build_combined_pattern` / `build_combined_fuzzy_pdf_pattern` で結合した1本の正規表現としてパーサーに渡す（パーサー側は無変更）。「どの語にヒットしたか」（`MatchResult::matched_terms`）は、`dispatch()` の結果（`full_value`）に対して `searcher.rs::search_file` が語ごとの後判定パターン（`TermPattern`）で個別に `is_match` して決める。語ごとのパターンも `OwnedPatternSet` と同様に `general`/`pdf` を対で持ち、ファイル種別（`parser_registry::format_of`）で選ぶ（PDF fuzzy モードでは `full_value` が空白入りになるため `.general` では一致しない。DP-PDF-5 と同じ理由）。
**壊れ方**: 後判定に常に `.general` を使うと、PDF fuzzy モードでヒットしているはずの語が `matched_terms` から漏れる（回帰テスト: `tests/integration/matched_terms.rs::pdf_fuzzy_whitespace_matched_terms_uses_fuzzy_pattern_not_general`）。
**正規化の一致**（Important 1, 2026-09-20）: `compute_matched_terms` の後判定と、`search_file` 内の `exclude_regexes` 適用（`results.retain`）は、いずれもパーサー側の照合（`matcher::highlight_match_from`）と同じ `matcher::normalize_for_match` で結果行のテキストを **1 行につき 1 回** 正規化し、N 語・M 本の除外パターンはその戻り値に対して `is_match` する（語ごとに正規化し直すと行あたり N 回のコピーになる）。2026-09-20 時点の本文側は 1 文字ずつ NFKC していて結合文字を合成しなかったため、文字列全体への NFKC（`matcher::normalize_pattern`）で後判定すると主検索と食い違っていた（回帰テスト: `searcher.rs::tests::matched_terms_combining_character_matches_same_normalization_as_parser` / `exclude_pattern_combining_character_excludes_line_matching_parser_normalization`）。語が1つのときは後判定をせず、その語をそのまま返す（`dispatch()` が返す `full_value` は定義上すでに主検索パターン＝その語にヒットしているため）。
**正規化の単位**（2026-10-20）: 全角半角を無視するとき、本文側（`matcher::normalize_text`）も検索語側と同じ「文字列全体への NFKC」にする。一致した位置を元テキストに戻すときは、本文を「一緒に正規化しないと結果が変わる文字のまとまり」（NFKD の先頭が非スターターの文字＝結合文字・半角濁点などは前の文字に付く。スターターでも直前の正規化後の文字と `compose` できるもの＝ハングル字母などは付く）に区切り（`matcher::Clusters`）、一致をまとまりの先頭から終わりまでに対応させる。まとまりごとの NFKC をつなぐと、文字列全体への NFKC と一致する。まとまりの NFKC はスターターが来たときだけ計算し、合成が続くときは、正規化後の最後の文字と加わった文字だけを計算する。結合文字のたびに、またはまとまり全体を計算し直すと、結合文字や、合成が続くスターター（U+16D67 の後ろに並べた U+16D68 など）が k 個続く細工された入力で O(k²) になる。ASCII だけの文字列と、NFKC の Quick Check（Unicode UAX #15）で正規化済みと分かる文字列は、複製せずにそのまま照合する。そのため分解形（NFD）の本文 `か` + U+3099 も、入力した `が` で見つかる。照合は正規化後の文字単位で行うので、`ｶﾞ`（= `ガ`）の中の `ｶ`、単独の濁点、`cafe` + U+0301（= `café`）の中の `cafe` はヒットしない（仕様。2026-10-20 決定）。全角半角を区別するときは正規化しないので、分解形の本文は合成済みの語では見つからない。回帰テスト: `matcher::property_tests`（`text_normalization_equals_whole_string_nfkc` / `literal_search_finds_every_substring_of_the_text`）、`matcher::tests::normalized_with_map_composes_nfd_kana` / `normalized_with_map_composes_hangul_jamo` / `highlight_match_finds_precomposed_term_in_nfd_text`。
**位置の戻し方**（2026-12-27）: 正規化後の全文字について元の位置を並べた表は作らない。`matcher::Locator` が、一致が見つかった後に本文を前から 1 回たどり、問い合わせた位置だけを戻す。問い合わせは前から順にする必要がある。正規化しない検索と ASCII の本文では位置が変わらないので、たどらない。以前は、一致するかどうかに関係なく、照合の前に 1 文字 8 バイトの表を作り、一致すると全文を 1 文字 4 バイトの配列にも複製していた。確保の失敗はプロセスの異常終了になり、ファイルごとのスレッド分離やタイムアウトでは止められない。細工した小さなファイル（約 50KB、odt だけ約 125KB）1 つでのピークは次のとおり（1 ファイルずつ測定。変更前は、合計 5GB を超える確保を失敗させた）。

| 1 つの段落・ヘッダーの中身 | 変更前（ヒットなし） | 変更後（ヒットの有無によらず） |
|---|---|---|
| U+FDFA（正規化で 18 文字になる）を 49MB 並べた docx | 5GB を超えて異常終了 | 1,649MB |
| `&P` を 49MB 並べた xlsx のヘッダー（表示用の文字列に置き換えると約 9 倍になる） | 4,850MB | 1,265MB |
| 空白要素（`<text:s text:c="100"/>`）を 49MB 並べた odt | 2,492MB | 710MB |
| ASCII を 49MB 並べた docx | 554MB | 162MB |

普通の長さの行や段落では、ヒットのない検索の時間は変更前と同じか、やや短い（docx・xlsx・pptx・ods・テキストで比較）。正規化で変わる行（全角数字を含む行など）に大量にヒットすると、照合と位置の計算で 2 回正規化するので、やや遅くなる（日本語の 45MB のテキストで 39 万件ヒットしたとき、約 4.2 秒から約 4.6 秒）。**残る限界**: 本文そのものと正規化後の文字列は、段落などの単位で全体をメモリに置く。1 単位の長さに上限はないので、上の表のファイルが並列に開かれると数 GB を使う（利用者向けの説明は `docs/KNOWN_LIMITATIONS.md`）。回帰テスト: `tests/match_memory.rs`、`matcher::tests::a_long_cluster_of_composing_starters_is_located_in_linear_time`。
**語別集計**（2026-09-29）: 結果ツールバー（当時は統計バー）の語別ヒット件数（`SearchSummary::term_hits`）は、`matched_terms`（`Vec<String>`）の要素と語一覧の完全一致で数える。`"; "` 連結文字列を分割し直して数えてはならない ── `\;` でエスケープした語（例: 語 `a; b`）が区切りと区別できず誤集計になる（`matched_terms` を `String` から `Vec<String>` に変えた理由。回帰テスト: `tests/integration/search_controller.rs::term_hits_counts_lines_per_term_in_input_order_including_zero`）。語の帰属を GUI 側で計算し直すと DP-PDF-5 と同じ「第 2 の経路」になるため、GUI は数えるだけにする。
**エスケープ**（2026-11-21 改定）: 非正規表現モードでは検索パターン・除外パターン・ファイル除外パターンの3欄とも `;` 区切りで、リテラルの `;` を検索したい場合は `\;` とエスケープする。正規表現モードでは3欄とも `;` で分割せず、入力全体を1つの正規表現として扱う（複数語は `|`。`\;` は regex クレートが元々「リテラルの `;`」として解釈するので、利用者が書けばそのまま通る）。分割・アンエスケープは `matcher::split_search_terms`（検索パターン欄。非正規表現モードで `;` が無ければ前後スペースを無加工で保持する契約を維持。正規表現モードは入力全体を無加工で1語とする）/ `split_filter_terms`（除外パターン・ファイル除外パターン欄。非正規表現モードでは `;` の有無に関わらず常に trim し、正規表現モードも trim のみで分割しない。空文字列は「フィルタなし」＝0語になる）の1箇所（共通実装 `split_and_normalize_terms`）に集約し、3欄で共有する。非正規表現モードでは `\;` を `;` にアンエスケープしてから `build_pattern` に渡す（内部で `regex::escape` されるため）。結果として正規表現モードの `matched_terms` / 語別集計は式全体の1語になる。

### XML 処理共通（OOXML / ODF）

#### DP-XML-1: **XML ユーティリティは `xml_util.rs` に集約**

**結論**: XML 処理の共通部品は `xml_util.rs` に集約する。**OOXML 共通のものを `excel/xlsx_xml.rs` に置かない**。
**壊れ方**: OOXML 共通のヘルパーを `excel/xlsx_xml.rs` に置くと、`word/ → excel/` と `powerpoint/ → excel/` という依存グラフに無い辺が実装側にだけ生まれる（実際に発生していた）。

ST_OnOff 属性判定（`wml_is_on()` — `<w:strike>` / `<w:vanish>` 共通の ON/OFF 判定）/ DrawingML 取り消し線判定（`dml_is_strike()`）/ run-level テキスト収集（`WmlRunState` / `DmlRunState`）/ テキストバッファ抽象化（`TextBuffer`: push/take/clear）/ 属性値デコード（`attr_str(value: &str)`。参照の解決規則は DP-XML-10）/ イベントループ共通化（`XmlParseHandler` trait + `run_xml_loop()`。テキストの空白は落とさない。既定実装の扱いは DP-XML-6、打ち切りの検知と戻り値は DP-XML-9、名前空間による選り分けは DP-XML-14 参照）/ 属性値収集（`collect_attr_values(xml, tag_names: &[&str], attr_name: &str)`: 指定したローカルタグ名のいずれかを持つ要素から属性値を集める汎用ヘルパー。xlsx テーブル名・スライサー名、pptx セクション名の実装で共用）/ 図形メタデータの収集（`collect_shape_attr_values(xml, tag_names, attr_name, exclude_hidden)`: 図形の名前・代替テキスト（`cNvPr` / `docPr`）専用。`mc:Fallback` の中を読まず、`exclude_hidden` のとき `hidden` の図形を除く。DP-XML-11）/ タグテキスト収集（`collect_tag_texts(xml, local_name)`）/ DrawingML の段落の抽出（`extract_dml_paragraphs()`。DP-XML-16）/ グラフテキスト抽出（`extract_chart_texts()`: DrawingML の段落 + 数値以外の `c:v`）/ SmartArt テキスト抽出（`extract_diagram_texts()`）を定義。後者4つは OOXML 共通で、xlsx / docx / pptx が使う（**Excel 固有ではないので `excel/xlsx_xml.rs` には置かない**。以前ここにあったため `word/ → excel/` と `powerpoint/ → excel/` という、上の依存グラフに無い辺が実装側にだけ存在していた）。PowerPoint 専用の `extract_pptx_comment_texts()` は `powerpoint/pptx.rs` が持つ。全フォーマット（docx/pptx/xlsx/odf）が `run_xml_loop` 経由でイベントループを共通化。ODF 固有のスタイル収集は `odf/styles.rs` が担当する（DP-XML-15）。docProps の 2 ハンドラー（`LabeledPropsHandler`・`CustomPropsHandler`）は実体参照を扱うため `run_xml_loop` で読み、トリムをハンドラー側で行う（DP-XML-8）。例外: `parse_date1904`（xlsx_xml.rs）は最初の `workbookPr` で、`is_slide_hidden`（pptx.rs）は最初に現れる要素で、それぞれ判定して打ち切るため、直接ループを維持。

#### DP-XML-2: **`RunFilter`（xml_util.rs）は run 単位のテキスト除外条件を集約する構造体**

`skip_strikethrough` / `exclude_hidden` の bool を並べて引数渡しすると取り違えても型エラーにならないため、名前付きフィールドの構造体にした。`pub`（`pub(crate)` ではない）である理由: `word::docx::extract_paragraphs()` 等が `pub fn` で統合テスト `tests/integration/docx_parser.rs`（外部クレート扱い）から呼ばれており、引数型が `pub(crate)` だと E0446（private type in public interface）になるため。`WmlRunState` 自体は `pub(crate)` のまま据え置き。`DmlRunState`（.pptx/.xlsx の DrawingML）は `RunFilter` を取らない ── DrawingML に隠し文字の概念がなく、未使用フィールドを持つだけになるため意図的に非対称。

#### DP-XML-3: **ODF `push_if_match`** (`src/odf/mod.rs`)

ODF 3パーサー共通の「trim → `HitList::highlight` → `HitList::push`」ヘルパー（DP-PARSER-21）。`pub(super)` で `odf/` サブモジュール内公開。コンテキストウィンドウ幅は ODF 慣例の 50 を使用。

#### DP-XML-4: **ODF インライン脚注の退避/復元**

`<text:note>` は `<text:p>` 内インライン要素のため、`odt.rs` のパーサーは `<text:note-body>` 開始時に、外側の段落（`odf/context.rs` の `ParagraphState`）と脚注の種別・番号、隠し段落の印を `note_frames` に積み、終了時に戻す。仕様では脚注の中に脚注は来ないが、来ても外側の段落を失わないようにスタックにしている（DP-XML-13）。脚注/文末注の区別は `<text:note text:note-class="footnote"|"endnote">` 属性で判定。`ParagraphState.itype` は `ItemType` 型。

#### DP-XML-5: **`ph_type_of` ヘルパー** (`src/powerpoint/pptx.rs`)

`<p:ph>` 要素の `type` 属性値を取り出すファイルローカル関数。`HfPlaceholderHandler` / `NonHfParagraphHandler` の計4箇所で使用。

#### DP-XML-6: **`on_general_ref` の既定実装は `on_text` へ委譲する**

**結論**: `XmlParseHandler` の `on_general_ref` の既定実装は、安全側に倒して `on_text` へ委譲する。

**壊れ方**: `quick-xml` は実体参照を `Event::Text` ではなく `Event::GeneralRef` として独立に配るため、既定を no-op にするとオーバーライドし忘れたハンドラーで `&` を含む語がコンパイルエラーにもテスト失敗にもならず静かに欠落する。実際 ODF 4 ハンドラーがこれで欠落していた。属性しか読まないハンドラーは `on_text` 自体が no-op なので影響しない。

#### DP-XML-7: **ODF 3形式の入口処理は `odf/mod.rs::search_odf_file()` に集約**

`search_odt_file` / `search_ods_file` / `search_odp_file` は、ZIP オープン → `content.xml`（必須）/ `styles.xml`（任意）読み出し → `collect_common_styles()`（DP-XML-15）、までが完全に同一だった。共通部を `search_odf_file(kind, path, criteria, limit, parse)` に寄せ、各形式は `parse` クロージャ（`(content, styles_xml, common_styles, failures, hits) -> Result<(), Truncated<()>>`）だけを渡す。ヒットは `hits`（`HitList`）に加え、`file_path`/`file_name` も `HitList` が付ける（DP-PARSER-21）。`kind` は `"ODT"` 等のエラーメッセージ用ラベルで、既存のメッセージ文言を保つために引数化した。`styles_xml` をクロージャにも渡すのは、odp だけが `collect_odp_masters_hits()` でマスタースライドを追加走査するため。スタイルの収集と `style-name` の参照は `odf/styles.rs` が持つ（DP-XML-15）。

#### DP-XML-8: **docProps のハンドラーは、要素境界ごとのまとまりで両端をトリムする**

**結論**: docProps（`core.xml`・`app.xml`・`custom.xml`）を読む `XmlParseHandler`（`zip_util.rs` の `LabeledPropsHandler`・`CustomPropsHandler`）は、`run_xml_loop`（テキストの空白を落とさない）で読み、直前の要素境界からのテキスト（`on_text` と実体参照の連なり）を `run` に溜める。`on_start` / `on_end` / `on_empty` のたびに、`run` の両端から ASCII の空白 4 文字（半角スペース・タブ・CR・LF）だけを落として `buf` に取り込む。これはリーダーの `trim_text(true)` が落とす範囲と同じで、全角空白（U+3000）や NBSP は境界では残る。最終値は `on_end` で、Unicode の空白も含めて端をトリムする。

**壊れ方**: `trim_text(true)` は、リーダーが `Text` ノードごとにトリムする。実体参照は `Event::GeneralRef` として `Text` を割る（`A &amp; B` は `A ` / `&amp;` / ` B` の 3 イベント）ので、リーダーのトリムのまま参照を拾うと `A&B` になり、空白が消える。まとまりごとにハンドラー側でトリムすると、参照・コメント・処理命令・CDATA を含まない入力の出力は従来と同じで、参照を含むまとまりは中の空白が保たれる。DP-XML-6 と組み合わせて使う（参照を `on_text` に流したうえで、トリムを境界に移す）。属性しか読まないハンドラーは、トリムの影響を受けない。

**既知の差**: コメント・処理命令のイベントは `run_xml_loop` が捨てるので、要素境界にならない（CDATA の中身は `on_text` に渡るので、テキストとしてまとまりに入る。DP-XML-10）。その隣の空白は、従来は落ちたが、まとまりに残る（例: `A <!--c--> B` は従来 `AB`、現在 `A  B`）。頻度は低く、検索への影響は小さいと見ている（実ファイルでの頻度は未確認）。

#### DP-XML-9: **XML の打ち切りは `Result<T, Truncated<T>>` で運び、パートの重要度で `absorb` と `require` を使い分ける**

**結論**: `run_xml_loop()` は `Result<(), XmlTruncated>` を返す。打ち切りは、quick-xml が `Err` を返した（`Malformed`）か、`Eof` の時点で要素の深さが 0 でない（`UnexpectedEof`）か、要素の深さが `MAX_XML_DEPTH` を超えた（`TooDeep`。DP-XML-13）こと。`Malformed` の文言は、`quick_xml::Error` の `Display` ではなく `source()`（内側のエラー）から作る。0.43 の `Display` は `ill-formed XML` のような種類だけの定型文で、食い違ったタグの名前が警告に出なくなるため。深さは `Start` で +1、`End` で −1、`Empty` は変えない。パース関数は `Result<T, Truncated<T>>` を返し、`Err` は打ち切りまでに読めた分（`partial`）と原因を運ぶ。受ける側は 2 つ。`PartFailures::absorb(part, r)` は部分結果を返し、理由を警告に記録する（DP-PARSER-16 の経路）。`require(part, r)` はファイル全体を `Err` にする。`require` を使うのは DP-PARSER-16「例外」と同じ重要パートで、xlsx の `sharedStrings.xml`・`styles.xml`・`workbook.xml`・`workbook.xml.rels`、ODF の `content.xml`、`skip_strikethrough` のときの `styles.xml`。docx・pptx の全パート、xlsx のシート・コメント・グラフなど、docProps、ODP のマスターは `absorb` で、部分結果の検索を続ける。
**開いている要素**: ハンドラーの多くは、段落やセルの終了で結果を確定する。打ち切りのときは、`run_xml_loop()` が開いている要素の `on_end` を内側から順に呼ぶので、部分結果は、開いている要素を閉じた XML を読んだ結果と同じになる。途中で切れた文字列も、読めた分まで含める。その前に `on_truncated()` を呼ぶ。途中までの値を確定してはいけないハンドラーは、ここで状態を直す（xlsx のセルの `<v>12` は `123` の途中かもしれず、別の共有文字列や数値を指すので、値にしない）。新しいハンドラーに、打ち切りのための処理は要らない。
**壊れ方**: 以前は `Eof | Err(_) => break` で打ち切りを黙って捨て、前半だけが「成功」として返った（ヒット 0 件・スキップ 0 件に見える）。quick-xml は、要素の途中で切れた入力や閉じタグの欠落を `Err` にせず `Eof` で返す（0.42.0 を実測）ので、`Err` だけを見ても検知できない。
**トレードオフ**: 整形式かどうかを確かめる別のパースは足さず、既存のループの深さカウンタだけで検知する。整形式の入力では、処理時間が増えるのはカウンタの加減算だけ。代わりに、検知できるのは構文として壊れたものに限る。
**書き方の規則**: `?` で途中で返すと、後ろの子の部分結果が通知なしで捨てられる。複数の子を呼ぶ補助関数は、`concat_partial` で全部を最後まで実行して合成し、最初の原因を返す。この `Result` を `unwrap_or_default()`・`.ok()`・`let _ =` で捨てない。型の別名（`Parsed<T>` など）にはしない: cargo-mutants は戻り値が `Result` と書かれていないと「本体を `Ok(...)` に差し替える」変異を作れず、別名にした版では 516 件中 454 件が判定不能になった。例外として、1 回の解析で複数の結果を集める関数（DP-XML-17）は、結果を構造体にまとめて返し、そのフィールドの型にだけ別名 `Partial<T>` を使う。構造体を返す関数には、別名の有無によらず `Ok(...)` に差し替える変異が作られないので、結果の取り違えや欠落は `single_pass_tests` で確かめる。clippy の `type_complexity` は、該当する署名ごとに理由つきの `#[allow]` で受けている。`run_xml_loop()` に渡すのは完全なパートで、断片を渡すと深さ ≠ 0 で終わって誤判定する（本番の呼び出し 30 か所に断片が無いことは、2026-12-07 に `rg` で確認した）。
**残る限界**: (1) 引用符なし属性・二重属性は quick-xml が `Err` にしないので検知しない。(2)(3) 実体参照・数値文字参照と CDATA の中身が捨てられていた件は、2026-12-10 に解消した（DP-XML-10）。(4) odt・ods は、`skip_strikethrough` でなければ `styles.xml` を解析しないので、壊れていても通知しない（検索で失うものは無い）。(5) 0 バイトのパートや、XML 宣言だけのパートは、深さ 0 の `Eof` で `Ok`（空の結果）になり、警告は出ない（ODF の `styles.xml` が無いとき空文字列を渡す都合もあり、空入力は打ち切りとしない）。(6) 値の途中で切れたとき、グラフの `1.5E-` と文書プロパティの数値は、途中までの文字のまま検索される。(7) 偽陽性（正しい XML を壊れていると判定すること）の確認は、`tests/fixtures/` の docx・xlsx・pptx の 50 ファイルを 2 つの条件で通して 0 件だった。ODF の実ファイルはリポジトリに無く、合成した ZIP のテストだけ。
**回帰テスト**: `xml_util.rs` の `truncation_tests`（契約。表駆動）、`zip_util.rs` の `truncation_failure_tests`（`absorb` / `require`）と `doc_props_truncation_tests`、各形式（`xlsx.rs`・`docx.rs`・`pptx.rs`・`odf/`）の `truncation_tests`。

#### DP-XML-10: **参照は解決できたものだけ文字に戻し、それ以外は原文のまま残す（本文も属性も同じ規則）**

**結論**: 本文の `Event::GeneralRef` は `zip_util::resolve_ref()` で文字列にする。定義済みの 5 実体は対応する文字に、数値文字参照（`&#12354;`・`&#x3042;`）は文字に戻す。ただし、XML 1.0 で不正な C0 制御文字（U+0001〜U+001F のうち `\t` `\n` `\r` 以外）になる参照と、解決に失敗する参照（`&#0;`・桁あふれ・`&#xZZ;`）、未定義の実体参照（`&foo;`）は、原文（`&…;`）のまま返す。CDATA（`Event::CData`）の中身は `on_text` に渡す。属性の値を読む `xml_util::attr_str()` も、値の中の `&名前;` をそれぞれ `resolve_ref()` に通し、`;` で閉じない `&` はそのまま残す。シート名・カスタムプロパティの項目名・`.rels` の属性は `attr_str_single_line()` で読み、値に直接書かれた改行とタブも空白に直す（XML の属性値の正規化と同じ）。例外は `StrikeXfHandler` の `fontId`・`applyFont` で、`normalized_value()` で読む（数値と真偽値なので、原文を残しても結果は変わらない）。
**壊れ方**: 以前は `resolve_ref()` が定義済みの 5 つしか解決せず、それ以外の参照を捨てていた（`東京&#12354;大阪` は `東京大阪` として検索された）。CDATA は `_ => {}` で捨てていた。`attr_str()` は `quick_xml::escape::unescape()` の失敗を `unwrap_or_default()` で潰していたので、未定義の参照や裸の `&` が 1 つあると、代替テキストなどの値全体が空になった。シート名などは `Attribute::normalized_value()` の失敗を同じように潰していたので、カスタムプロパティは項目ごと警告なしに検索から漏れ、シート名は「シート1」になり、参照先が空になったシートは読まれなかった。
**理由**: 原文のまま残すと、テキストが消えず、前後の文字もつながらない。C0 制御文字を戻さないのは、`\x01` `\x02` が検索結果のマッチマーカー（「主要な型・構造体」）と衝突するため。参照経由のものはここで原文のまま残す。XML に生で書かれた制御文字は、Text・CDATA のどちらでもそのまま抽出テキストに入る（quick-xml の Reader は文字を検証しない）ので、マッチと結果の出口で置き換える（DP-PARSER-7）。本文と属性で規則を分けないのは、片方だけ直すと同じ取りこぼしが残るため（判定は `resolve_ref()` の 1 か所）。
**回帰テスト**: `xml_util.rs` の `run_xml_loop_resolves_*`・`run_xml_loop_keeps_*`・`run_xml_loop_delivers_cdata_as_text`・`attr_str_resolves_references_like_body_text`、`xlsx_xml.rs` の `sheet_name_whitespace_is_normalized`、`zip_util.rs` の `parse_rels_normalizes_whitespace_in_target`・`parse_custom_props_normalizes_whitespace_in_name`、`tests/integration/xml_references.rs`。

#### DP-XML-11: **図形の名前・代替テキストは `mc:Fallback` の中を読まず、`exclude_hidden` のときは `hidden` の図形を除く**（`xml_util.rs::CollectShapeAttrValuesHandler`）

**結論**: 図形の名前（`name`）と代替テキスト（`descr`）を `cNvPr` / `docPr` から集める xlsx・docx・pptx の 6 か所は、汎用の `collect_attr_values` ではなく `CollectShapeAttrValuesHandler` を使う（docx と pptx は `Tee` の中で直接、xlsx は `collect_shape_attr_values()` から。DP-XML-17）。判定はハンドラーに書く。(1) `mc:Fallback` の内側にある要素は集めず、`mc:Choice` 側だけを読む。(2) `exclude_hidden` が真のとき、`hidden="1"` または `hidden="true"` の要素は集めない。偽のときは `hidden` を見ない。
**壊れ方**: 汎用の `collect_attr_values` はタグ名と属性名しか見ない。`mc:Choice` と `mc:Fallback` の両方に同じ図形があると同じ名前が 2 回ヒットし、`hidden` の図形も `exclude_hidden` の ON で除外されなかった。
**理由**: 汎用関数に判定を足すと、表名・スライサー名・セクション名の用途にも影響が及ぶので、図形専用のハンドラーに分けた（2026-12-15 ユーザー決定）。Fallback は入れ子の深さで数える。自己閉じの `<mc:Fallback/>` は中身がないので深さを変えない。
**残る限界**: (1) 判定は各図形自身の `hidden` 属性だけで、非表示にしたグループの中の図形は、図形自身に `hidden` が付いていなければ除外されない。(2) docx の `w:del`（変更履歴で削除）内の `docPr` は除外しない。(3) 実ファイルでの再現は未確認。`tests/fixtures/GIF/` の Office ファイルには、Fallback 内の名前付き図形も `hidden="1"` の図形も無く、テストは合成 XML による。
**回帰テスト**: `xml_util.rs` の `collect_shape_attr_values_*`、`xlsx.rs`・`docx.rs`・`pptx.rs` の `truncation_tests` 内 `shape_name_and_alt_text_in_fallback_are_not_duplicated`・`hidden_shape_is_excluded_only_when_exclude_hidden_is_set`。

#### DP-XML-12: **ファイルに書かれた個数や要素の繰り返しで、出力を入力より桁違いに大きくさせない**（`xml_util.rs::WmlRunState`・`DmlRunState` / `odf/mod.rs::push_spaces`）

**結論**: (1) 終了タグで文字列を確定する処理は、対応する開始タグを受け付けたとき（`in_t` などのフラグが立っているとき）だけ行い、バッファは複製せずに取り出して空にする。(2) ODF の `<text:s text:c="N"/>` は、1 要素あたり `MAX_SPACES_PER_ELEMENT`（100 個）で切り詰める。
**壊れ方**: 展開サイズの上限（S-2）は入力の大きさしか抑えない。(1) 以前は `</t>` のたびにバッファの複製を返していたので、段落の外に `<t></t>` を並べると、直前の長い文字列がその数だけ追加された。(2) 以前は `text:c` の値をそのまま使っていたので、1KB 未満の .odt でメモリの確保に失敗した。確保の失敗はプロセスの異常終了になり、ファイルごとのスレッド分離やタイムアウトでは止められない。
**トレードオフ**: ODF で 100 個を超える空白を 1 要素で表している箇所は、100 個として照合・表示する。上限を 100 個にしたのは、要素は接頭辞を省いても（`<s c="100"/>`）12 バイト要り、`content.xml` の上限 50MB いっぱいに並べても展開後が約 440MB に収まるため（計算値）。
**回帰テスト**: `xml_util.rs` の `*_run_state_ignores_end_tag_without_accepted_start`・`stray_*`、`docx.rs`・`xlsx_xml.rs` の `stray_*`・`nested_*`（フィールドコードは `nested_instr_text_does_not_repeat_field_code`）、`odf/` の `push_spaces_follows_text_c_up_to_limit`・`*_text_s_count_is_capped*`。

#### DP-XML-13: **空要素は「開始 + 終了」として扱い、入れ子では外側の状態を退避する**（`xml_util.rs::XmlParseHandler::on_empty`・`MAX_XML_DEPTH`）

**結論**: (1) `on_empty` の既定実装は `on_start` と `on_end` を続けて呼び、`<x/>` と `<x></x>` の結果を一致させる。上書きは、結果を変える理由があるハンドラーだけがする。(2) 段落・run・スライド・脚注のように入れ子になりうる要素は、開始で外側の状態をスタックに積み、終了で戻す（`docx.rs::ParagraphHandler`、`WmlRunState`、`odp.rs::PageState`、`odt.rs::NoteFrame`、`odf/context.rs::StrikeStack`）。`WmlRunState` は `<w:txbxContent>`・`<w:rPrChange>`・`<m:ctrlPr>` でも退避し、テキストボックスの中の書式（段落記号・コンテンツコントロール・数式など、run 以外が持つものを含む）、変更前の書式、数式の制御文字の書式を、外側の run の書式として読まない。ods・odt のセルの中の表は退避せず、行とセルを数えないで、文字を外側のセルのものとする。(3) 要素の深さが `MAX_XML_DEPTH`（10,000 段）を超えたら `XmlTruncated::TooDeep` で打ち切る。
**壊れ方**: (1) 以前は `on_empty` から開始の処理だけに転送していたので、空要素で立てた状態が戻らず、後ろの内容が通知なしに検索から漏れた（`<v/>` の後のインライン文字列、`<w:tbl/>` の後の本文）。`<si/>`・`<font/>` は番号に数えられず、共有文字列と取り消し線の判定が 1 つずれた。(2) 以前は中の段落が外側の段落の状態を上書きし、docx でテキストボックスを含む段落の本文が丸ごと漏れた。(3) スタックの深さに上限がないと、`<p><p><p>…` のような細工で入力の何十倍ものメモリを使う。
**上書きしているもの**: `docx.rs::TrackedDeletionHandler` は空要素を無視する（段落記号の削除を表す `<w:del/>` が削除範囲の中にあると、範囲がそこで終わるため）。ODF の本文ハンドラーは `<text:p/>`・`<text:h/>`・`<text:span/>`・`<text:hidden-text/>` を無視する（`odf/mod.rs::ignores_empty_element`。`<text:p/>`・`<text:h/>` は「段落 N」の番号を変えないため。`<text:span/>` は中身がなく結果に影響しないため。`<text:hidden-text/>` は、終了の処理がどの要素のものかを見ないので、隠しテキストの除外が途中で解けるため）。docProps の 2 ハンドラーは DP-XML-8。
**残る限界**: (1) docx の段落はテキストボックスの段落を先に数えるので、テキストボックスを含む段落の番号は、中の段落より後になる。(2) スキーマにない位置の同名の要素（セルの中のセルなど）は、ハンドラーの手前で落とす（DP-XML-14）。落とす組み合わせの表にない要素の入れ子は、外側の要素が閉じたとみなし、後ろの内容が通知なしに漏れる。
**回帰テスト**: `tests/integration/nesting_and_empty_elements.rs`、`xml_util.rs` の `run_xml_loop_stops_beyond_max_depth`・`wml_run_state_restores_outer_run_after_nested_run`。

#### DP-XML-14: **扱わない名前空間のものと、親子関係のおかしい要素は、ハンドラーに渡す前に落とす**（`xml_ns.rs::FilteringReader`）

**結論**: ハンドラーはローカル名（`local_name()`）で要素と属性を見分けるので、その手前の `xml_ns.rs` が次の 3 つを落とす。
- 要素の名前空間が宣言されていて、そのパートで扱わないものと、その名前空間が定義していない名前のもの（`<a:si/>`・`<wps:p>` など）: 開始と終了（空要素も）と、直下の文字・CDATA・実体参照。子要素は渡す（`wpc` のように、中に本文があるため）。
- 属性: ローカル名がパーサーの読む属性（`is_read_attribute`）と重なり、かつ `xmlns:*` の宣言か、接頭辞の名前空間とローカル名の組が扱うものでないもの。扱う組は、WordprocessingML の `val`・`fldCharType`、relationships の `id`、ODF の属性（根が ODF か分からないパートに限る）。ODF の要素では、要素と同じ名前空間の属性だけを扱う。例外は `style:drawing-page-properties` の `presentation:visibility` と、`style:table-properties` の `table:display` の 2 つ（どちらも ODF 1.3 のスキーマが、要素と違う名前空間の属性を定めている）。参照の `draw:style-name` を読むので、drawing の名前空間も ODF の属性の名前空間に含める。正規のものが接頭辞を持つ属性は、接頭辞のないものも落とす（WordprocessingML の `strike`・`dstrike`・`vanish` の `val` と `fldChar` の `fldCharType`、SpreadsheetML の `sheet` の `id`、ODF の属性すべて）。落とすものがあるときだけ要素を作り直す。
- 親子関係のおかしい要素: 開始から終了まで、中身ごと。

宣言のない接頭辞の要素と属性は渡す。名前空間のない要素（既定の名前空間の宣言がないか、`xmlns=""` で取り消したもの）は、根の形式が決まるパートで、パーサーが読む名前のときだけ、扱わない名前空間の要素と同じように落とす。`run_xml_loop` のほか、直接ループを持つ `parse_date1904` と `is_slide_hidden` も同じ `FilteringReader` を使う。深さ（DP-XML-13）と名前空間の解決のエラーは、落とす範囲でも検出する。名前空間の解決の失敗（束縛が同時に 128 を超える、予約された接頭辞の宣言など）は、XML の構文エラーと同じ打ち切りにする（DP-XML-9）。落としたことは通知しない。
**形式の決め方**: 名前空間の一覧は Word（WordprocessingML、wps、wpg、wordprocessingDrawing）、Excel（SpreadsheetML、x14、xm、threadedcomments）、PowerPoint（PresentationML、p14）、ODF、パッケージ（rels、content types、docProps、秘密度ラベル）、共通（その他）に分ける。パートの根の要素の名前空間で形式を決め、共通以外の名前空間は、根の形式と一致するときだけ扱う（属性も同じ）。根が共通の名前空間（図形・グラフなど）なら、どの形式の名前空間も扱わない。根が一覧にない名前空間のときは全部を扱う。
**名前の規則**（表は `xml_ns.rs::vocabulary_of` が正）: パーサーが読む要素の名前（`is_read_element`）は、その名前空間が定義しているときだけ扱う。読まない名前の要素は、名前空間が扱うものなら今までどおり渡す。WordprocessingML と SpreadsheetML は `Fallback` のほかをすべて許し、パッケージの名前空間はすべて許す。根の形式による制限が 2 つある。
- 根が Excel・パッケージ・ODF のパートでは、共通の名前空間のうち、読む名前を扱うのは `mc` だけ。ハンドラーが `a:t` や `a:p` を自分の形式の文字や段落として読むのを防ぐ。
- 根が Word のパートでは、DrawingML の `rPr`・`tbl`・`tr`・`tc` を扱わない。`a:p` は描画キャンバスに正規に現れるので扱う。

**構造の規則**（表は `xml_ns.rs::rule` が正）: Word・Excel・その他（PowerPoint、根が共通か一覧にない名前空間）の 3 組を持つ。根が ODF のパートと、根に名前空間がないパート（Office の文書ではない）には使わず、直下の文字も落とさない。
- 表にある要素と「壁」（扱わない名前空間の要素と、ローカル名が `ext` の要素）だけをスタックに積み、要素の開始で、一番近い祖先が条件に当てはまれば落とす。表にない要素は無いものとして扱うので、知らない親の下にあるだけでは落とさない。
- 壁を条件に持つ規則（Excel の多くの要素、`rPr`、Word の取り消し線と非表示とフィールドの区切り）は、壁も含めて一番近い祖先を見る。扱わない名前空間の要素の中の行・セル・書式を、外側のものにしないため。列の非表示（`col`）と日付の基準（`workbookPr`）のように、内容を持たず指定だけで結果を変える要素もここに入る。
- 壁を条件に持たない規則（Word の文字・表、段落、コメント、`ext` の中に正規に現れる x14 の要素など）は、壁を飛ばして見る。壁で止めると、`<a:p><x:z><a:p/></x:z>` のように包むだけで規則をすり抜けるため。スタックの各要素が「壁でない一番近い種類」を持つので、さかのぼらず一定の時間で判定する。
- 文字だけを持つ要素（`kind::TEXT_ONLY`。`t`・`v`・`f` など）の中では、表にない要素も、名前空間を問わず中身ごと落とす。渡すと、中の文字が外側の文字に混ざり、語が分断されるため。
- `f` は壁を飛ばすが、一番近い祖先がセルのときだけは、壁を挟んでいれば落とす（x14 の `xm:f` は条件付き書式と入力規則の中にあり、セルの中にはない）。
- `dgm:t`（SmartArt）は `a:p` を持つので、`t` の条件は適用するが、祖先としては積まない。

**表に要素を足すときの注意**: (1) 正規の親を確かめ、実ファイルで落ちないことを確かめる。(2) 足した種類を、ほかの要素の条件にも足すかを確かめる（足さないと、間に挟むだけで規則をすり抜ける）。Excel の条件は「正規の親以外はすべて落とす」と書いているので、自動で足される。(3) x14 のように `ext` の中に正規に現れる要素は、壁を数えない。
**壊れ方**: ローカル名だけで見分けていたときは、画面に見えている内容を、同じ名前の属性（`<c … xmlns:t="urn:x">` でセルの型が変わる）や要素（段落の中の `<x:p/>`、セルの中の `<c/>` で段落やセルが終わる）で検索から漏らせた。
**理由**: (1) 一覧は URI の完全一致で比べる。前方一致にすると、似た URI を作れば通る。宣言の値は原文のまま得られるので、`&` を含むときは参照を解決してから比べる（正規の URI を `m&#97;in` のように書いて読み飛ばさせないため）。(2) 宣言のない接頭辞は、名前空間を解決する XML としては不正だが、今まで読めていたので落とさない。(3) `mc:Ignorable` は結果に使わない。指定されていても Office が表示する要素（`wpc`・`a14`・`p188`）があるので中身を捨てられず、指定がなくても同じ漏れが起きるため。(4) 一覧が全形式で共通だと、xlsx の中で WordprocessingML を `x` に割り当てた `<x:c/>` や `x:hidden="1"` が落とされない。
**新しい要素・接頭辞付きの属性を読むとき**: その名前空間が、読むパートの形式の一覧か共通の一覧にあるかを確かめる。なければ、実ファイルでも黙って読み飛ばされる。要素の名前は `is_read_element` と `vocabulary_of` の両方に足す（前者に足し忘れると、別の名前空間の同じ名前の要素を区別しない。後者だけ足し忘れると、正規の要素を読み飛ばす）。ODF の属性で、要素と名前空間が違うものは、`keeps_attribute` の例外にも足す。属性は、名前を `is_read_attribute` にも、名前空間と名前の組を `keeps_attribute` にも足す（`is_read_attribute` に足し忘れると、同じ名前の別の名前空間の属性を区別しない）。テストの入力に架空の URI（`xmlns:w="w"` など）を書いても同じになる。
**性能**: `quick_xml::NsReader` は全要素で属性を走査するので使わず、宣言のある要素でだけ束縛を積み下ろしする。`NamespaceResolver` は束縛の数の上限などのエラーの検出に使う。一覧との照合は宣言を読んだときに 1 回だけ行い、結果を接頭辞と一緒に持つ。要素を読むたびに URI を照合すると、長い URI を宣言しておくだけで、処理時間が URI の長さと要素の数の積になるため。読まない名前の属性を落とさないのは、`xml:space`・`w14:paraId` のように多くの要素に付く属性のたびに要素を作り直すと、docx の検索時間が 2 倍を超えたため。
**残る限界**: (1) `mc:AlternateContent` は、選ばれない `mc:Choice` の中身も読む。正規の位置の要素（`rPr` の中の `w:strike` など）を `Choice` に置くと、表示されない指定が効く。(2) 表にない要素の入れ子は防げない（docx の削除範囲 `w:del` の中の `w:del`、テキストボックスの中の `wps:txbx`、グラフの `c:v` の中の `c:v`）。(3) 扱わない名前空間の要素の中の子要素は、壁を条件に持たない規則の要素（Word と PowerPoint の本文など）なら読むので、Office が無視する要素の中の文字も検索にかかる。逆に、xlsx の行・セル・共有文字列は読まない。`mc:ProcessContent` に挙げた要素で行やセルを包むと、仕様では中身が表示されるはずだが、検索から漏れる（`ProcessContent` を読まずに中身を渡すと、包むだけでセルを終わらせる細工が通るため）。(4) 新しい版の Office が、新しい名前空間の要素の直下に書いた文字は検索しない。(5) 図形を `<p:sp>` や `<a:sp>` で丸ごと包むと、中の文字が漏れる（図形の中の図形を落とすため。段落を `<a:p>` で包むのと同じ）。

#### DP-XLSX-1: **`CellContext`（excel/xlsx_xml.rs）はセル単位のスキップ判定を集約する構造体**

**結論**: `ParseSheetCellsHandler` と `ParseCellFormulasHandler` で同一の「どのセルを飛ばすか」の判断を `CellContext` に集約する。`handle_start()` の `bool` は**共通部分を処理したかを呼び出し側に伝える**ための戻り値。

`ParseSheetCellsHandler`（セル値）と `ParseCellFormulasHandler`（数式）は収集する中身が違うだけで、「どのセルを飛ばすか」の判断材料（非表示行/列・取り消し線スタイル）は同一。`<col>` / `<row>` / `<c>` の解釈と `should_skip_cell()` をここに集約する。`handle_start()` が `bool` を返すのは、**共通部分を処理したかどうかを呼び出し側に伝えるため**で、`<c>` のときだけ各ハンドラーが自分の収集バッファ（`value_buf` / `formula_buf`）をリセットする。

#### DP-XLSX-2: **`on_empty` を共有しない規則は廃止した**（欠番ではなく廃止の記録。ID は再利用しない）

かつては、空要素で終了が来ないため、`<f t="shared" si="N"/>` で `in_f` を立てないように `ParseCellFormulasHandler` の `on_empty` を開始の処理と分けていた。空要素で終了も呼ぶようにした（DP-XML-13）ので、分ける理由がなくなった。回帰テストは残している: `parse_cell_formulas_shared_formula_ref_does_not_leak_value` / `empty_v_element_does_not_leak_following_formula_text`。

#### DP-XLSX-3: **inlineStr は `WmlRunState` に委譲し `</c>` でセル単位に push する**

**結論**: inlineStr は `WmlRunState` に委譲し `</c>` でセル単位に push する。sharedStrings が `</si>` で連結するのと粒度を揃える。
**壊れ方**: 粒度がずれると、同じ見た目のセルでも格納方式次第で run をまたぐ語がヒットしなくなる。

sharedStrings が `</si>` で run を連結するのと粒度を揃えないと、同じ見た目のセルでも格納方式次第で run をまたぐ語がヒットしなくなるため（run 単位の取り消し線除外もこれで揃う）。run コンテナの判定に `<is>` ではなく `in_c` を使うのは、`<is>` を省く生成系があっても取りこぼさないため。

#### DP-XLSX-4: **ふりがな（`<rPh>`）は検索対象から除外する（xlsx の sharedStrings / inlineStr 共通）**

**結論**: ふりがな `<rPh>` は検索対象から除外する（sharedStrings / inlineStr 共通）。
**壊れ方**: 素朴に拾うと「経費」＋「ケイヒ」→ `"経費ケイヒ"` と連結され、表示テキストが壊れ、基底文字列と読みをまたぐ誤マッチが起きる。フラグは `</rPh>` で戻す。空要素 `<rPh/>` でも終了が呼ばれることに依存する（DP-XML-13）。
**回帰テスト**: `parse_shared_strings_empty_phonetic_element_keeps_base_text` / `xlsx_*_phonetic_boundary_is_not_matched`
**関連**: コメント本文へ広げない判断は DP-XLSX-6。

`<si>` と `<is>` は同じ `CT_Rst` 型で、本文の後に `<rPh sb=".." eb=".."><t>ケイヒ</t></rPh>` と `<phoneticPr/>` を持てる。ふりがなも本文と同じ `<t>` を使うため、素朴に拾うと「経費」＋「ケイヒ」→ `"経費ケイヒ"` と連結される。**除外を選んだ判断**: (1) `full_value` / `highlighted` は UI・CSV に出るため表示テキストが壊れる、(2) 基底文字列と読みをまたぐ誤マッチが起きる（`"経費ケイヒ"` に対する `"費ケ"` 等）、(3) ふりがなは IME 変換時の自動生成で本文の著述内容ではない、(4) 読み側の再現率は失っても本文でヒットするため回復可能だが誤マッチは回復不能。calamine の xlsx リーダーも `is_phonetic_text` フラグで同じ除外をしている（`calamine/src/xlsx/mod.rs`）。本プロジェクトが `.xls` で使う BIFF リーダーは別実装だが、ふりがなを含む ExtRst ブロックを読み飛ばす（`calamine/src/xls.rs`）ため、結果として `.xls` 側とも挙動が揃う。**採らなかった選択肢**: ふりがなを別 `ItemType` として出す（コメント・名前付き範囲と同じ形）。本文を汚さず読み側の再現率も保てるが、需要が観測されておらず `<rPh>` の実ファイル出力形式も未検証のため現時点では採らない。回帰テスト: `parse_shared_strings_empty_phonetic_element_keeps_base_text` / `inline_string_empty_phonetic_element_keeps_base_text`、誤マッチ側は `tests/integration/office_integration.rs` の `xlsx_*_phonetic_boundary_is_not_matched`。

#### DP-XLSX-5: **ヘッダー/フッターは書式コードを除き、左・中央・右の区画ごとに照合する**（`excel/xlsx_xml.rs::split_hf_sections` / `excel/xlsx.rs`）

**結論**: `HfTextHandlers` が集めた生の文字列を `split_hf_sections()` で `&L`/`&C`/`&R` の区画に分け、区画ごとに照合して別の結果にする（location は `ヘッダー(左)`、`フッター(偶数ページ・中央)` など）。書式コードは取り除き、印刷時に値が入るフィールドは Excel のヘッダー編集画面に倣った表記にする（`&P`→`&[ページ番号]`、`&N`→`&[総ページ数]`、`&D`→`&[日付]`、`&T`→`&[時刻]`、`&Z`→`&[パス]`、`&F`→`&[ファイル名]`、`&A`→`&[シート名]`、`&G`→`&[図]`。`&+`/`&-` は `+`/`-`）。区画とフィールドの扱いはユーザー決定（2026-10-12）。
**壊れ方**: 生の文字列で照合すると、語の途中に入った書式コード（一部だけ太字にした `機&B密`、フォント指定の `&"ＭＳ ゴシック,太字"`、サイズの `&12`）で語が分断され、**その語がヒットしない**。以前はこの状態で、制御コードが見えるだけの問題として扱っていた。
コードの一覧は ISO/IEC 29500-1 の evenHeader（§18.3.1.39）の本文（Microsoft Learn の `DocumentFormat.OpenXml.Spreadsheet.EvenHeader` の Remarks に転載）による。同じ区画のマーカーが繰り返されたときは出現順に連結する（同節の規定）。取り除くのは装飾（`&B &I &U &E &S &X &Y &O &H`）、`&"フォント名,種類"`、`&数字`（フォントサイズ）、`&K`＋色。
**未検証の限界**（仕様に無い扱いを含む）: (1) 区画マーカーより前の文字列は中央とみなす（仕様に記述なし）。(2) `&&` は文字の `&` にする（仕様の一覧に無い。Microsoft のサポート記事「ワークシートのヘッダーとフッター」（https://support.microsoft.com/ja-JP/excel/headers-and-footers-in-a-worksheet）に、`&` を 1 つ入れるには 2 つ続けて入力するとある。保存形式でも同じ書き方になるかは実ファイルで未確認）。(3) `&K` のテーマ色は仕様上 `TTSNN` の 5 文字だが、符号の後の数字を 3 桁まで読む（3 桁で書く実ファイルは未確認）。(4) `&数字` は続く数字をすべてサイズとして読むので、サイズの直後に数字で始まる本文があると先頭の数字が落ちる。(5) `ST_Xstring` のエスケープ（`_x000A_` など）は復号しない（セル値の経路も同じ）。(6) 閉じない `&"` は残りをすべてフォント名として読み飛ばすので、それ以降の本文は照合されない（壊れたファイルの扱い）。(7) Excel の画面表記（`&[ページ番号]` など）は日本語版 Excel の表示との突き合わせ未実施（(2) の Microsoft の記事には表記の一覧が無い。第三者の解説記事 https://www.choge-blog.com/programming/excel-edit-header/ を Web 検索の要約で見た範囲では `&[ページ番号]` `&[シート名]` `&[パス]` `&[ファイル名]` の 4 つが一致した。記事本文は取得しておらず、残りは照合していない。2026-10-13 時点で開発環境に Excel が無い）。実ファイルで確認したのは GIF fixture の `&L&28GIFコアデータモデル　&A` の 1 種類だけ。
並び順: 結果テーブルの並べ替えでは、場所の表示名をそのまま比べると 中(U+4E2D) < 右(U+53F3) < 左(U+5DE6)、フ < ヘ、偶 < 左 の文字列順になる。そこで `app_logic.rs::key_part` が、`HeaderFooter` の場所を `excel/xlsx.rs::hf_location_rank` の番号に置き換える。番号はヘッダー → フッター、通常 → 偶数 → 最初のページ、左 → 中央 → 右の順に付ける。表示名を作る `hf_location_label` と番号を求める処理は同じ定数表から作るので、両者は食い違わない。表示名が一致しない場所（docx の `HeaderFooter` など）は従来どおり文字列順にする（ユーザー決定 2026-10-12: 結果に並び順のフィールドを足す案は、組み立て箇所が 45 あるため採らなかった）。
**回帰テスト**: `app_logic::tests::test_sort_keys_xlsx_header_footer_follows_the_page_layout_order`、`excel::xlsx_xml::tests::split_hf_sections_*`（9 本。区画マーカー無し・未知のコード・色の桁数・閉じない `&"` の境界を含む）、`tests/integration/extraction_coverage.rs` の `xlsx_header_footer_word_split_by_formatting_code_is_found_per_section`、実ファイルの `gif_realworld::gif_xlsx_header_hides_formatting_codes_and_names_its_section`（ignored）。

#### DP-XLSX-6: **ふりがな（`<rPh>`）の除外はコメント（`xl/comments*.xml`）の `<text>` では対応しない**

**結論**: ふりがな除外（DP-XLSX-4）はセル値の経路だけに適用し、コメント本文には広げない。
**トレードオフ**: Excel 以外の生成系（openpyxl / LibreOffice / 業務システム）が `<rPh>` を書けば、コメント本文に読みが連結されて `full_value` に混入する（セル値経路と非対称になる）。実ファイルで観測されたら `in_rph` パターンをコメント経路にも広げる（実質3行＋テスト1件）。
**関連**: セル値側の除外は DP-XLSX-4。

`<text>` も（`<si>` / `<is>` と同じく）`CT_Rst` 型なのでスキーマ上は `<rPh>` を持てるが（ECMA-376 の `CT_Comment/text`。原文は未確認だが、既存フィクスチャの `<text><r><t>…</t></r></text>` という rich-run 構造と整合）、`ParseCommentsXmlHandler` は除外処理を持たない。**根拠（Microsoft Learn の Excel VBA リファレンスで逐語確認済み）**: ふりがな API はいずれもセルを対象に案内されている ── `Phonetic` オブジェクトは "Contains information about a specific phonetic text string **in a cell**"（`excel.phonetic`）、`Phonetics` コレクションは `Range` のプロパティ（`excel.range.phonetics`）、`Characters.PhoneticCharacters` は "use the Add method of the Phonetics collection to add phonetic information **to a cell**" と案内する（`excel.characters.phoneticcharacters`）。`Comment` オブジェクトのメンバーは `Delete` / `Next` / `Previous` / `Text` と `Application` / `Author` / `Creator` / `Parent` / `Shape` / `Visible` のみで、ふりがな関連は存在しない（`excel.comment`）。つまり**コメント本文にふりがなを付ける手順は文書化されていない**。ただし「Excel は書き出さない」と断定はしない: (1) `PhoneticCharacters` 自体は（非推奨ながら）文書化された付与手段であり、`Comment.Shape.TextFrame.Characters` から `Excel.Characters` に到達しうる。この経路が実際に無効かは未実測、(2) 実 Excel の出力そのものも未確認（この環境に Excel が無く COM 検証不可: `REGDB_E_CLASSNOTREG`）。**残るリスクと帰結**: 入力は Excel 以外（openpyxl / LibreOffice / 業務システム）もあり、それらが `<rPh>` を書けばコメント本文に読みが連結されて `full_value` に混入する（セル値経路と非対称になる）。実ファイルで観測されたら `in_rph` パターンをコメント経路にも広げる（実質3行＋テスト1件）。**スレッドコメントは構造上対象外**: `xl/threadedComments/*.xml` の `CT_ThreadedComment/text` は `x:ST_Xstring`（単純型）で、リッチテキスト構造自体を持てない（[MS-XLSX] threadedcomments スキーマで確認済み）。

#### DP-XLSX-7: **xlsx の `pivotCache` は対応を見送る（対応済みのセル検索と重複ヒットになるため）**

**結論**: `xl/pivotCache/` のピボットテーブルキャッシュデータは検索対象に追加しない（理由・回避策は `docs/KNOWN_LIMITATIONS.md`「xlsx の `pivotCache`（ピボットテーブルのキャッシュデータ）は未対応」）。
**トレードオフ**: ピボットキャッシュは基本的に元ワークシートのセル値の複製であり、対応済みの「ワークシート上のセルの検索」と重複ヒットになる可能性が高い（再検討条件は `docs/KNOWN_LIMITATIONS.md`「xlsx の `pivotCache`（ピボットテーブルのキャッシュデータ）は未対応」参照）。

手元の実 fixture（`tests/fixtures/GIF/` の xlsx 5件）には `xl/pivotCache/` が1件も存在せず、実データなしに設計すると憶測実装になるため見送っていた。2026-09-14 に LibreOffice core の qa fixture（`tests/fixtures/external_corpus/libreoffice/sc_PivotTable_CachedDefinitionAndDataInSync.xlsx`。出典・ライセンス・取得方法は `docs/TESTING.md`「外部OSS実ファイル fixture（external_corpus/）」参照）で実ファイルを確保し、中身を確認した。その結果、`cacheSource` は `worksheetSource ref="A1:K5" sheet="Sheet1"` を指しており、`cacheField` のフィールド名（`"A"`〜`"K"`）は由来ワークシートの見出しセルと同一だった。`pivotCacheRecords1.xml` の各レコードは、11フィールド中10個が直接の数値（`<n v="..."/>`）である。残る1個も `<x v="0"/>`/`<x v="1"/>` という形で `cacheField name="K"` の `sharedItems`（`<n v="1"/><n v="2"/>`、これも数値）へのインデックス参照にすぎない。いずれの経路でも文字列は登場しない。この実データ確認（2026-09-14）をもって、対応見送りを判断した。

#### DP-XLSX-8: **共有文字列はセルの間で共有し、本文はヒットしたときだけ複製する**（`excel/xlsx_xml.rs::SheetCell`）

**結論**: 共有文字列テーブルと `SheetCell.text` は `Rc<str>` で本文を共有し、照合も借用で行う（`date_text::cell_texts` は `Cow` を返す）。本文を複製するのはヒットしたセルの `full_value` を作るときだけで、複製する前に 1 ファイルのヒットの合計の上限を判定する（DP-PARSER-21）。
**壊れ方**: 以前はセルごとに複製し、シート全体の分をためてから照合していた。S-2 はパートごとの大きさしか抑えないので、約 49MB の共有文字列 1 つを多数のセルから参照すると「セル数 × 文字列長」のメモリを使った。
**トレードオフ**: `full_value` も共有すればヒットのメモリは増えないが、`MatchResult` を使う GUI・CSV・後判定まで型の変更が及ぶので見送った。
**残る限界**: 照合の一時メモリと時間は抑えていない。長い共有文字列を多数のセルが参照すると、上限に達するまでは、セルごとに文字列全体を照合する。
**回帰テスト**: `xlsx_xml.rs` の `cells_referring_to_the_same_shared_string_share_one_allocation`。

#### DP-XLSX-9: **番号や名前を省いた行・セル・シートも検索する**（`excel/xlsx_xml.rs::CellContext` / `excel/xlsx.rs`）

**結論**: (1) `r` がない、または数値でない `<row>` は、直前の行番号 + 1（最初は 1）とする。`r` がない、または `B3` の形でない `<c>` は、直前のセルの次の列（行の最初は A）とし、場所の表示にもその番地を使う。非表示の行・列の判定も、この番号で行う。番号の加算は飽和させる。(2) シート名が空のシートは、workbook.xml での順番（1 始まり）を使って `シートN` と表示する。この名前はシート名の検索の対象にしない。
**壊れ方**: 番号のない行はすべて 0 行目とされ、非表示の行が 1 つあると、他の番号のない行も「非表示を除く」で漏れた。番号のないセルは場所が空になった。名前が空のシートは、中身が丸ごと検索されなかった。
**残る限界**: `name` 属性そのものがない `<sheet>` は、今までどおりシートとして扱わない。
**回帰テスト**: `tests/integration/attributes_and_namespaces.rs` の `xlsx_*`。

#### DP-XML-15: **ODF の取り消し線と非表示は、本文を読みながら集めたスタイルから引く**（`odf/styles.rs::Styles`）

**結論**: ODF 1.3 では、取り消し線は `style:text-properties` の `text-line-through-style` / `-type`、非表示スライドは `style:drawing-page-properties` の `presentation:visibility="hidden"`、非表示シートは `style:table-properties` の `table:display="false"` に書き、本文は `style-name` でスタイルを指す。`office:automatic-styles` と `office:styles` の `style:style` を、family（`text`・`paragraph`・`table-cell`・`drawing-page`・`table`）と名前の組で集める。取り消し線は `text`・`paragraph`・`table-cell` のスタイルから読む。`paragraph` と `table-cell` は、取り消し線を除くときだけ集める。取り消し線は、指定のある属性がすべて線を引く値なら線あり、それ以外の値があれば線なし。同じ置き場所の定義や 1 つのスタイル内のプロパティ要素が食い違うときは、表示する側にする。

**参照の解決順**:

| 参照元 | 探す順 |
|---|---|
| `content.xml` のスパン | `content.xml` の automatic-styles、`styles.xml` の `office:styles` |
| `styles.xml`（odp のマスター）のスパン | `styles.xml` の automatic-styles、`styles.xml` の `office:styles` |
| スライド・シート | `content.xml` の automatic-styles |

先に見つかった定義で決める。`styles.xml` の automatic-styles は `content.xml` から参照できない（同じ名前でも別のスタイル）。スライドとシートで `office:styles` を見ないのは、非表示を除くだけのときに、`styles.xml` の読み取りの失敗でファイル全体を `Err` にしないため。

**集め方**: `content.xml` は本文のハンドラーが読みながら集める。スキーマ上、`office:automatic-styles` は `office:body` より前にあるので、事前にもう 1 回読む必要がない。`office:body` の開始で収集を終える。`styles.xml` は、取り消し線を除くときだけ、本文より先に `office:styles` を集める（odp のマスターは、さらに読みながら自分で集める）。

**入れ子**（`odf/context.rs::StrikeStack`）: `text:span`・`text:a`・`text:ruby-text` は、自分のスタイルに指定があればそれに従い、なければ外側の指定を引き継ぐ。自分に指定がなく `style:parent-style-name` があるスタイルは、親を調べずに線なしとする（親が線なしなら文字は見えているため）。スパンの中に現れる `text:p`・`text:h` は、コメント・脚注・テキストボックス・図形の内容なので、外側の取り消し線を適用しない。段落を持つ要素は `draw:custom-shape` など多いので、要素の種類ではなく段落の開始で切る。

段落（`text:p`・`text:h`）は、自分の段落スタイルに指定があればそれに従う。指定がなければ、ods のセルの直接の子の段落はセルの値を使い、それ以外は線なしとする。段落の中のスパンは、この段落の値を引き継ぐ。

**セルの値**（ods だけ）: 一番外側のセルは、セルの `table:style-name`、行の `table:default-cell-style-name`、列の `table:default-cell-style-name` の順に、最初に空でない名前があるものの `table-cell` スタイルで決める。名前があれば、定義や指定がなくても次の候補に進まず線なしとする。この順序は LibreOffice の読み込み処理（`XMLStylesImportHelper.cxx` の `AddRange`・`AddDefaultRange`）に合わせた。列は、繰り返しのあるセルでは先頭の列番号で引く。列の既定は線ありの範囲だけを隣り合うものをまとめて持ち、二分探索で引く（列とセルを大量に持つファイルで、列数とセル数の積に比例する時間をかけないため）。セルの中の表と、シートの図形（`table:shapes`）の中の表のセルは、そのセル自身の `table:style-name` だけを見る。図形の中の表は列と行の定義より前に現れるので、列の既定と非表示の列は、最外の表（`table_depth == 1`）の `table:table-column` だけから記録する（中の表の指定を混ぜると、シートの見えているセルが漏れる）。直接の子かどうかは、`StrikeStack` がセルごとに開いている要素の数を数えて判定するので、コメント・図形・リストの中の段落にはセルの値を使わない。セルの中の図形やコメントの文字にセルの書式が付くことは確認できていないため、表示する側にする。

**スキーマにない場所の指定は読まない**（`draw:page`・`table:table` に直接書いた属性、`text:strike-through-style`）。LibreOffice は無視して内容を表示するので、読むと、見えている内容が検索から漏れる。

**残る限界**: 次の取り消し線は除外しない（ヒットが余分に出る側）。`style:parent-style-name` で親から受け継ぐもの、既定のスタイル（`style:default-style`）、図形のスタイル、odt・odp の表のセルのスタイル（文字の書式がセルのスタイルに付くかを確認できていない）、条件付きのスタイル（`style:map`）。逆に、規格にない入れ子（`table:table-row` の直下の `table:table-row`、`table:shapes` の直下の `table:table-column` など）を使った細工では、行・列の既定がずれ、見えているセルが漏れることがある（ODF には入れ子の規則を使わないため。DP-XML-14）。LibreOffice で開いた結果とは突き合わせていない。

**回帰テスト**: `tests/integration/odf_styles.rs`、`odf/styles.rs` と `odf/context.rs` の単体テスト。

#### DP-XML-16: **DrawingML の文字は、`a:t` ごとではなく段落（`a:p`）ごとに連結して照合する**（`xml_util.rs::extract_dml_paragraphs`）

**結論**: スライド本文、xlsx の図形、グラフのタイトル類、SmartArt、pptx のモダンコメントは、どれも `extract_dml_paragraphs` で読む。`a:br` は改行にし、空の段落は返さない。XML が途中で切れたときは、閉じていない最後の段落も、読めた文字の分まで部分結果に含める（DP-XML-9）。`a:fld`（日付・スライド番号などのフィールド）は `a:r` と同じ run として扱う。
**壊れ方**: 以前は、スライド本文のほかは `a:t` 1 つずつを照合していた。Office は 1 つの語を複数の run に分けて書くことがあり、境目をまたぐ語が通知なしに検索から漏れた（`tests/fixtures/` の pptx の SmartArt は、文字のある 29 段落のうち 19 段落が 2 つ以上の run に分かれている）。`a:fld` は、直前の run の取り消し線を引き継いで除外され、自分の取り消し線は無視されていた。
**連結しないもの**: グラフの `c:v` と従来形式のコメントの `p:text` は run に分かれないので、`collect_tag_texts` で読む。
**残る限界**: (1) 「取り消し線を除く」は、グラフ、SmartArt、モダンコメントには効かない。(2) `a:p` の外にある `a:t` は読まない（DrawingML のスキーマでは現れない）。
**マスターとレイアウト**: フッター・ヘッダーとそれ以外を分けるため、別のハンドラー（`HfPlaceholderHandler`・`NonHfParagraphHandler`）で読む。どちらも `a:br` を改行にする。フッター・ヘッダーは図形ごとに 1 件の結果にするので、段落の終わりも改行にする。
**回帰テスト**: `*_join_runs_by_paragraph`・`*_joins_runs_by_paragraph`・`*_unclosed_paragraph_on_truncation`・`footer_placeholder_keeps_unclosed_shape_on_truncation`・`*_around_a_line_break`・`footer_placeholder_separates_paragraphs_in_one_result`・`dml_fld_*`（`xml_util.rs`・`xlsx_xml.rs`・`pptx.rs`）、`tests/integration/office_integration.rs` の `*_words_split_into_runs_are_found`。

#### DP-XML-17: **1 つのパートから複数の種類の内容を集めるときは、解析を 1 回で済ませる**（`xml_util.rs::Tee`）

**結論**: `Tee<A, B>` は、1 回の `run_xml_loop()` のイベントを 2 つのハンドラーに同じ順で渡す。入れ子にして 3 つ以上に渡す。条件つきのハンドラーは `Option<H>` にする（`None` は何もしない）。使うのは、xlsx のシート（`parse_sheet()`）、docx の本文（`parse_body()`）とヘッダー・フッター・脚注・文末脚注・文書パーツ（`parse_story()`）、pptx のスライド（`parse_slide()`）とマスター・レイアウト（`parse_master_part()`）。
**理由**: 以前は集める種類ごとに解析していて、シートは 7 回（数式も検索するときは 10 回）、docx の本文は 7 回、スライドは 3 回解析していた。解析と名前空間の選り分け（DP-XML-14）の処理時間が、回数の分だけかかる。実測値は `docs/PERFORMANCE.md`「XML の解析回数」。
**注意**: `XmlParseHandler` にメソッドを足したら、`Tee` と `Option<H>` にも転送を足す。既定の実装があるメソッドは、転送を忘れてもコンパイルが通り、上書きしているハンドラーの処理だけが呼ばれなくなる。
**打ち切り**: 途中で切れた XML では、すべてのハンドラーの部分結果に同じ原因を付けて返す。同じパートの理由は 1 件にまとまる（DP-PARSER-16）ので、警告は増えない。
**トレードオフ**: すべての種類の結果を同時に持つので、ピークメモリは増える。本文が約 49MB の細工した docx で測った範囲では、倍率は最大 1.68 倍（71MB から 120MB）、増加量は最大 67MB（124MB から 191MB）だった。パートの展開サイズの上限（`docs/SECURITY.md` S-2）は変わらないので、増加を許容した（2026-12-28 ユーザー決定）。
**対象外**: グラフ（`extract_chart_texts()`）、xlsx の `styles.xml`・`workbook.xml`、xlsx の図形は、今も複数回解析する。

#### DP-XML-18: **docx の段落と表のセルは、`mc:Fallback` の内容が `mc:Choice` と同じときだけ捨てる**（`word/docx.rs::AlternateRanges`）

**結論**: `ParagraphHandler` と `TableCellHandler` は、`mc:Choice` と `mc:Fallback` のそれぞれで集めた段落（表のセル）を `</mc:Fallback>` で比べ、すべて同じなら `mc:Fallback` の分を捨てる。1 つでも違えば両方を残す。比べる相手は、同じ `mc:AlternateContent` の中の直前の `mc:Choice` だけ。表のセルは、表の番号を `mc:Choice`・`mc:Fallback` の先頭から数え直して比べ、捨てたときは表の番号も戻す。
**壊れ方**: Word はテキストボックスを、DrawingML（`mc:Choice`）と VML（`mc:Fallback`）の両方で書く。両方を集めると、同じ段落が 2 回ヒットし、後ろの「段落 N」「表 N」の番号もずれる。
**`mc:Choice` があるだけでは捨てない理由**: `mc:Fallback` にしか文字がないことがある。たとえば `mc:Choice` が、文字を属性のコードで表す `w16se:symEx`（絵文字）で、`mc:Fallback` が `w:t` の場合（Word が実際にこう書くかは、実ファイルでも仕様書でも確認していない）。中身を見ずに捨てると、こうした文字が通知なしに検索から漏れる。図形の名前と代替テキスト（DP-XML-11）は、比べずに `mc:Fallback` を読まない。
**細工への耐性**: 捨てるのは、残す範囲と同じ内容だけなので、`mc:Choice` と同じ名前の別の要素を置いても文字は漏れない。そのため `xml_ns.rs` の要素名の一覧（DP-XML-14）に `AlternateContent`・`Choice` を足していない。`mc:Fallback` の中に `mc:Choice` があると 2 つの範囲が重なるので、そのときは捨てない。1 つの `mc:Choice` と比べるのは 1 回だけにする。`mc:Fallback` を深く入れ子にした細工で、同じ範囲を入れ子の数だけ比べると、処理時間が大きく延びるため（9,000 段・40MB の XML で、1 回に限る前は約 60 秒かかった）。
**残る限界**: (1) テキストボックスの文字は、本文の段落としても、種別「テキストボックス」としても返る（2027-01-02 ユーザー決定で変えない）。(2) 段落の途中の文字（`mc:Choice` と `mc:Fallback` の直下の `w:t`）と、表のセルの中にあるテキストボックスの文字は、比べずに両方をつなぐ。フィールドコードと、変更履歴で削除された文字も、両方を返す。(3) 表の中の行やセルを `mc:AlternateContent` で包んだ場合は、行と列の番号が違うので、内容が同じでも両方を返す。
**回帰テスト**: `tests/integration/nesting_and_empty_elements.rs` の `docx_*fallback*`・`docx_*alternate_content*`・`docx_table_in_textbox_in_cell_keeps_outer_cell_position`、`word/docx.rs` の `fallback_*`。

### 結果テーブルの並べ替え・絞り込み

#### DP-SORT-1: **結果テーブルのソート順序は「タイブレーク連鎖が必ず終端する」ことを要件とする**（`app_logic.rs::sort_keys` / `compare_sort_keys`）

**結論**: `sort_keys()` は選択列を先頭に、**表示している全情報**（表示列と、列から消えた隠しキー）を固定順で連ねる。見た目が違う2行には必ず順序が決まる状態を要件とする。
**壊れ方**: 到着順が非決定的なため、連鎖が途中で尽きるとその時点で並びが実行ごとに変わる。安定ソートでは救えない。
**回帰テスト**: `tiebreak_chain_accounts_for_every_column`
**関連**: 列の表現は DP-SORT-2、連鎖の向きは DP-SORT-3、数値順は DP-SORT-4。

検索結果は rayon ワーカーから mpsc で送られるため `results` への到着順が実行ごとに非決定的（「非同期処理の仕組み」参照）。したがって**同キー行を安定ソートで救うことはできず**、`sort_by` への変更だけでは実行ごとに並びが変わる問題は解決しない。`sort_keys()` は選択列を先頭に、フォルダ → ファイル名 → シート/セクション → 場所 → 種別 → ヒットした語 → 該当箇所 という固定順のキー列を返す（`ヒットした語` は A2 で末尾に追加、DP-SEARCH-1）。**表示している情報をすべて連鎖に含める**ことで、見た目が違う2行は必ず順序が決まる。特にスライド本文マッチは `location` が空文字（`powerpoint/pptx.rs`）なので、場所までの連鎖では同一スライド内の全段落が同キーのまま残る。形式（`ResultColumn::Format`）はファイル名の拡張子から決まるため冗長として連鎖に入れない。

UI 再設計（2026-10）で一覧の列が 8 列から 6 列になり、シート・場所・種別は表示列でなくなった。**表示から消えても連鎖からは外さない**: 見た目が同じ行でも `item_type` だけが違うことがあり、外すと連鎖が途中で尽きて到着順に依存するから。消えた 3 つは `ResultColumn` ではなく `app_logic.rs` の内部型 `KeyPart`（`Col(ResultColumn)` / `Sheet` / `Loc` / `ItemType`）の隠しキーとして持ち、連鎖は `TIEBREAK`（フォルダ → ファイル名 → シート → 場所 → 種別 → ヒットした語）が定める。

「場所」列を選んだときの先頭キーは **1 要素** `natural_key(シート) + "\0" + natural_key(場所)`（`head_key`）。`\0` はどの文字よりも小さく `natural_key` の出力に現れないので、この 1 本の比較が「シートで比べ、同じなら場所で比べる」と一致し、表示（`location_label` が合成するシート＋場所）と並びがずれない。先頭を 2 要素にしないのは、`compare_sort_keys` が先頭 1 要素だけに昇順/降順を適用する契約を保つため。選択列と同じ情報を持つ連鎖の要素は重ねて積まない（`is_same_as_head`）。

終端キーに `full_value` ではなく `highlighted` を使うのは、`highlighted` が `MATCH_CONTEXT_CHARS` と `elide_middle()` で長さに上限を持つのに対し `full_value` は段落・PDF ページ全体で無制限だから（`highlighted` は該当箇所列の表示内容そのものなので、キー列が全部同値になる2行は、下の `natural_key` の衝突を除けば一覧の全列で見分けがつかない）。

**キー列が同値でも別ファイルがありうる**: `natural_key` は数字をゼロ埋めして比べるため、「資料1.xlsx」と「資料01.xlsx」（フォルダ名の同種の衝突も）はキーが同じになり、シート・場所・該当箇所まで同じだと別ファイルの 2 行がキー列では同値になる。`sort_unstable_by` では到着順に引きずられて実行ごとに順序が変わるので、2 つの並べ替え（`compute_sorted_order` と `sort_by_folder`）は `compare_sort_keys` が `Equal` を返したとき `compare_keyed` が `results[i].file_path` の**生の文字列**を比べて決める。比較は選択列の昇順・降順に関わらず常に昇順（連鎖の向きは DP-SORT-3）。`file_path` はキー配列に積まず、添字から引く（行あたりのアロケーションを増やさない。実測は `docs/PERFORMANCE.md`「結果テーブルのソート」）。`file_path` まで同じなら同じファイルの同一行なので入れ替わっても見分けがつかない。
**回帰テスト（file_path）**: `compute_sorted_order_breaks_natural_key_collisions_by_file_path` / `compute_folder_order_breaks_natural_key_collisions_by_file_path`

#### DP-SORT-2: **列は `ResultColumn` enum で表す**（`app_logic.rs`）

**結論**: 一覧の表示定義（`results_view.rs::LIST_COLUMNS`）・ソートキー（`sort_keys`）・セル描画が `ResultColumn` という1つの型を共有する。素の `usize` にしない。
**壊れ方**: 素の `usize` だった頃は、列を1つ挿入すると連鎖の数値リテラル（旧 `TIEBREAK_COLS`）が**サイレントに別の列を除外**した。enum なら variant 追加で `match` が非網羅になりコンパイルエラーになる。
**回帰テスト**: `result_columns_match_enum_order`（`app.rs`）、`tiebreak_chain_accounts_for_every_column`・`tiebreak_chain_order_is_fixed`（`app_logic.rs`）

`ResultColumn` は一覧の**表示列 6 つ**（`Format` / `Folder` / `FileName` / `Location` / `MatchedTerms` / `Match`。`ALL` が表示順）。以前は素の `usize` が2クレート4箇所に散っており、列を1つ挿入すると連鎖の数値リテラル（`[0, 1, 3, 5, 4]`）が**サイレントに別の列を除外**した。variant を足すと各所の `match` が非網羅になってコンパイルエラーになる。連鎖の網羅性は `tiebreak_chain_accounts_for_every_column`（表示から消えた隠しキーが連鎖に残っていることも固定する）、並びは `tiebreak_chain_order_is_fixed`、表示定義と enum の並びの一致は `result_columns_match_enum_order` が固定する。ソート可否は `ResultColumn::is_sortable()`（該当箇所のみ不可）で決め、「最後の列以外」という位置関係では表さない。ファイル別表示の「場所」「該当箇所」の 2 列はこの型ではなく `GROUPED_COLUMNS` で持つ（ヘッダーのソートが無いため）。

UI 再設計（2026-10）で、旧 `Ext`（拡張子）・`Sheet`・`Kind`（種別）の variant を消し、旧 `sort_key()`（列→1 キー）は `key_part()`（内部）と `sort_keys()` に置き換えた。形式バッジ（`Format`）が拡張子の列の後継で、シートと場所は `Location`（表示は `location_label`）に統合した。

#### DP-SORT-3: **降順指定でもタイブレークキーは常に昇順**

`compare_sort_keys()` は**先頭キーのみ昇順/降順に従い、タイブレークキーは常に昇順**にする（降順時に連鎖まで反転すると各グループ内のファイル名が逆順になり直感に反するため）。

#### DP-SORT-4: **数値順は `natural_key()` が担保する**

数値順は `natural_key()`（数字連続部を10桁ゼロ埋め）で担保する。Excel 列記法（`AA1` と `B10`）は列文字の桁数を考慮しないため辞書順のままだが、これは変更前と同じ挙動で退行ではない。

#### DP-SORT-5: **フィルタ/ソートキャッシュは二段に分ける**（計算は `app_logic.rs`、キャッシュ管理は `app.rs::AppState::refresh_view_order`）

**結論**: ソート順序は絞り込み文字列に依存しないため、`view_cache.sort_key` と `view_cache.filter_key` を**別に持つ**。検索中は並べ替えを保留する。
**壊れ方**: 同居させると絞り込みボックスの**打鍵ごとに全件ソート**が走る。検索中に並べ替えると全体で O(n² log n) になる。
**回帰テスト**: `filtering_a_sorted_list_equals_sorting_the_filtered_list` / `refresh_view_order_updates_cache_without_drawing`
**関連**: 第2段の不変条件は DP-SORT-7、再計算タイミングは DP-SORT-8、純粋関数の置き場は DP-SORT-9、ファイル別表示の第3段は DP-SORT-10（本項の「二段」は並べ替えと絞り込みの 2 段。ファイル別表示も、Folder・昇順の全件ソートを件数が変わるまで使い回すので打鍵では再ソートしない。仕組みは DP-SORT-10）。

ソート順序は絞り込み文字列に依存しないため、`view_cache.sort_key`（`SortOrderKey`: 結果件数・実効ソート列・昇順）と `view_cache.filter_key`（`FilterOrderKey`: + 絞り込み文字列）を別に持つ。同居させると絞り込みボックスの**打鍵ごとに全件ソートが走る**。第2段はソート済み順序を走査して絞り込むだけで、全順序であれば「ソートしてから絞り込む」＝「絞り込んでからソートする」が成り立つ（回帰テスト: `src/app_logic.rs::filtering_a_sorted_list_equals_sorting_the_filtered_list`）。**検索中（`search.is_running()`）は並べ替えを保留する**: `results` は検索中ほぼ毎フレーム増えて件数キーが変わり続けるため、ソートすると全体で O(n² log n) になる。検索中の並びはどのみち毎フレーム変わって読めないので、完了後に一度だけ並べ替える。実測値と採らなかった選択肢は `docs/PERFORMANCE.md`「結果テーブルのソート」参照。

#### DP-SORT-6: **`ViewCache` の `drilldown_files` / `filter_key` / `filtered_indices` はランタイム専用**

キャッシュ再計算はフィルタ/ソートキーの変化で検知。`view_cache.drilldown_files` は結果ツールバーの「この N ファイルで再検索」の件数表示と実行に使用。直接 `results` から毎フレーム計算すると O(n) スキャンが走るため、キャッシュ更新タイミングに一元化。

検索結果から作るキャッシュを足すときは `ViewCache` に入れる（スキップ一覧のキャッシュは、`skipped_cache` が別に持つ）。`AppState` に直接置くと、`start_search` での初期化を忘れてもコンパイルが通り、新しい検索に前回の値が使われる（件数をキーにしたものは、前回と件数が同じだと作り直されない）。

#### DP-SORT-7: **第2段のキーが第1段のキーの上位集合であるという不変条件は型で保つ**

`FilterOrderKey` が `SortOrderKey` を**フィールドとして入れ子に持つ**。以前は両者が独立したタプル（`(usize, Option<usize>, bool)` と `(usize, String, Option<usize>, bool)`）で、要素が揃っていることを人間が目視で保つしかなかった。崩すと `view_cache.sorted_order` が更新されたのに絞り込み結果が古いまま残る（検索完了フレームでまさに起きる）。入れ子にしてあれば第1段にフィールドを足しても第2段に自動で入る。

#### DP-SORT-8: **再計算は描画より前に呼ぶ（`draw_app` の先頭と、`results_view::show` の描画直前）**

以前はこの計算が結果テーブルの描画関数の中にあったため、他の読み手（`save_results_dialog()` / ☰ メニューの「結果を保存（CSV＋条件、N 件）」）が「今フレームで結果テーブルが描画された」ことに暗黙依存していた。メニュー項目は入力パネル側にあり `CentralPanel` より先に描画されるうえ、結果が空なら結果表示は早期 return する。そこで `draw_app` が描画より前に `refresh_view_order()` を呼ぶ。回帰テスト: `app.rs::refresh_view_order_updates_cache_without_drawing`。

`draw_app` の先頭で 1 回呼ぶだけでは足りない。結果ツールバーは入力パネルのあと・テーブルの前に描かれ、そこでの操作（「ファイル別｜一覧」の切り替え、「この N ファイルで再検索」、「解除」）が結果・キャッシュ・実効表示を変える。古いキャッシュ長をテーブルの行数に使い、空にされたキャッシュを添字で引くと panic した（ドリルダウン直後の panic）。そこで `results_view::show` が**描画の直前にもう一度** `refresh_view_order()` を呼び、行数もその後のキャッシュから読む。キーが同じなら比較だけで済む。回帰テスト: `drilldown_button_starts_search_immediately`（`app.rs`）。**原則: テーブルの行数・参照はキャッシュ更新の「あと」に、描画時点の値から取る。**

#### DP-SORT-9: **純粋関数は `app_logic.rs` にある**（`compute_sorted_order` / `filter_sorted_order` / `drilldown_files` / `compute_folder_order` / `bundle_grouped_rows` / `build_grouped_rows`。最後の 1 つは単発の構築と等価性テストの基準用で、画面の更新経路は DP-SORT-10 の 2 つを使う）

egui に依存しないので core 側の高速テストに載る。**テスト側でこのパイプラインを手書きで再現しないこと** ── 以前は `tests/integration/app_logic.rs` が `app.rs` の構築部と同じ処理をコピーしており、本番のキャッシュ再計算が壊れてもテストは緑のまま通った。

#### DP-SORT-10: **ファイル別表示は第3段の行モデルで、検索中は一覧で描く。切り替え点は `effective_view` の 1 か所**（`app_logic.rs::compute_folder_order` / `bundle_grouped_rows` / `results_view.rs::effective_view` / `app.rs::refresh_view_order`）

**結論**: ファイル別表示（既定）の行（見出し行 `FileHeader`・ヒット行 `Hit`）は、並べ終えたインデックスから `bundle_grouped_rows` が作って `view_cache.rows` に持つ（第3段）。実際に描く表示は `effective_view()` が決める: 検索中は `view_mode` に関わらず一覧（到着順）、完了後は `view_mode` に従う。
**壊れ方**: 検索中にグループ化すると、並列検索で複数ファイルの結果が交互に届くため、先にあるグループへヒットが挿入されて下の行が跳ねる。DP-SORT-1・DP-SORT-5 の「検索中は並べ替えを保留し、完了時に一度だけ適用する」とも食い違う。
**トレードオフ**: ファイル別表示の第3段は、打鍵や折りたたみのたびに束ね直す（O(n)、ソートなし。下記「コスト」）。並べ替えの結果を 2 組（一覧用の第1・2段と、ファイル別用の Folder・昇順の順序とその絞り込み）持つぶんメモリを使う。
**回帰テスト**: `grouped_view_sorts_only_when_results_change`（打鍵・▼/▶ で全件ソートが走らず、件数が変わったときと検索完了時に 1 回だけ走る。ソート回数は `app_logic::folder_sort_runs()` で数える）/ `cached_folder_order_rows_equal_the_reference_for_every_filter_and_collapse`（キャッシュ経由の行が、その場で全件ソートして束ねる参照実装と一致する）/ `done_search_shows_grouped_view_and_running_search_shows_list` / `grouped_rows_are_cached_only_for_the_grouped_view` / `collapsing_rebuilds_rows_and_selection_survives_being_hidden` / `view_toggle_takes_effect_in_the_same_frame`（いずれも `results_view.rs`）
**関連**: 並べ替えの保留は DP-SORT-1・DP-SORT-5、再計算の呼び出し位置は DP-SORT-8、選択とクリックは DP-UI-5・DP-UI-6。

**行の並び（`GroupOrder::Sorted`）**: `sort_keys(r, ResultColumn::Folder)` の昇順（`compare_sort_keys`）でヒットを並べてから `file_path` ごとに束ねる。DP-SORT-1 の連鎖（最終タイブレークの `file_path` を含む）をそのまま使うので、「フォルダ → ファイル名 → シート → 場所 → …」の自然順になる。ただし `natural_key` は数字をゼロ埋めして比べるため、「資料1」と「資料01」のように衝突する名前では、別ファイルのヒットが交互に並ぶことがある（同じファイルのヒットが連続するとは限らない）。束ねる側が連続を仮定せず `file_path` の索引で集めるので、結果は正しい（`cached_folder_order_rows_equal_the_reference_for_every_filter_and_collapse` が衝突する名前で固定する）。したがって**ファイル別表示では `sort_column`（ヘッダークリックの列）は効かない**（ヘッダーのソートが無い。一覧に切り替えると保持された `sort_column` が再び効く）。`GroupOrder::Arrival` は `visible` の初出順で、グループ内も `visible` の順。

**検索中の扱い**: 検索中は結果ツールバーが進捗の行（`running_row`）だけを描くので、「ファイル別｜一覧」のトグルは出ない（トグルは完了後の `done_row` にだけある。`results_toolbar.rs` の `show`）。検索中の描画は `effective_view` が常に一覧にし、検索前に選んだ `view_mode` は保持されて、完了時に一度だけグループ表示へ替わる。新しい検索を始めると `collapsed`・`selected` はクリアされる。

**別案への切り替え点**: 別案は「検索中も到着順でグループ表示（既存のグループへは行を差し込む）」。`effective_view` の `(true, _) => Effective::List` の腕を `Effective::Grouped(GroupOrder::Arrival)` に替えるだけで、描画・`refresh_view_order` の第3段（どちらも `effective_view` で分岐する）が追従する。ただし第3段は検索中も毎フレーム（結果が増えるたび）走ることになり、コストは未計測。

**第3段と順序のキャッシュ**: ファイル別（`Sorted`）の並びは並べ替え列に依存せず Folder・昇順に固定なので、一覧用の第1・2段とは別に持つ。
- `view_cache.folder_order`（キー: 結果の件数）: 全結果を Folder・昇順に並べた順序（`compute_folder_order`）。**全件ソートはここだけ**で、件数が変わったとき（検索完了時を含む。検索中は一覧で描くので走らない）に 1 回だけ走る。
- `view_cache.folder_filtered`（キー: 件数 + 絞り込み文字列）: 上の順序を `filter_sorted_order` で絞り込む。走査だけなので並びは保たれ、「ソートしてから絞り込む」＝「絞り込んでからソートする」（DP-SORT-5）。
- `view_cache.rows`（キー `GroupCacheKey { result_len, filter, sort, collapsed_rev, order }`）: 上の順序を `bundle_grouped_rows` で束ねる（O(n)、ソートなし）。`sort`（一覧の並べ替え列）は `Arrival` のときだけキーに入れる。`Sorted` では結果が変わらないので入れない。一覧で描くときは `view_cache.rows` を空に戻す。新しい検索の開始で、これらはすべて破棄する。

**コスト（10 万件・release の実測）**: かつては `build_grouped_rows(Sorted)` が、打鍵・▼/▶ のたびに可視行すべての `sort_keys` を作り直してソートしていた（1 回 約 155〜170 ms）。ソートをやめた後（`drilldown_files` の改善前に測定）は、打鍵が約 42〜51 ms、▼/▶ は束ね直しだけで約 10〜14 ms、検索完了後の初回構築は全件ソート 1 回を含めて約 195〜218 ms。打鍵に残る時間はソートではなく、2 回の絞り込みの走査（第2段と `view_cache.folder_filtered`）、第2段のドリルダウン対象の集計（`drilldown_files`）、束ね直しの 4 つにおおむね分かれる（どれか 1 つが大半を占めるわけではない）。`drilldown_files` は重複の判定を借用の `&Path` で行い、`PathBuf` は初めて出たファイルにだけ作る（ヒットごとに作ると件数ぶんのアロケーションになる）。数値の表・内訳と測り方は `docs/PERFORMANCE.md`。

### UI 描画

#### DP-UI-1: **スキップ一覧の行仮想化は `ScrollArea::show_rows` が担う**（`app.rs::show_skipped_list`・`show_not_target_list`）

**結論**: スキップ一覧は `ScrollArea::show_rows` で描画する。**行仮想化のための選択であって見た目のためではない**。
**壊れ方**: 素のループに戻すとレイアウトコストが件数に比例して毎フレームかかる（10万件で 141ms ≒ 7fps。仮想化ありは件数によらず 0.02ms）。**一度この仮想化は失われている** — `TableBuilder::rows()` が同時に仮想化 API でもある点が簡素化の棚卸しから漏れた。
**回帰テスト**: `app.rs::skipped_panel_tests`（描画図形数ではなくレイアウト済みテキスト数を見る）

エラータブ（`show_skipped_list`）と対象外タブ（`show_not_target_list`、DP-UI-16）は、どちらも `show_rows`（可視行の範囲だけを渡す API）で描画する。**`show_rows` は行仮想化のための選択であって見た目のためではない** —`ScrollArea::show()` + 全件ループに戻すとレイアウトコストが件数に比例して**毎フレーム**かかる（実測: 1千件 1.1ms / 1万件 12ms / 10万件 141ms ≒ 7fps。仮想化ありは件数によらず 0.02ms）。`not_target_files` は検索対象外の拡張子をすべて積むため容易に数万件へ達する。**この仮想化は一度失われている**: 2026-03-24 に `TableBuilder::rows()` で導入したものを、2026-04-09 のコミットが「ソート・行選択・ヘッダーが不要だから `TableBuilder` は過剰」という理由で素のループへ置き換えた。TableBuilder が過剰という判断自体は妥当だったが、**`.rows()` が同時に仮想化 API でもある点が機能の棚卸しから漏れた**。同じ簡素化判断が再び来ても気づけるよう、意図をコメントに明示したうえで回帰テスト（`app.rs::skipped_panel_tests`）で固定する。テストは描画された図形数ではなく**レイアウトされたテキスト数**（`Context::fonts` → `num_galleys_in_cache`）を見る: `ScrollArea` が描画をクリップするため図形数は仮想化の有無で変わらず、コストがかかるのはレイアウト段階だから。行ピッチは `text_style_height(Body)` と `spacing().interact_size.y` の**大きい方**にし、行の矩形も同じ高さで確保する（`skipped_list_metrics`）。`show_rows` に渡す高さと実際の行の高さがずれると、コンテンツ高がスクロール位置によって揺れてスクロールバーのつまみ寸法と最大オフセットが安定しない（行が欠落することはない。`Ui::scope_dyn` が子 Ui の実 `min_rect` でコンテンツ高を上書きするため）。縞模様は絶対行番号の偶奇で決める（可視範囲の先頭から数え直すとスクロール時に縞が反転する）。

#### DP-UI-2: **`#![windows_subsystem = "windows"]`**

コンソールウィンドウを非表示にする。デバッグ中に `println!` が見えない場合はコメントアウトする。

#### DP-UI-3: **`app_logic.rs`（src/app_logic.rs）**

egui 非依存の純粋関数・変換関数を集約するモジュール。`cancel_message` / `sort_keys`・`compare_sort_keys` / `shorten_path` / `location_copy_text` / `location_label`（シートと場所を合わせた表示ラベル）/ `is_body_item`・`kind_tag`・`format_badge`（本文判定・種別タグ・形式バッジ。`is_body_item` は `ItemType` をワイルドカードなしの `match` で分類し、バリアントを足すとコンパイルエラーで判断を強制する）/ `chip_summary`・`reset_chip_groups`・`apply_regex_toggle`（条件チップ）/ `build_grouped_rows`（ファイル別表示の行モデル）/ `parse_naive_date` / `build_criteria`（`&FormState` → `SearchCriteria` 変換）を定義。ユニットテスト可能。gui クレートの各モジュールは `use office_grep::app_logic::{...}` でこれらを参照する（クレート境界を跨ぐ）。GUI に依存しない判定を新しく足すときは、画面側に書かずここに置いて TDD する。

#### DP-UI-4: **進捗バーはテキストを重ねて描画しない**（`results_toolbar.rs::running_row` / `theme.rs::progress_bar_fill_color`）

**結論**: `egui::ProgressBar` には `.text()` を渡さない。件数表示はバーの外に独立した `ui.label()` として出す。

**壊れ方**: `ProgressBar` はテキストをバー全体の**左端**から描画し、下地がトラック（`visuals.extreme_bg_color`）か塗り（`.fill()`）かを区別しない（egui `progress_bar.rs`）。塗りの最小幅はバー高さぶん（コーナー半径 × 2、既定 ≈18px）しかないため、検索序盤（幅300pxのバーに対し塗りがごくわずか）はテキストの大半がトラックの上に乗る。ダークは `extreme_bg_color` が egui 既定のほぼ黒（`gray(10)`）のまま（`dark_visuals()` は上書きしていない）なので、黒文字はここでは実測 1.06:1 でほぼ読めない。バーが進み塗りが文字の位置まで伸びると塗り上で 7.42:1 になって読めるようになるため、「バーが進むにつれ見えてくる」という不安定な見え方になっていた（2026-09 報告・修正）。

**トレードオフ**: `theme.rs` の WCAG テストは従来「文字色 × 塗り色」の組しか検証しておらず、「文字色 × トラック背景色」の組が未検証だった（テストの穴）。同じ文字に 2 つの下地（トラック / 塗り）が同時に乗る複合ウィジェットは、単一の不透明文字色では両方に対して AA (4.5:1) を満たせないことがある — 本件のダークでは、トラック側で 4.5:1 を得るには文字が `gray(120)` より明るい必要があり、塗り側で 4.5:1 を得るには `gray(50)` より暗い必要があり、両立不可能だった。色の調整では解けず、テキストを単一の下地（`panel_fill`）だけに乗る位置へ分離する構造的な変更が必要だった。

**回帰テスト**: `theme.rs::tests::progress_bar_fill_distinguishable_from_track`（塗り色とトラック色の非テキストコントラスト、WCAG 1.4.11 の 3:1。色の**値**のみを検証し、`.text()` を使っていないこと自体は保証しない）と、`app.rs::tests::progress_count_label_has_the_plain_label_role_not_progress_indicator`（件数テキストのアクセシブルロールが `Label` であることを固定し、`.text()` への逆行を検出する。egui `progress_bar.rs` は `.text()` 使用時に `Role::ProgressIndicator` を割り当てるためロールで区別できる）の2本。

#### DP-UI-5: **クリックの意味は「1 クリック＝アプリ内の操作、ダブルクリック＝別のアプリで開く」に揃え、下線とカーソルをそれに合わせる**（`results_view.rs`: `ResultsDelegate::paint_hit_row` / `open_on_row_double_click` / `file_header_ui` / `file_name_link` / `folder_link` / `location_cell`）

**結論**: 1 クリックで動くもの（場所のリンク＝コピー、見出し行の ▼/▶＝開閉）は下線 ＋ `on_hover_cursor(PointingHand)`。ダブルクリックで開くもの（ファイル名・フォルダ）は下線のみでカーソルは既定、ホバーのツールチップに「ダブルクリックで…」と書く。行の地の部分は装飾なし（1 クリックで選択。DP-UI-6）。色は追加しない。場所の「コピー」（ラベルが空の行の押し場所）を実際の値と区別するときも色（`weak_text_color` 等）ではなく `italics()` を使う ── `weak_text_color` はダークテーマの `faint_bg_color` の上で 3.56:1、選択行の背景の上で 3.83:1 と AA 4.5:1 を下回る（2026-09-29 レビュー指摘）。
**下線はポインタを載せたときとキーボードでフォーカスしたときだけ引く**（`results_view.rs::underline_when_active`。2026-10-25）。以前は常時 `RichText::underline()` を付けていたが、ファイル別の表ではほぼすべてのセル（▼・フォルダ・ファイル名・場所）に下線が並び、本文が読みにくかった。下線は文字の書式ではなく、応答の矩形の下端に文字と同じ色で引く横線。フォーカス時にも引くのは、egui の Label にはフォーカスの枠が出ないため、キーボードで今どこにいるかの手がかりを兼ねる。`clickable_cells_are_underlined_only_on_hover_or_focus`（描かれた図形から下線の有無を読む）が固定する。

**控えめな文字色の使い分け**: `weak_text_color` は **panel の上専用**（hint_text・詳細ペイン・ツールバーの統計。`weak_text_meets_aa_on_panel` が panel 上だけを測る）。見出し行の帯（`faint_bg_color`）や選択行の上に載る控えめな文字（見出し行のフォルダ名・右寄せの「N 件」・ファイル別のヒット行の種別タグ）は、`theme::subdued_text_color(dark_mode)` を使う。ダークは gray(154)（faint の上で 4.5:1 を超える最小の灰色。本文 gray(160) より一段暗く、見出しと子行の濃淡の差は残る）、ライトは `weak_text_color` と同値 gray(86)。panel・faint・選択行のすべての上で 4.5:1 以上であることを `subdued_text_meets_aa_on_panel_faint_and_selected_row` が固定し、実際にその色で描かれていることを `subdued_texts_are_drawn_with_the_subdued_color`（描かれた文字の色を読む）が固定する。帯や選択行の上に新しく控えめな文字を足すときも、`weak()` ではなくこの色を使う。
**壊れ方**: 1 クリックで外部アプリ（Excel・エクスプローラー）が起動する操作が混ざると、行を選ぼうとしただけで起動してしまう。かつてフォルダ列は 1 クリックでエクスプローラーを開いていたが、行の選択を 1 クリックに割り当てる再設計（2026-10）で廃止し、ダブルクリックに揃えた。
**トレードオフ**: ダブルクリックで開く対象は、下線があるのに 1 クリックでは何も起きない。`PointingHand` を付けないこととツールチップ（「ダブルクリックで開く」）で補う。下線をホバー時だけにしたので、ポインタを載せるまでは押せることが見た目では分からない（計画 D9 の「一目で分かる」手がかりを、表の読みやすさと引き換えにした。ユーザー決定、2026-10-25）。旧 DP-UI-5 は 3 列すべてに `PointingHand` を付けて統一していたが、1 クリックが選択になったため、カーソルで「1 クリックで動く」ことを示せる対象を絞った。
**回帰テスト**: 挙動は `single_click_on_folder_cell_does_not_open_explorer` / `group_header_folder_opens_only_on_double_click` / `clicking_the_location_link_selects_and_copies` / `double_click_on_the_header_badge_or_blank_does_nothing` / `right_double_click_on_a_non_office_row_does_nothing` / `enter_on_the_focused_file_name_opens_the_file` など（`results_view.rs`）が固定する。下線は上記のテストが固定する。カーソル・ツールチップ文言は呼び出し側の配線に属し、本プロジェクトの既存方針（「配色とコントラスト」節「テストが検証するのは `theme.rs` が返す値であって、呼び出し側がその値を実際に使っているかは検証していない」）に従いテストしていない。
**関連**: 選択の判定は DP-UI-6、詳細ペインのボタンは DP-UI-7。

操作と挙動の対応:

| 操作 | 対象 | 挙動 |
|---|---|---|
| 1 クリック | ヒット行のどこか（余白・場所・該当箇所の上を含む） | その行を選択（`AppState.selected`） |
| 1 クリック | 場所のリンク | 選択に加えて、`location_copy_text()` をコピー |
| 1 クリック | 見出し行の ▼/▶ のみ | グループの折りたたみを切り替える。見出し行のほかの部分は何も起きない（ファイル名のダブルクリックと同じ領域で折りたたむと、egui がダブルクリックの各リリースでも `clicked()` を立てるため、開くと同時に開閉を繰り返す） |
| 左ダブルクリック | ファイル別: ヒット行のどこか・見出し行のファイル名。一覧: ファイル列のファイル名 | 開く（Excel / PowerPoint は `OfficeOpener` が読み取り専用の指定 `/r` を付けて起動、それ以外は OS の既定アプリ。既定アプリは読み取り専用にならない。実行系の拡張子（`.bat` など）は `open_file` が親フォルダを開く: `docs/SECURITY.md` S-15。下の「開き方」） |
| 右ダブルクリック | ファイル別: ヒット行のどこか・見出し行のファイル名。一覧: **行のどこか（余白を含む）** | Office を編集可能として開く。Office 以外は何も起きない |
| ダブルクリック | 見出し行のフォルダ・一覧のフォルダ列 | エクスプローラーでそのファイルのあるフォルダを開く |
| Tab → Enter | ファイル名・フォルダ・場所（キーボード経路） | ファイル名・フォルダは開く（ファイル名は左ダブルクリックと同じ開き方）。場所では Enter でコピー（開かない） |
| ↑ / ↓ | 結果テーブル（文字入力欄にフォーカスがなく、ポップアップが開いていないとき。以下 PageUp〜Ctrl+E も同じ） | 前 / 次のヒット行を選ぶ（端で止まる。見出し行は飛ばす）。表示範囲の外ならスクロールする。仕組みは DP-UI-8 |
| PageUp / PageDown | 同上 | 表示行数ぶん前 / 次の行を選ぶ（見出し行に着いたら最寄りのヒット行へ寄せる） |
| Home / End | 同上 | 最初 / 最後のヒット行を選ぶ |
| Enter | 同上（どのウィジェットにもフォーカスがないときだけ） | 選択行を開く（左ダブルクリックと同じ開き方） |
| Ctrl+C | 同上 | 選択行の `location_copy_text()` をコピー（場所のクリック・詳細ペインの「場所をコピー」と同じ）。ラベルの文字列を選んでいるときはそちらのコピーが優先 |
| Ctrl+E | 同上 | 選択行のファイルがあるフォルダをエクスプローラーで開く（詳細ペインの「フォルダを開く」と同じ） |

**一覧の行は左右が非対称である。** 一覧の行の余白を左ダブルクリックしても何も起きないが、右ダブルクリックでは Office を編集可能として開く。実装の事情による: 一覧では左ダブルクリックを各セルが受け（ファイル列＝ファイルを開く、フォルダ列＝フォルダを開く）、行全体では受けない。右ダブルクリックはセルごとの別の意味がないので行全体で受ける。ファイル別のヒット行は左右とも行全体で受ける。

**「Office」の範囲は `office_opener::is_office_file` が決める**（`xlsx` / `xlsm` / `xls` / `pptx` / `ppsx` / `pptm`）。**Excel と PowerPoint だけで、Word は含まない。** Word・PDF・テキストは右ダブルクリックしても何も起きず、左ダブルクリックは OS の既定アプリで開く。テンプレート拡張子など範囲外の拡張子の扱いは `docs/KNOWN_LIMITATIONS.md`「UI・操作の制限」。

**開き方**（`office_opener.rs::OfficeOpener::open`）: 読み取り専用で開くとき、Excel は `excel.exe /x /r <path>`（別プロセス・読み取り専用）、PowerPoint は `POWERPNT.EXE /r <path>` を起動する。`<path>` は `office_command` が絶対パスにする（理由は `docs/SECURITY.md` S-8）。`open` の最初で変換しないのは、`std::path::absolute` が末尾の `.` を落とし、OS の既定の開き方に回ったときに、末尾の `.` を断る検査（DP-UI-14）が効かなくなるため。Microsoft の「Command-line switches for Microsoft Office products」（2026-10-13 確認）では、Excel の `/r` は「指定したブックを読み取り専用で開く」と記載がある。**PowerPoint の一覧には `/r` も読み取り専用の記述も無い**ため、PowerPoint が読み取り専用で開くかは未確認（記載が無いことは効かない証拠ではない。開発環境に Office が無く実機で確かめていない）。Word は、同じ公式の一覧に、ローカルのファイルを読み取り専用で開くスイッチが載っていない（`/h` は SharePoint 上の文書用、`/r` はレジストリの再登録。2026-10-13 確認。COM の `Documents.Open` の ReadOnly 引数など、スイッチ以外の手段は調べていない。excel.exe / POWERPNT.EXE をプロセスとして直接起動する理由は `docs/SECURITY.md` S-8）。Office URI スキームの `ms-word:ofv|u|…`（読み取り専用で開く）は http / https の URI だけが対象と書かれていて、ローカル・共有フォルダのファイルには使えない（Microsoft Learn「Office URI Schemes」）。そのため Word は OS の既定の開き方（編集できる状態）のままにしている（利用者への影響は `docs/KNOWN_LIMITATIONS.md`「UI・操作の制限」）。excel.exe / POWERPNT.EXE の場所をレジストリ（App Paths）から解決できないときは、Excel・PowerPoint も OS の既定の開き方に回り、読み取り専用の指定は付かない（`open_with_args`）。ファイル名のツールチップは、PowerPoint にも「読み取り専用で開く」と表示する（表示の文言は今回変えていない）。

#### DP-UI-6: **行の選択・ダブルクリックは、行矩形の `interact` ではなく `pointer_on_row`（ポインタが行の「地の部分」の上にあるか）で判定する**（`results_view.rs::pointer_on_row`）

**結論**: ヒット行の選択（1 クリック）と行のダブルクリックによる起動は、`pointer_on_row(ui, row)` が真のときだけ成立する。`row` は `full_row_rect`（列の幅の合計が表示領域より狭いときは表示領域の右端まで広げた矩形）。判定が除外するのは、列のリサイズ用の線（`resize_grab_radius_side` の当たり判定。全行にかかる）、右端の縦スクロールバーの帯、下端の横スクロールバーの帯の 3 つ。下端の帯は、列の幅の合計が表示幅を超えているとき（横バーが出るとき）だけ除く。
**壊れ方**: egui はクリックを上に重なったウィジェット（場所のリンク・該当箇所の `selectable` ラベル）に渡すので、行矩形の `interact` では、そこを押したときに選択できない。逆に矩形だけで判定すると、列の境界のダブルクリック（リサイズ）でファイルが開き、スクロールバーの帯のクリックで行が選択される。
**トレードオフ**: ポインタ位置の幾何的な判定なので、次の近似を許容している。いずれも誤りは「開かない・選択しない」側（安全側）に倒れる。
- 列の右端は**前のフレーム**のセルの位置（`col_edges_id` に保存）。列の幅を変えた直後・横スクロールした直後・表示を切り替えた直後の 1 フレームは境界の位置が古い。古い位置の近くは安全側に外れ、新しい境界の上では 1 フレームだけ除外が漏れうる（次のフレームで直る）。
- 帯の幅は `bar_width + bar_inner_margin + bar_outer_margin`。実際の当たり判定（`bar_width`）より約 4px 広く、バーが出ていないときも除外する（バーの有無は egui の内部状態でここからは見えない）。
- 下端の帯を常に除外しないのは、はみ出していない（横バーが無い）ときに最終行の下側が押せなくなるため。帯は行ではなく表示領域の下端から測る。
**回帰テスト**: `clicking_in_the_scrollbar_strip_does_not_select` / `bottom_scrollbar_strip_does_not_select_or_open` / `double_click_on_a_column_border_does_not_open_the_file` / `last_row_is_selectable_when_not_scrolled_horizontally` / `clicking_the_location_label_selects_the_row` / `clicking_the_match_text_selects_the_row` / `clicking_the_blank_part_of_a_hit_row_selects_it`（`results_view.rs`）
**関連**: 操作の意味は DP-UI-5。

選択中の行は背景色（`theme::selected_row_fill`）に加えて、行頭の 3px のバーで示す（色だけに頼らない）。`selected` は `results` のインデックスで、絞り込みや折りたたみで見えなくなっても保持し、新しい検索でクリアする。キーボードで選択を動かす操作とその条件は DP-UI-8。

egui_table は固定列（sticky）の領域でも `row_ui` / `header_cell_ui` を呼ぶ。固定列を使わないこのテーブルでは、その領域の描画幅は 0 で、見えないのに同じ部品が二重に作られ、1 クリックが二度処理される（▼/▶ の開閉が元に戻る）。`is_empty_region` で幅 0 の領域では何も描かない。

#### DP-UI-7: **詳細ペインはウィンドウ内寸の幅 1000pt 以上でだけ出し、ボタンは入れ子の `Panel::bottom` で下端に固定する**（`app.rs::draw_app` / `detail_pane.rs::show`）

**結論**: `draw_app` が `ctx.content_rect().width() >= DETAIL_PANE_MIN_WINDOW_WIDTH`（1000）のときだけ `Panel::right("detail_pane")` を出す（既定幅 300、200〜600 で `resizable`）。中身は、見出し（形式バッジ・ファイル名）→ `ScrollArea`（フォルダ・場所・該当箇所）と、下端の `Panel::bottom("detail_pane_buttons")` の 3 ボタン（ファイルを開く / フォルダを開く / 場所をコピー）。未選択のときは「行をクリックすると詳細を表示」を出す。選択が絞り込みや折りたたみで見えなくなっても、`selected` が残る限りその行を表示し続ける。
**壊れ方**: 判定に `ui.available_width()` を使うと、ルートの余白ぶん内寸より小さくなり、1000 の境界がずれる。ボタンを `bottom_up` のレイアウトで下端に置くと、Tab 順（開く → フォルダ → コピー）と見た目の順が逆になる。入れ子の下端パネルは上から下へ描くので、見た目も Tab 順も一致する。
**トレードオフ**: (1) 1000 未満ではペインを出さない（トグルは設けていない）。1000 は spec と計画（D11）で決めた境界である。幅 1000 でペイン（既定幅 300）を出しても結果領域は 700 で、最小ウィンドウ幅の 700 を下回らない（最小ウィンドウ 700×420 で表のレイアウトをテストしている）。既定のウィンドウ幅 1100 では、ペインを引いた 800 の中に一覧の既定列幅の合計 796 が収まる（`results_view.rs` の `LIST_COLUMNS` のコメント、`app.rs` のテスト）。狭いウィンドウでは該当箇所を一覧の列でしか読めない。(2) 上段にハイライト付きの抜粋（`highlighted`。パーサーが検索時に作った前後を省略したもの）、下段に全文を折り返しで出す。全文の印は、`SearchController::start` が検索を始めた時点で保存した主検索パターン（`searcher::main_search_patterns`。パーサーに渡すものと同じ組み立て。PDF は fuzzy 版）で `matcher::mark_all_matches` が付ける（`detail_pane.rs::full_text_source` → `SearchController::full_text_markup`）。入力欄は検索後に変えられるので、フォームの値から組み直さず、検索時の値を保存する（2026-10-13。以前はこの理由で全文に印を付けていなかった）。パターンが無い（検索前・組み立て失敗）ときは印なしで出す。全文は先頭の 20,000 文字（`FULL_TEXT_MAX_CHARS`）だけを出し、切ったことを表示する。印も切った後の文字列に付けるので、切った位置では `$` や `\b` の判定が元の全文と変わりうる。印を付けた結果は選択行ごとに使い回す（DP-UI-15）。描画を `build_highlight_job` に変えたため、元テキストにもともと入っている `\x01` / `\x02` は、抜粋と同じく全文でも印として描かれる（パーサーはこの 2 文字を取り除いていない）。`full_text_source` から描画（`hit_text`）への受け渡しは kittest で守っていない（印の有無はアクセシビリティの名前に出ないため）。(3) 「ファイルを開く」は左ダブルクリックと同じ開き方（Excel / PowerPoint は読み取り専用の指定を付ける。Word などは OS の既定アプリ。DP-UI-5「開き方」）。編集可能で開くのは行の右ダブルクリック（DP-UI-5）。
**回帰テスト**: `detail_pane_appears_from_1000_wide` / `narrow_window_has_no_detail_buttons_even_with_a_selection` / `detail_pane_buttons_stay_above_the_status_bar_in_a_short_window` / `detail_pane_buttons_are_ordered_open_folder_copy_from_the_top` / `tab_moves_from_open_file_to_open_folder_then_copy` / `detail_pane_keeps_showing_a_filtered_out_selection` / `detail_pane_shows_both_the_excerpt_and_the_full_text` / `full_text_is_marked_with_the_search_pattern_only_after_a_search` / `full_text_is_cut_with_a_note_only_above_the_limit`（`detail_pane.rs`）、全文の印は `search_controller::tests::full_text_is_marked_with_the_patterns_of_the_last_started_search` / `full_text_marks_follow_the_width_setting_of_the_last_started_search` / `searcher::tests::main_search_patterns_are_the_ones_the_parsers_use` / `matcher::tests::mark_all_matches_*`（3 本）
**関連**: 永続化されるペインの幅は「永続化される UI 状態に注意」、`ScrollArea` の床は同節の `min_scrolled_size`。

#### DP-UI-8: **結果テーブルのキー操作は、表を組み立てる直前に `results_view::show` が処理し、キーごとに競合する相手への規則を決めている**（`results_view.rs`: `keys_enabled` / `handle_move_keys` / `handle_action_keys`、`app_logic.rs::navigate_selection`、`app.rs`: `AppState.text_edit_focused_at_frame_start`）

**結論**: ↑↓・PageUp/PageDown・Home/End で選択（`selected`）を動かし、Enter（開く）・Ctrl+C（場所のコピー）・Ctrl+E（フォルダを開く）を選択行に作用させる。処理は表を組み立てる直前に `results_view::show` で行い（`Table::scroll_to_row` が `.show()` より前の指定のため）、受け付けるのは「文字入力欄にフォーカスがなく、ポップアップが開いていない」ときだけ。キーごとに競合する相手（egui のフォーカス移動・検索語欄の Enter・`Event::Copy` と選択可能ラベル）が違うので、規則もキーごとに決める。操作の一覧は DP-UI-5 の表。
**壊れ方**: 競合の規則を落とすと、(1) ↑↓ で選択とフォーカスが同時に動く、(2) 検索語欄・ポップオーバー内の操作中に選択が動く、(3) 検索語欄の Enter で検索開始と選択行を開く操作が重なる、(4) Tab で寄せたセルの Enter でファイルが二重に開く、(5) `Key::C` を読む実装は実機の Ctrl+C を取りこぼす（kittest は egui-winit を通らないので `key_press_modifiers(COMMAND, Key::C)` では通ってしまう）。
**トレードオフ**: (1) 選択中の行があるグループを折りたたんでから ↓ を押すと先頭へ戻る（そのグループの見出しの次から続ける案は入れていない）。(2) Shift+↑↓ の複数選択・←→ によるグループの開閉・編集可能で開くキーは範囲外。(3) プロジェクトのテスト補助関数 `copied_text`（`crates/gui/src/test_support.rs`）は**最初の** `CopyText` を返すが、実機の egui-winit は全部を順に書き込み**最後が勝つ**。ラベル側のコピーはパスの終わり（`on_end_pass`）に出るので、`keyboard_copy_event_is_left_to_a_label_text_selection` は「横取りしなければ最初の `CopyText` がラベルの文字列になる」ことで横取りを検出している。
**回帰テスト**: 純粋関数は `navigate_down_and_up_skip_headers` / `navigate_stops_at_both_ends` / `navigate_home_and_end` / `navigate_page_down_snaps_forward_from_a_header` / `navigate_page_up_snaps_backward_from_a_header` / `navigate_page_up_snaps_forward_when_nothing_is_above` / `navigate_page_down_clamps_at_the_end` / `navigate_page_down_with_a_huge_page_does_not_overflow` / `navigate_page_up_lands_on_a_hit_row_directly` / `navigate_page_size_zero_moves_at_least_one_row` / `navigate_page_up_size_zero_moves_at_least_one_row` / `navigate_without_a_visible_selection_starts_at_the_first_hit` / `navigate_with_no_hit_rows_returns_none`（`app_logic.rs`）。キー操作は `keyboard_arrows_home_end_move_over_hit_rows` / `keyboard_arrow_after_tab_moves_the_selection_not_the_focus` / `keyboard_keys_are_left_to_the_focused_text_field` / `keyboard_keys_are_left_to_an_open_popover` / `keyboard_end_scrolls_the_last_row_into_view` / `keyboard_arrow_down_scrolls_to_the_row_below_the_view` / `keyboard_page_down_moves_about_one_page_and_scrolls` / `keyboard_enter_opens_the_selected_row` / `keyboard_enter_after_a_click_on_the_blank_opens_the_row` / `keyboard_enter_on_a_focused_cell_opens_that_cell_only` / `keyboard_enter_in_the_pattern_field_does_not_open_the_selected_row` / `keyboard_ctrl_e_opens_the_folder_of_the_selected_row` / `keyboard_copy_event_copies_the_location_of_the_selected_row` / `keyboard_copy_event_is_left_to_a_label_text_selection` / `keyboard_move_clears_the_label_selection_left_by_a_click` / `keyboard_action_keys_do_nothing_without_a_selection`（`results_view.rs`）。
**関連**: 操作の一覧は DP-UI-5、選択の保持は DP-UI-6、隠れた選択に作用する理由は DP-UI-7。

**移動と作用の規則**: 選択の移動とスクロールを同じフレームで行うため、`scroll_to_row` の行は表の組み立て前に決める。次の行の決定は純粋関数 `navigate_selection(rows, current, mv)`（`rows` は行番号ごとの「ヒットなら `results` のインデックス、見出し行なら `None`」。DP-SORT-9 と同じ置き方）。移動の対象は画面に出ているヒット行だけ（一覧は `view_cache.filtered_indices`、ファイル別は `ResultRow::Hit`。折りたたんだグループは自然に飛ばされる）。PageUp/PageDown は「表示行数（見出し行も 1 行）」で数え、1 ページ = `floor((available_height - HEADER_HEIGHT) / ROW_HEIGHT)`（最低 1、前フレームの値に頼らない）。着いた行が見出し行なら進む方向の最寄りのヒット行へ、無ければ逆方向へ寄せる。選択が無い・見えていないとき、↑↓・PageUp/PageDown・Home は最初のヒット行、End は最後のヒット行を選ぶ。Enter・Ctrl+C・Ctrl+E は `selected` が残っていれば隠れていてもその行に作用し（DP-UI-7 の詳細ペインとそろえる）、`None` なら何もしない。スクロールはキーで動かしたフレームだけ `scroll_to_row(row, None)`（マウスでの選択では動かさない。`clicking_a_half_visible_row_does_not_scroll_the_table`）。
**基本の条件**: 「文字入力欄にフォーカスがなく、ポップアップが開いていない」。判定は `ctx.text_edit_focused()` と `egui::Popup::is_any_open(ctx)`（`memory.any_popup_open()`。入力部のポップオーバーは `Popup::from_toggle_button_response` で開き、開閉を egui の memory に持つので拾える）。`Context::egui_wants_keyboard_input()` は**どのウィジェットにフォーカスがあっても true** を返す（`memory.focused().is_some()`）ので、文字入力欄だけの判定には使えない。`Context::any_popup_open()` はそのフレームのレイヤーを見る別の判定で、表の組み立て前にはまだ立っていない可能性があるので使わない。ツールチップは `memory.popups` を使わずエリアの表示状態で管理される（`tooltip.rs`）ため `Popup::is_any_open` は偽のまま、つまりマウスがセルの上で止まっていても移動キーは効く。
**キーごとの競合と規則**（egui 0.36.2 のソースで確認）:
- **↑↓**: `Memory::begin_pass` が、修飾キーなしの矢印キーを `FocusDirection::Up/Down` に変換し、フォーカス中のウィジェットから空間的に隣のウィジェットへフォーカスを移す。方向は**入力を受け取った時点で決まる**ので、こちらでキーを消費しても止まらない。ポップオーバー内のスライダーも矢印キーに反応する。そこで、選択を動かしたフレームでは `surrender_focus` でウィジェットのフォーカスを外す。移動先はフレームの終わりに `find_widget_in_direction` が決め、フォーカスが空なら何もしない（`self.focused_widget?`）ので、選択とフォーカスが同時に動く二重動作を防げる。副作用として、キーで動かした後の Tab は、フォーカスが無い状態からの Tab と同じく画面で最初にフォーカスを受け付ける部品から（Shift+Tab は最後の部品から）入り直す（egui `Focus::interested_in_focus`）。直前に寄せていたセルからは続かない。
- **PageUp/PageDown/Home/End**: 文字入力欄の外では egui に処理がない（`src/` を grep して確認。文字入力欄の `TextEdit` は Home/End を処理するが、`keys_enabled` で除外済み）。基本の条件だけで足りる。
- **Shift+↓ などの修飾キー付き**: `consume_key(Modifiers::NONE, ..)` は論理一致なので、Shift+↓・Alt+↓ も同じ移動として受け取る。許容する（Shift+↑↓ の複数選択は範囲外）。
- **Enter**: フォーカス中のリンクの `activated()`（`results_view.rs`）と、検索語欄の `handle_input_field_enter`（`app.rs`。検索を開始する）が競合する。**どのウィジェットにもフォーカスがない**（`memory.focused()` が `None`）ときだけ選択行を開く。Tab で寄せたファイル名・フォルダ・場所の上での Enter は従来どおりその部品が処理する（二重起動しない）。`consume_key(Modifiers::NONE, ..)` は論理一致なので、Shift+Enter・Alt+Enter でも開く（Shift+↓ と同様に許容する）。検索語欄は Enter を押したフレームのうちにフォーカスを手放すので、「文字入力欄にフォーカスがない」の判定には**フレーム先頭の値** `text_edit_focused_at_frame_start`（`draw_app` の先頭、`enforce_min_window_size` の直後で記録）も使う。これがないと、検索中（新しい検索が始まらず選択も消えない）に検索語欄の Enter が選択行も開いてしまう（検索開始と選択行を開く二重動作）。
- **Ctrl+C**: egui-winit は Ctrl+C を `Event::Copy` に変換し、**`Key::C` のイベントは出さない**（`is_copy_command` の分岐で `return` する）。選択可能なラベル（該当箇所のセル、詳細ペインの全文）も `Event::Copy` でコピーする。そこで `Event::Copy` を見る。文字入力欄では何もしない。ドラッグで選んだラベルの文字列があるとき（`ctx.plugin::<LabelSelectionState>().lock().has_selection()`）は、そちらのコピーを優先して横取りしない（ユーザー決定 2026-10-10: ラベルを優先）。それ以外は選択行の場所をコピーし、詳細ペインの「場所をコピー」と同じトーストを出す。
- **Ctrl+E**: 既存の割り当てなし。基本の条件だけ。`consume_key(Modifiers::COMMAND, ..)` も論理一致なので、Ctrl+Shift+E・Ctrl+Alt+E でも動く（Shift+↓ と同様に許容する）。

**ラベル選択の落とし穴**: egui の選択可能ラベルは 1 回のクリックで**幅 0 の選択**を作り（`selection = Some`）、範囲が空なら**ラベル全体**をコピーする（`selected_text` の `copy_everything`）。`has_selection()` は範囲の長さを見ないので、該当箇所の文字をクリックして行を選んだ直後の Ctrl+C は、場所ではなく該当箇所の全文をコピーする（egui の既定どおり。利用者向けの説明は `docs/KNOWN_LIMITATIONS.md`）。キーで選択を動かしたときは `clear_selection()` でラベルの選択を解除し、以後の Ctrl+C を場所にする（残すと、前に選んだ行の該当箇所の全文がコピーされる）。余白・場所のクリックはラベルの選択を解除する（egui の `clicked_something_else`）。`has_selection()` は前フレームの状態を反映するので、選択中のラベルがスクロールで画面外に出た直後の 1 フレームは、Ctrl+C が何もコピーしないことがある。


#### DP-UI-9: **eframe / egui の `clipboard` と `monochrome_emoji_fonts` は feature で明示する**

**結論**: `eframe` は `default-features = false` で使うので、egui 0.37 で既定側へ移った機能を明示する。`clipboard`（eframe）が無いと `copy_text` が OS のクリップボードへ届かず、`monochrome_emoji_fonts`（egui）が無いと 📁 🔍 ☰ などが □ になる。
**壊れ方**: どちらもビルドは通り、本番では黙って機能が落ちる。クリップボードは kittest の範囲外で（テストは `OutputCommand::CopyText` までしか見ない）、`cargo test` が通っても実機のコピーだけが壊れる。egui 0.36 では eframe が `egui-winit/clipboard` を常に有効にしていた。絵文字は `theme.rs` の字形テストと kittest の `MissingGlyphPolicy::Panic` が検出する。
**トレードオフ**: `system_fonts`（OS の絵文字フォント）も選べるが、見た目が 0.36 から変わるので採らない。同梱の絵文字フォントは 0.36 でも入っていた。

#### DP-UI-10: **`button_padding` と `interact_size.y` は egui 0.36 の値に固定する**

egui 0.37 で既定が `(4, 1)` → `(8, 2)`、`18` → `20` に広がった。列の既定幅（`default_column_widths_fit_their_headers`）とツールバー・チップ行の最小ウィンドウでの収まりはこの寸法を前提に決めてあるので、`theme::configure_fonts_and_text_styles` で元の値に戻す。

TextEdit の内側の余白は、0.36 ではウィジェット内の固定値 `(4, 2)` だったが、0.37 では `button_padding` から取る。固定したままだと欄が 2pt 低くなるので、`widgets.rs` の `TEXT_EDIT_MARGIN` で `(4, 2)` を明示する。回帰テストは `keyboard_page_down_moves_about_one_page_and_scrolls`（表の領域の高さが変わると 1 ページの行数が変わる）。

角丸（`corner_radius`）とダークテーマのボタンと入力欄の文字の色（`weak_bg_fill`・`fg_stroke`）の既定の変更は寸法に影響しないので、固定せず egui の新しい既定に従う。

#### DP-UI-11: **`row_ui` はクリップを表の本体の見える範囲に戻す**

**結論**: egui_table 0.11 は本体のクリップを「見える範囲 ∩ 列幅の合計」に狭めた。`results_view.rs` の行の背景・「N 件」の右寄せ・スクロールバーの除外帯（DP-UI-6）は `ui.clip_rect()` を見える範囲として使うので、`row_ui` の先頭で `ui.set_clip_rect(body_viewport)` して元の意味に戻す。`body_viewport` は `Table::show` の直前に残りの領域から見出し行の高さを引いて求める。
**壊れ方**: 戻さないと、列幅の合計より右が行として扱われない。行の帯と「N 件」が列の右端で切れ、右側の余白をクリックしても選択やダブルクリックが効かない。
**トレードオフ**: 戻すのは行の `Ui` だけで、セルはそれを継いでからセルの矩形に縮めるので、セルの外へははみ出さない。0.11 がクリップを狭めた理由である、端を越えたスクロール（ラバーバンド）中の隙間には、行の帯が描かれることがある（Windows のホイールでは起きず、タッチのドラッグだけ）。
**回帰テスト**: `double_click_on_a_column_border_does_not_open_the_file`、`focused_group_header_file_name_keeps_focus_when_the_folder_name_toggles`。

#### DP-UI-12: **Noto Sans JP は太さ（`wght`）を明示する**

**結論**: Windows の `NotoSansJP-VF.ttf` は可変フォントで、既定の太さは最も細い wght 100（Thin）。`system_fonts.rs::CANDIDATES` の `weight` で wght 400（Regular）を指定し、`Candidate::font_data` が `FontTweak::coords` に入れる。
**壊れ方**: 指定しないと、このフォントで描く字（主に日本語）が極細になる。欧文は egui 既定のフォント（Ubuntu-Light、Hack）で描かれるので太さが変わらず、差に気づきにくい。ライトテーマでは特に読みにくい。`theme.rs` のコントラスト比のテストは色の値だけを見るので、この問題を検出できない。
**トレードオフ**: フォントの設定はテーマ共通なので、ダークテーマの日本語も太くなり、Ubuntu-Light より重く見える。
**太さを変えるとき**: 文字送りは太さで変わりうる（HVAR あり）。wght 100 → 400 で GUI のソースに現れる字の幅は変わらないことを確認済みだが、ベトナム語のラテン文字など文書側の一部の字は変わる。行の高さは変わらない（MVAR なし）。
**回帰テスト**: `japanese_font_is_drawn_heavier_than_the_thin_default_weight`。

#### DP-UI-13: **描画は `glow`（OpenGL 2.0 以上）のままにし、起動に失敗したらダイアログで知らせる**（`main.rs` / `startup_error.rs`）

**結論**: `eframe` の描画は `glow`。OpenGL 2.0 を使えない環境では起動できない（2026-12-16、`vGPU` を無効にした Windows Sandbox で確認）。コンソールを持たない（DP-UI-2）ので、`run_native` が `Err` を返したら `rfd::MessageDialog` で知らせる。要件を添えるのは、アプリを作り始める前の描画の失敗（`OpenGL` / `Glutin` / `NoGlutinConfigs`）だけで、ほかの失敗は「エラーが起きたため終了します」にする。この 3 種類は毎フレームの描画でも返る（eframe 0.37.0 の `glow_integration.rs`）ので、種類だけでは起動の失敗か分からない。GL の初期化はアプリ生成より前に走るため、`run_native` に渡すクロージャが呼ばれたかで分ける。

**壊れ方**: ダイアログを出さないと、ダブルクリックしても画面に何も出ない。

**`wgpu` を見送った理由**（2026-12-16 の試作。`eframe` の feature を `glow` から `wgpu` に差し替えただけで、コミットしていない）: GPU の無い Sandbox でも起動し（WARP、DX12）、画面は同じだった。一方で、(1) 連続描画中は 16 論理コアのうち約 13 コアを使って 10.7fps（待機中の CPU は 0）。検索中は 100ms ごとに描き直すので検索と CPU を取り合うと考えられる（検索時間は未実測）。(2) exe が 29.1MB → 36.3MB。(3) `wgpu-hal` → `gpu-allocator` 経由で `windows` クレートが依存に入り、ウイルス対策の誤検知を避けるために除外しているという方針（`docs/SECURITY.md` S-8）と食い違う（検知への影響は未検証）。(4) GPU のある環境でも描画が Vulkan に変わり、待機中のメモリが約 107MB → 150〜160MB になる。

**見直すとき**: GPU が使えない環境で使う必要が出たら。CPU 描画のときに描き直しを減らすことと、`windows` クレートの扱いを併せて決める。内蔵 GPU の実機では確かめていない。

**回帰テスト**: `opengl_failure_states_the_requirement_and_the_cause` / `other_failure_does_not_blame_graphics` / `gl_error_after_start_does_not_state_the_requirement`（文面だけ。ダイアログの表示は Sandbox で目視）。

#### DP-UI-14: **ファイル・フォルダは、パスの文字列ではなく PIDL を渡して開く**（`src/shell_open.rs::open_path`）

**結論**: `SHParseDisplayName` で対象の PIDL（シェルがファイルやフォルダを指す ID）を取得し、`SEE_MASK_IDLIST` で `ShellExecuteExW` に渡す。PIDL を取得できなければ、文字列渡しには切り替えずに失敗とする。
**壊れ方**: 文字列を渡すと、拡張子のない `README`、フォルダ `docs`、拡張子に空白を含む `memo 1. gaiyo` を開いたときに、隣にある `README.bat` などが起動する（2026-12-26 に Windows 11 で、`ShellExecuteExW` への文字列渡しと、`open` クレート 5.4.5 が使う PowerShell の `Invoke-Item` の両方で再現）。
**開く前の検査**（`checked_path` と `open_path_with`）: 名前の末尾が `.` か空白のパス（Windows が別の名前に読み替える。`std::path::absolute` も末尾の `.` を落とすので、その前に調べる）、ドライブ文字で始まらないパス、実行系のファイルを断る。最後の 1 つは `open_file` の判定（`docs/SECURITY.md` S-15）との二重の防御で、実行系の拡張子を持つ名前のフォルダは開けるように、フォルダかどうかを PIDL の属性で見る（ディスクを見て調べると、PIDL を取得するまでに同名のファイルへ差し替えられうる）。
**スレッド**: 警告画面の表示中などに呼び出しが戻らないことがあるので、`app.rs::spawn_open` が専用のスレッドで実行する。失敗は `csv_inbox` に送り、時間で消える通知で出す（`show_error_toast` は表示中の保存エラーの通知を消すので使わない）。
**COM の維持**（`keep_com_alive`）: 最初に開くときに `CoIncrementMTAUsage` を呼び、プロセスが終わるまで COM を有効なままにする。COM を保持し続けるスレッドが無いまま、複数のスレッドが COM の初期化・`SHParseDisplayName`・解放を並行して行うと、まれに `Windows.FileExplorer.Common.dll` の中で `CO_E_SERVER_STOPPING`（0x80080008）の例外が処理されず、プロセスごと異常終了する（終了コード 0xc0000409）。アプリでは winit がメインスレッドで `OleInitialize` を呼んだまま保持するので、この対策が無くても起きないはずだが、それには依存しない。
**回帰テスト**: `shell_open.rs` の `tests`（隣に `.bat` を置き、開く直前の PIDL が元のファイルを指すことを見る。実際には開かない）。COM の維持は `com_stays_alive_after_the_opening_thread_ends`

#### DP-UI-15: **描画のたびに、結果の件数や本文の長さに比例する処理をしない**（`detail_pane.rs` / `results_toolbar.rs::done_row` / `app.rs::save_data`）

**結論**: 検索対象のファイルが結果の件数と本文の長さを決めるので、UI スレッドで毎フレーム行う処理は、それに比例させない。(1) 詳細ペインの全文は先頭 `FULL_TEXT_MAX_CHARS`（20,000）文字だけを描き、印を付けた結果は選択行が変わるまで使い回す。(2) 結果ツールバーの集計（`SearchController::summary`）は、結果とスキップの件数が変わったときだけ計算する。(3) 「結果を保存」は結果を複製せず、`Arc` の参照と行番号を保存用のスレッドに渡す。保存画面を開いている間に結果が変わるときは、`Arc::make_mut` が複製するので、保存されるのは画面を開いた時点の結果になる。使い回すものは、どれも `start_search` で消す。
**実測**（2026-12-27、release。1 フレームの時間）: 100 万文字の全文を選ぶと約 300 ms かかり、変更後は約 3 ms。80 万件の結果は約 170 ms から約 0.5 ms、1,000 語で 10 万件の結果は約 1,050 ms から約 0.8 ms になった。1,000 語のほうは語ごとに全件を走査していたため、語から件数への表を作って 1 回の走査にした。
**残る限界**: 印付けは、1 文字進むたびに末尾まで走査するよう細工した正規表現（`.*\x{10FFFF}|.` など）では、長さの 2 乗の時間がかかる。20,000 文字なら 0.3〜0.8 秒で、行を選んだときに 1 回だけかかる。
**トレードオフ**: 全文の 20,000 文字より後ろにある一致は、抜粋でしか見られない。一致の位置を結果に持たせていないので、一致の周辺を切り出すには UI スレッドで全文を照合し直す必要があり、採らなかった。完了時の並べ替え（1 回だけ）は件数に比例したまま、複数のスレッドで行う（`docs/PERFORMANCE.md`「結果テーブルのソート」）。
**回帰テスト**: `detail_pane.rs` の `full_text_is_cut_with_a_note_only_above_the_limit` / `full_text_is_marked_once_per_selected_row_and_cleared_by_a_new_search`、`app.rs` の `summary_is_recomputed_only_when_counts_change` / `save_data_shares_the_results_instead_of_copying_them` / `save_data_keeps_the_results_of_when_it_was_taken_after_a_new_search`、`result.rs` の `shared_results_are_copied_only_when_changed`、`search_controller.rs` の `term_hits_counts_each_row_once_and_gives_duplicate_terms_the_same_count`
**関連**: 抜粋の長さは DP-PARSER-15、行の仮想化は DP-UI-1、1 ファイルのヒットの上限は DP-PARSER-21。

#### DP-UI-16: **対象外の一覧は理由ごとの見出しでまとめ、エラーと対象外の件数は合計しない**（`app.rs::show_not_target_list`・`SkippedCache` / `app_logic.rs::group_by_reason`・`skipped_rows`）

**結論**: 対象外は数万件になりうるが、理由は数種類の固定の文言なので、理由の見出し（件数つき）でまとめ、最初は閉じておく。理由が 1 種類だけなら開いておく。エラーの理由はサイズやページ番号を含みファイルごとに違うので、まとめずにパスと理由の 2 列で出す。ボタンの件数を分けるのは、対処の要るエラーが対象外の件数に埋もれないようにするため。
**コスト**: 並べ替えとまとめは一覧を開いたときに 1 回だけ行う（2026-12-27、release の実測で 50 万件 約 0.2 秒）。毎フレームの処理は、表示中の行と理由の数にだけ比例する（DP-UI-15）。
**見出し**: 画面外の見出しも毎フレーム登録する。登録しないと、開いた一覧より下の見出しに Tab で移れない。
**2 列の幅**: `egui::Grid` は長いパスで列が広がり、スクロールで幅が変わるので使わず、行の矩形を分けて置く。
**見送った案**: 並べ替えのできる表を別ウィンドウで開く。確認だけの用途には大がかりなため。後から足せるように、まとめる処理は egui に依存しない `app_logic.rs` に置いた。
**回帰テスト**: `results_toolbar.rs` の `not_target_headers_start_closed_and_open_on_click` / `tab_reaches_headers_outside_the_visible_rows` / `popover_width_does_not_change_and_fits_the_minimum_window` / `skipped_lists_are_not_rebuilt_every_frame`

#### DP-UI-17: **`eframe` の `accesskit` を有効にし、画面の部品を UI Automation に公開する**（`app.rs::expansion_requested`）

**結論**: `accesskit` が無いと、`widget_info` で付けた名前や役割が exe から Windows に伝わらず、UI Automation からは部品が 1 つも見えない。kittest は feature に関係なく AccessKit のノードを作るので、テストが通っていても気づけない。有効にすると、スクリーンリーダーに部品の情報が伝わり、画面の確認も背景操作でできる。
**開閉する部品**: `set_expanded` で開閉状態を付けた部品には、UI Automation の `Invoke` が公開されず、操作は `Expand` / `Collapse` で届く。egui 0.37 はこの 2 つを処理しないので、部品の側で `has_accesskit_action_request` を見て開閉する。要求は次のフレームでまとめて処理されるので、複数の部品への要求が同じフレームに届いても、すべて反映する。処理しないと、状態は読めても操作できない部品になる。
**コスト**: 2026-12-28 の release の実測で、exe は 29.9 MB から 30.4 MB になった。10 万件の結果をスクロールしたときの CPU 時間は、操作 1 回あたり 2.2〜3.1 ms から 4.2〜5.6 ms に増え、ウィンドウの応答時間（中央値 7〜8 ms）は変わらなかった。egui は UI Automation のクライアントが接続するまでノードを作らないが、この計測ではクライアントの接続を排除しておらず、接続が無いときの CPU 時間は分けて測れていない。ノードは表示中の行の分だけ作られる（10 万件で約 100 個）。
**回帰テスト**: `results_toolbar.rs` の `assistive_technology_can_expand_and_collapse_a_header` / `requests_to_several_headers_in_one_frame_all_take_effect` / `assistive_technology_can_expand_a_header_outside_the_visible_rows`。feature の有無はテストで検出できないので、exe で確かめる。

#### DP-UI-18: **日本語フォントは exe に同梱せず、Windows のフォントを優先順に読み込む**（`system_fonts.rs` / `theme.rs::font_definitions`）

**結論**: Noto Sans JP、BIZ UDPGothic、Yu Gothic UI、MS PGothic の順に試し、使えるものを登録する。BIZ UDPGothic は収録字数が約 11,600 と少ないので、次に使える候補も登録して不足する字を補う。それ以外の候補は、1 つ登録したら打ち切る。同梱していた約 9.6MB の分だけ exe が小さくなる（実測は `docs/PERFORMANCE.md`「日本語フォントの読み込み」）。
**順序の理由**: Noto Sans JP は、以前同梱していたフォントと同じ書体なので先頭に置く。BIZ UDPGothic は、egui で描いて見比べたときに Noto Sans JP に近い濃さだった。Microsoft のフォント一覧では、Yu Gothic と MS Gothic は Windows 10 と 11 の標準のフォントで、BIZ UDPGothic は日本語の追加フォント。Noto Sans JP は一覧に載っていないので、入っている前提にしない。メイリオは、egui で描くと欧文と上下にずれ、日本語の追加フォントでもあるので候補に入れていない。
**壊れ方**: epaint は解析できないフォントを登録すると panic する（0.37.0 の `family.rs`）。そのため、登録の前に `has_glyphs` がそのフォントだけで「あ」「漢」をレイアウトし、panic するもの、字形の無いものを飛ばす。`catch_unwind` を使うので、リリースのプロファイルを `panic = "abort"` にすると、壊れたフォントで起動できなくなる。
**メモリマップで読む理由**: フォントは起動中ずっと保持するので、`Vec` に読むと、ファイルの大きさ（Noto Sans JP で約 9.6MB）だけ private のメモリが増える。`MappedFile` は読み取り専用でマップするので増えず、使わない部分は OS が捨てられる（実測は `docs/PERFORMANCE.md`「日本語フォントの読み込み」）。マップ中のファイルは Windows が短くさせない。中身の書き換えは防げないが、フォントフォルダへの書き込みには管理者の権限が要るので許容する。
**メモリマップのトレードオフ**: ファイルを開けても、ディスクの故障などで中身を読めないときは、次の候補へ進まずにアプリが終了する。マップした範囲の読み取りの失敗は Windows の例外（`EXCEPTION_IN_PAGE_ERROR`）になり、`catch_unwind` では捕まえられない。まれな故障で、exe 自身の読み込みでも同じことが起こるので許容する。
**検出できない壊れ方**: Noto Sans JP のファイルの後半だけが欠けていると、字形は読めるので飛ばされず、太さの指定が効かない極細の字で表示される（2027-01-02 に、ファイルを途中で切って確認）。起動はでき、Windows のフォントが途中で欠けることはまれなので、検査を足していない。
**フォルダの求め方**: `GetSystemWindowsDirectoryW` の結果に `Fonts` を付ける。環境変数 `windir`・`SystemRoot` は、起動する側が別のフォルダに差し替えられるので使わない。1 ファイルの上限は 64MB。
**トレードオフ**: 日本語の見た目が PC によって変わる。4 つとも使えない PC では日本語が □ になる（起動はする）。
**テスト用のフォント**: 列幅などのテストの結果が PC のフォントで変わらないように、`#[cfg(test)]` では `assets/NotoSansJP.ttf` を使う。ほかの候補を使ったときの画面の収まりは、自動テストでは検査していない。
**回帰テスト**: `system_fonts.rs` の `loading_stops_after_a_font_that_needs_no_supplement` / `unusable_fonts_are_skipped` / `mapped_file_has_the_same_bytes_and_is_released_on_drop`、`theme.rs` の `default_fonts_are_used_when_no_japanese_font_is_usable`。

### ビルド・依存管理

#### DP-BUILD-1: **依存クールダウンは 7 日（`.cargo/config.toml` の `registry.global-min-publish-age`）**

公開から 7 日未満の版はリゾルバが選ばない（Cargo 1.100 以降）。乗っ取られたアカウントから悪性の版が公開されても、見つかって取り下げられるまでの間に引き込まないようにする。Cargo.lock にある版はビルドでは保たれるが、`cargo update` は lock を作り直すので、7 日未満の版は古い版に戻る。緊急のセキュリティ修正で新しすぎる版が必要なときは、`CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` を付けて `cargo update --precise` で入れる。こうして入れた版も、公開から 7 日経つまでに普通の `cargo update` を実行すると黙って古い版に戻るので、その間は `cargo update -p` で対象を絞るか、同じ環境変数を付けて実行する。Dependabot は独自に依存を解決し、この設定は効いていなかった（2026-11-26 JST に公開 5〜6 日の walkdir 2.5.1・zip 9.8.1 の PR が開いた）。そのため `.github/dependabot.yml` の `cooldown.default-days` にも同じ 7 日を設定している（github-actions 側も同じ）。ただし Dependabot の cooldown は security updates には効かないので、security update の PR が 7 日未満の版を入れたときは、上の緊急修正と同じく普通の `cargo update` で戻らないよう注意する。

#### DP-BUILD-2: **`cargo deny` は Windows のビルドに入る依存だけを検査する（`deny.toml` の `graph.targets`・`about.toml` の `targets`）**

**結論**: 配布するのは Windows 版だけなので、`x86_64-pc-windows-msvc` に絞る。`Cargo.lock` には Linux や macOS でだけ使う依存も載り、絞らないと、配布物に入らないクレートの指摘で CI の `deny` ジョブが失敗する。`license.html` を作る `cargo about` も同じ範囲にする。`about.toml` だけ広いと、許可していないライセンスのクレートが他の OS 用の依存に入ったとき、CI は通るのに、リリースのジョブが `license.html` の生成で失敗する。
**きっかけ**: `eframe` の `accesskit`（DP-UI-17）で Linux 用の `zbus` 5.19.0 が `Cargo.lock` に入り、RUSTSEC-2026-0724 が指摘された。`accesskit_unix` 0.24.2 が `zbus ^5.19` を求めるので、修正の入った 6.9.0 以降には上げられない。
**トレードオフ**: 指摘を ID ごとに無視する方法では、Windows に関係のない指摘が出るたびに追記が要る。絞る方法では、Linux や macOS 向けにも配布するときに `targets` へ追加しないと、その依存が検査されない。
