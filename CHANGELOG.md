# OfficeGrep 変更履歴

---

## 2026-12-23 公開した版で保存した条件ファイルを、以後の版でも読めるように守ることにした

**背景:** 未公開だったあいだは、条件ファイル（セッション JSON）の互換は不要としていた。v0.1.0 を公開して、利用者の手元にこのファイルが残るようになったので、古いファイルを新しい版で開く向きだけを守ることにした（`ARCHITECTURE.md` DP-SESSION-7）。アプリの動作は変わらない。

**テスト:** 保存した値が、対応する今の項目に入ることを、`FormState` の 25 項目すべてについて確かめる統合テストを 1 件足した（`tests/integration/session_migration.rs`）。これまでのテストで改名に気づけたのは、`folder_path` と `use_regex` の 2 項目だけだった。最初に書いたテストは「読むと既定値から変わるか」だけを見ていて、旧名を別の項目に付け間違えても通ったので、レビューの指摘を受けて書き直した。

**確認済み:** 次のように壊すと、どれも落ちる: 1 項目の改名、全項目の改名、`alias` の付け間違い、2 項目の `alias` の入れ違い、2 つの名前を 1 つの項目に統合、型の食い違い、テストの値を既定値と同じにする、テストに無い項目がある。旧名を `alias` で残した改名では通る。テストの JSON の 25 項目は、v0.1.0 の `FormState` と過不足なく一致する。`cargo test --workspace` は失敗 0 件、`cargo lint` は警告 0 件、`cargo fmt --check` は差分なし。

**未確認:** 公開した v0.1.0 の exe で実際に保存したファイルの読み込み。

---

## 2026-12-18 CI とリリースのワークフローのアクションを、すべてコミット SHA に固定した

**CI / リリース:** 2026-10-22 に `release.yml` のサードパーティのアクションを SHA に固定したときは、`actions/checkout` を「GitHub 公式なので」タグのまま、`ci.yml` を「書き込み権限がないので」対象外にしていた。公開後に、タグを付け替えるサプライチェーン攻撃（2025 年の tj-actions、CVE-2025-30066 など）への対策として、例外をなくした。`release.yml` の `actions/checkout`（v7.0.1）と、`ci.yml` の 5 種類 7 か所（`actions/checkout` v7.0.1 ×3、`dtolnay/rust-toolchain`、`Swatinem/rust-cache` v2.9.3、`EmbarkStudios/cargo-deny-action` v2.1.5、`crate-ci/typos` v1.53.0）を 40 桁の SHA にした。固定した SHA は、それまでのタグが指していたコミットと同じで、それぞれ本家のリポジトリのタグ（`git ls-remote --tags`）と一致することを確かめた（フォークのコミットではない）。`ci.yml` の `dtolnay/rust-toolchain` は `release.yml` と同じく `master` の SHA に固定し、`toolchain: stable` を入力で渡す（`@stable` ブランチの先頭は `master` の履歴の外にあるため）。

**残る点:** `cargo-deny-action` は Docker 型で、実行時に Dockerfile からイメージを作る。ベースイメージは digest で固定されているが、cargo-deny 本体（0.22.2）はリリースからチェックサムなしで取得し、`apk add`（bash・curl・git など）も版を固定せずに入れているので、アクションの SHA 固定ではそこを守れない（読み取り専用のジョブなので影響は小さい）。

**未確認:** push 後の CI と、次のタグでの `release.yml` の実行。

---

## 2026-12-18 docx の場所の表示で同じ語が重なるのを直した

**バグ修正:** docx のヘッダー/フッター・脚注・文末脚注・文書パーツ・コメントで、`location` に区分名（`sheet_or_section`）と同じ語を入れていたため、場所の列が「ヘッダー ヘッダー 段落1」「脚注 脚注[1]」「コメント コメント」のように重なっていた（CSV 出力の 2 列も同じ）。スクリーンショットの準備中に見つけた。`location` から区分名を外し、段落は本文と同じ `段落N`、表は `表T[行R列C]` にした（脚注などの `[N]` 表記もやめた）。コメントは通し番号 `N`（本文が空のコメントは数えない）にした。

**表示:** 本文以外の行に添える種別タグを、区分名か場所と同じ語なら出さないようにした（`app_logic.rs::kind_tag`。docx のコメントの「コメント 1 コメント」、pptx のコメントの「… コメント コメント」の重なりを消すため）。一部だけ重なる語（区分「ヘッダー」とタグ「ヘッダー/フッター」）は残す。同じ規則で、docx のテキストボックス・フィールドコード・グラフ・図表・脚注・文末脚注・文書パーツと odt のコメントのタグも出なくなる（どれも同じ語が場所に残るので情報は減らない）。表計算（xlsx / xls / ods）は比べずに常にタグを出す。区分名がシート名（利用者が付けた名前）なので、シート「コメント」の B2 でセルとコメントが両方ヒットすると、タグを消した場合に 2 行とも「コメント!B2」になって見分けられなくなるため（レビューの指摘）。

**テスト:** `kind_tag` の lib テスト 6 件、docx のコメント番号・ヘッダー段落・脚注/文末脚注段落の location の統合テスト 3 件、コメント番号の lib テスト 1 件（ミューテーション検査で `i + 1` → `i * 1` が missed だったため）を足した。変更部分のミューテーション検査は 14 件中、caught 10・unviable 3・missed 1（上記の lib テストを足した後は未再実行。足したテストが同じ変異で落ちることは手で確かめた）。

**文書:** README の冒頭に画面のスクリーンショット（`docs/images/screenshot.png`。架空のダミー文書を検索したもの）を載せた。撮り直した画面で、docx のコメントが「コメント 1」、ヘッダーが「ヘッダー 段落1　ヘッダー/フッター」と表示されることを確かめた。

**未確認:** 脚注・文末脚注・文書パーツの実画面での表示（ダミー文書に含まれない）。文末脚注と文書パーツの表セルの location を確かめるテストは無い（脚注とヘッダーの表セルはある）。

---

## 2026-12-18 README に動作環境の OS を書いた

**文書:** README の「使い方」に、動作環境として Windows 10 / 11（64 ビット）を書いた。これまでは OpenGL 2.0 以上の要件だけだった。最初のリリースの本文と揃えるため。

**未確認:** Windows 10 の実機での動作。

---

## 2026-12-18 公開前のレビューで見つかった点を直した

**バグ修正:** `.xls` で、最初のデータが A1 以外にあるシートのセル位置が、使用範囲の左上からの位置で表示されていた（B3 のヒットが「A1」になる。CSV 出力と「場所をコピー」も同じ）。calamine の `Range` は使われている最小の行・列から始まるので、その始点を足して絶対位置にした（`excel/xls.rs::matching_cells`）。

**セキュリティ:**
- S-9: `\??\UNC\host\share` のような NT 名前空間の接頭辞 `\??\` で始まるパスも拒否する（先頭 2 文字だけを見る判定をすり抜けていた）。`\??\C:\...` も拒否する（`docs/SECURITY.md` S-9）。
- S-15: 開くと実行・接続されうる拡張子を 16 個足した（`.theme` `.themepack` `.desktopthemepack` `.searchConnector-ms` `.pyz` `.pyzw` `.wsb` `.rdp` `.website` `.iqy` `.slk` `.jnlp` `.appinstaller` `.sh` `.ahk` `.au3`）。
- CI: `actions/checkout` に `persist-credentials: false` を付け、トークンを `.git/config` に残さない（依存クレートのビルドスクリプトから読めないように）。`ci.yml` は `permissions: contents: read` を明示した。

**経緯:** 公開前に、差分のレビューと、`claude-security` プラグインのスキャン（検証の前に中断した候補）から拾った。候補の大半を占める、細工したファイルでのメモリ・CPU の消費は今回の対象外。

**確認済み:** 追加したテストは実装前に失敗し、実装を戻すと落ちることを確認（`.xls` はメモリ上の `Range` で、始点 (2,1) のシートで旧実装は `A1`/`C2`、新実装は `B3`/`D4`）。`cargo test --workspace`、`cargo lint`、`cargo fmt --check`。ワークフローは YAML として読めることを確認。

**未確認:** 実際の `.xls` ファイルでの表示（fixture がない）。`\??\UNC\...` を Windows が実際に SMB 接続として開くか。ワークフローの変更は GitHub 上の実行で未確認。

---

## 2026-12-16 起動に失敗したら、ダイアログで知らせるようにした

**変更:** `eframe::run_native` が失敗したら、`rfd` のメッセージダイアログを出して終了する（`startup_error.rs`）。アプリを作る前の描画の失敗には、OpenGL 2.0 以上が必要なことを添える。README と `docs/KNOWN_LIMITATIONS.md` に要件を書いた（`ARCHITECTURE.md` DP-UI-13）。依存は増やしていない。

**経緯:** 仮想 GPU を無効にした Windows Sandbox で、終了コード 1 で終了し、画面には何も出ないことを確認した。CPU で描画できる `wgpu` への切り替えは試作して見送った（実測は DP-UI-13）。

**確認済み:** 文面のテスト 3 件（実装前に失敗することを確認）。`cargo test --workspace`、`cargo lint`、`cargo fmt --check`。release ビルドで、仮想 GPU なしの Sandbox にはダイアログが出て、仮想 GPU ありでは起動すること。

**未確認:** 物理 PC や、リモートデスクトップ越しでの失敗のしかた。

---

## 2026-12-16 重複した関数と、要らなくなった指定を整理した

**変更:** `input_panel.rs` の `text_differs` を削除し、同じ中身の `app_logic::text_changed` を公開して使う。使われるようになっていた `test_support.rs` の `click_at` から `#[allow(dead_code)]` を外した。失敗しない `pdf.rs` の `search_pdf_text` は、`Result` をやめて `Vec` を返す。挙動は変えていない。

**確認済み:** `cargo test --workspace`、`cargo lint`、`cargo fmt --check`。

---

## 2026-12-16 calamine を 0.40 に更新し、.xls のセル数に上限を設けた

**変更:** calamine 0.39 → 0.40（`cfb` 0.16 → 0.17）。`.xls` を開くときに `XlsOptions::max_cells` で、ブック全体のセル数（空セルを含む。値の範囲と数式の範囲を別々に数えた合計）を 4,000 万に制限した。超えるファイルは、超えた時点のシートの配列を確保せずにエラーになり、スキップ一覧に載る。

**経緯:** `.xls` は開く時点で全シートが配列になるので、数 KB のファイルでメモリを大量に確保させる経路が残っていた（0.39 の上限はシートごと）。0.40 でブック全体の上限が指定できるようになった。上限の値はユーザー決定。値だけのシートなら、最大サイズ（65536 行 × 256 列）2 枚分は通る（数式の多いシートはそれより早く上限に届く）。

**影響:** calamine 0.40 の修正で、コードページ 1252 などの 1 バイトのコードページを宣言する `.xls` の文字列に NUL が挟まらなくなり、先頭の BOM 文字が残るようになった。曜日・仏暦・和暦の年・元号の記号だけの書式のセルは、日付の書き方で照合される（xlsx とは判定が異なる。`ARCHITECTURE.md` DP-PARSER-14）。いずれも calamine の変更履歴とソースによるもので、当方の実ファイルでは確かめていない。

**確認済み:** 上限を超える合成ファイルのテストを先に足し、実装前は開けてしまうことを確かめた。`cargo test --workspace`、`cargo lint`、`cargo fmt --check`。上限ぎりぎり（約 3,998 万セル）の合成ファイルで、release のテストバイナリのピークは約 2.4GiB。

---

## 2026-12-16 バックグラウンドモードを廃止し、自動のスレッド数をコア数の半分にした

**変更:** 「詳細」の「バックグラウンドモード（CPU優先度を下げる）」と `SearchCriteria::background_mode` を削除した。「並列スレッド数」の 0（自動）は、常に `max(1, 論理コア数/2)` になる（`searcher.rs::auto_thread_count`）。CPU の優先度を下げるコード（`SetThreadPriority` の FFI と、rayon の `spawn_handler`）は削除した。全力で検索したいときは、スレッド数を増やす（`ARCHITECTURE.md` DP-SESSION-2）。

**経緯:** 残課題の洗い出しで、既定の設定（タイムアウト 60 秒）ではパースするスレッドが通常の優先度で動いていて、README・ユーザーガイド・画面の説明と食い違うことが分かった。優先度を引き継ぐ修正は、全コアが使用中だとタイムアウトのスキップが増えるため保留していた。説明を直す方針にすると、このモードの実質の効果はスレッド数の制限だけになるので、チェックボックスごと廃止した（ユーザー決定）。

**影響:** 初期設定のスレッド数は変わらない。全コアで検索するには、以前はチェックを外し、今はスレッド数を指定する。どちらも次の起動では初期値に戻るが、指定したスレッド数は、条件をセッションに保存して読み込めば復元できる。

**確認済み:** 自動のスレッド数を見るテストを先に足し、旧実装で落ちること（16 コアで 16、期待は 8）を確かめた。`cargo test --workspace`（lib 617・統合 413・gui 263）、`cargo lint`、`cargo fmt --check`、`typos`。

**未確認:** 実機での画面の見た目（「詳細」ポップオーバー）。

---

## 2026-12-16 yank された版を解消し、semver 互換の依存更新をまとめて取り込んだ

**変更:** 絞らない `cargo update` を実行した。yank されていた serde・serde_core・serde_derive 1.0.229 → 1.0.230 と pin-project-lite 0.2.17 → 0.2.19 が解消した。ほかに jiff 1.1.1・sha2 0.11.3・memchr 2.8.4・unicode-segmentation 1.14.0 などの互換更新が入り、変わったのは `Cargo.lock` だけ。`windows-sys` / `windows-link` 0.101.0 が依存ツリーに加わり、`windows-sys` 0.101.0 は Windows 向けでもコンパイルされる（`pdf_oxide` → `env_logger` → `anstream` 経由）。

**確認済み:** `cargo deny --all-features --workspace check` が通り、yank の警告が無くなった。`cargo lint`、`cargo test --workspace`（失敗 0 件）。

---

## 2026-12-15 図形名・代替テキストが二重にヒットする問題と、非表示の図形が除外されない問題を直した

**修正:** xlsx・docx・pptx の図形名（`cNvPr` / `docPr` の `name`）と代替テキスト（`descr`）の収集に、2 つの欠陥があった。(1) `mc:AlternateContent` の `mc:Choice` と `mc:Fallback` の両方に同じ図形があると、同じ名前・代替テキストが 2 回ヒットした。(2) 「非表示…を除く」を ON にしても、`hidden="1"` の図形がヒットした。図形専用の `collect_shape_attr_values` を `xml_util.rs` に新設し、`mc:Fallback` の中は読まず、`exclude_hidden` のときは `hidden="1"`／`"true"` の図形を除くようにした（`ARCHITECTURE.md` DP-XML-11）。呼び出し元 6 か所（3 形式 × 名前・代替テキスト）を差し替えた。表名・スライサー名・セクション名の汎用 `collect_attr_values` は変えていない。

**経緯:** 旧履歴の図形名追加（A3）を `/eval-builder` で `/code-review` にかけたときの指摘（3 回中 3 回、ユーザーが real と判定）。直し方は、汎用関数に判定を足す案と、専用ハンドラーに分ける案があり、後者を選んだ（ユーザー決定）。

**確認済み:** 合成 XML のテスト 15 件を足した（`xml_util.rs` に単体 9 件、3 形式の `truncation_tests` に各 2 件）。先に旧挙動のスタブで流して、図形名・代替テキストの重複と非表示の除外を見るテスト 11 件が落ちることを確かめた。Fallback の深さの加算、`hidden` の判定、`exclude_hidden` の条件、自己閉じの `Fallback` の扱いを、それぞれ壊してテストが落ちることも確かめた。`cargo test --workspace`（lib 619・統合 414・gui 263）、`cargo lint`、`cargo fmt --check`。`cargo mutants --in-diff` は 37 件中 caught 28・missed 0・unviable 9（`MatchResult` が `Default` を持たず、入口関数を `vec![Default::default()]` に置き換える変異はコンパイルできない）。

**未確認:** 実ファイルでの再現はしていない。`tests/fixtures/GIF/` の Office ファイル 37 件には、Fallback 内の名前付き図形も `hidden="1"` の図形も無かった。「Office が Choice と Fallback の両方に図形を書く」は一般知識で、裏を取っていない。次の 2 点は直していない（`docs/KNOWN_LIMITATIONS.md` に書いた）。非表示にしたグループの中の図形（図形自身に `hidden` が付いていないもの）と、docx の変更履歴で削除された `docPr`。

---

## 2026-12-14 IME の変換を始めた直後のキーが英字としても入る問題を直した

**修正:** 非力なノートPCで、日本語入力で変換を始めたキーの直後に次のキーをすばやく打つと、そのキーが IME に入ると同時に英字としても入り、表示が「wくぇｒｔｙ」のように崩れていた（`qwerty` と打った場合）。`eframe::App::raw_input_hook` で、変換中に届いた `Text` イベントを捨てるようにした（`drop_text_during_ime_composition`。仕組みと変換中の判定は `ARCHITECTURE.md`「IME 制御」）。

**確認済み:** 原因は、時刻つきのイベントログを出す調査用ビルド（本番のコードには入れていない）を実機で動かして特定した。修正を入れた調査用ビルドでは、同じ競合が 2 回起き、2 回とも `Text("w")` が捨てられて `Commit("くぇｒｔｙ")` だけが残った。IME をオフにした英字入力は 6 文字とも届いた。テストは `ime_text_filter_tests` の 9 件（実機ログのイベント列をそのまま流すものを含む）。`cargo test -p office_grep_gui`、`cargo lint`、`cargo fmt --check`。

**未確認:** 二重に届く `Text` が、Preedit より前に並ぶ順序で届く場合はまだ見ていない（実機では 2 回とも Preedit の後だった）。その順序だと捨てられない。日本語以外の IME（韓国語で音節の確定と同じバッチに空白などの `Text` が並ぶ場合）や、MS-IME の「テンキーは常に半角」の設定で、正当な `Text` が変換中に届いて捨てられるかどうかも見ていない。

---

## 2026-12-13 性能の文書から実験ノートの部分を削り、結論と実測値だけにした

**文書:** `docs/PERFORMANCE.md` の 2 節を縮めた（536 行 → 403 行）。「file_not_contains（ファイルレベル除外）の結合最適化」は、各回の計測値・ベンチの手順・初回計測の誤りの経緯を、N ごとの中央値の表と、再現するときの注意（`target_*` と `include_subfolders` を明示する）にまとめた。「テスト実行時間」は、CI のステップ別の内訳と各実行の識別を、効果の表とコスト・未確認の項目にまとめた。消した詳細の参照先として、縮める前の版（`git show 99f2acb:docs/PERFORMANCE.md`）を各節に書いた。コードと設定は変えていない。

**確認済み:** 見出し「テスト実行時間」は残してあり、`Cargo.toml` のコメントからの参照は切れていない。表の数値は縮める前の版の値を丸めたもの（371.36 ms → 371 ms など）。全行の行末は CRLF のまま、`typos` と `git diff --check` は通った。

## 2026-12-10 検索パターンの長さ上限（S-4）を文字数で数えるようにした

**修正:** 検索パターン 1 本あたりの長さ上限（1000 文字、`docs/SECURITY.md` S-4）を、バイト数で数えていた。そのため、日本語では 334 文字（1002 バイト）以上で「パターンが長すぎます（最大 1000 文字）」と表示され、弾かれていた。S-7 と同じく、文字数で数えるように直した。コンパイル後の正規表現の大きさは、これまでどおり `size_limit`（10 MB）で別に止める。

**文書:** `size_limit` を「DFA サイズ上限」と書いていた箇所（SECURITY.md S-4、KNOWN_LIMITATIONS、ARCHITECTURE、コードのコメント）を、「コンパイル後のサイズ上限」に直した。regex 1.13.2 のソースのドキュメントによれば、`size_limit` はコンパイル後の正規表現の大きさの上限で、遅延 DFA のキャッシュの上限は別の `dfa_size_limit` である。

**確認済み:** テスト `build_pattern_length_limit_counts_chars_not_bytes`（「あ」1000 文字は通る・1001 文字は弾く。全角半角の区別の有無で両方）を足し、修正前は落ちることを確かめた。`cargo test --workspace`（lib 604・統合 414・gui 254）、`cargo lint`、`cargo fmt --check`。`cargo mutants --in-diff` は 5 件すべて caught。

---

## 2026-12-10 フィルタ欄の長さ上限（S-7）を文字数で数えるようにした

**修正:** ファイル名フィルタ・除外ファイル・フォルダ除外・「含まないファイル」の 4 欄の長さ上限（200 文字、`docs/SECURITY.md` S-7）を、バイト数で数えていた。そのため、日本語では 67 文字（201 バイト）以上で「フィルタパターンが長すぎます（最大 200 文字）」と表示され、検索が止まっていた。文字数で数えるように直した。

**確認済み:** テスト `enumerate_s7_glob_length_limit_is_200_chars_for_each_of_four_fields` に「あ」200 文字（通る）と 201 文字（止まる）を足し、修正前は落ちることを確かめた。`cargo test --workspace`（lib 603・統合 414・gui 254）、`cargo lint`、`cargo fmt --check`。`cargo mutants --in-diff` は 9 件すべて caught。

---

## 2026-12-10 データ中の生の制御文字がマッチの印と衝突する問題を直し、ファイルの絞り込みのテストを足した

**修正:** 抽出したテキストに生の `\x01`/`\x02` があると（XML に生で書かれた制御文字、テキストファイルなど）、マッチの印として扱われ、表示が崩れたり、CSV に偽の `【】` が出たりしていた。印を付ける前と、結果を送る出口で U+FFFD（`�`）に置き換えるようにした（`ARCHITECTURE.md` DP-PARSER-7）。

**テスト:** `searcher.rs` の `enumerate_target_files`（サイズ上限・更新日時・S-7 の長さ上限・フォルダ除外・ファイル名フィルタ）に lib テストを 6 件足した。これまでの検証は結合テストだけで、ミューテーション検査（lib テストだけで判定する）では 34 件が見逃しになっていた。本番コードは変えていない。

**確認済み:** `cargo test --workspace`（lib 603・統合 414・gui 254）、`cargo lint`、`cargo fmt --check`。`cargo mutants -f src/searcher.rs -F enumerate_target_files` で 55 件中 caught 52・missed 0・unviable 3（let チェーンの `&&` → `||` がコンパイルできない変異）。

---

## 2026-12-10 黙って抜けていた検索対象と、黙って無視されていた入力を直した

**修正（パーサー）:**
- XML の本文で、数値文字参照（`&#12354;`・`&#x3042;`）を文字に戻して検索するようにした。これまでは捨てていたので、`東京&#12354;大阪` は `東京大阪` として検索されていた。未定義の実体参照（`&foo;`）、制御文字を指す参照（`&#1;` など）、解決できない参照（`&#0;` など）は、書かれたままの形で残す。制御文字を戻さないのは、検索結果のマッチマーカー（`\x01`・`\x02`）と衝突するため（`ARCHITECTURE.md` DP-XML-10）。
- CDATA の中身を検索するようにした（例: docProps の `<dc:title><![CDATA[A & B]]></dc:title>`）。
- 属性の値（図形の代替テキスト・スライサー名など）も、本文と同じ規則で参照を戻すようにした。これまでは未定義の参照や `;` の無い `&` が 1 つあると、値全体が空になっていた。
- docx に本文のパート（`word/document.xml`）が無いとき、0 件の正常終了にせず、スキップ一覧に警告を出すようにした。ヘッダー・コメントなど他のパートは検索を続ける（`ARCHITECTURE.md` DP-PARSER-16）。

**修正（入力）:**
- 更新日時が `YYYY-MM-DD` の形式でない値、サイズ上限・タイムアウトが数字でない値は、黙って「制限なし」や既定値にせず、検索を始めずにステータスバーで知らせるようにした。空欄はこれまでどおり許可する。
- フォルダ除外に無効なグロブ（例: `[abc`）があると、エラーで知らせるようにした。除外ファイルの無効なパターンと同じく、残りの有効なパターンで検索は続ける。

**テスト:** `xlsx_comment_s5_path_traversal_rejected` が恒真だった。悪意のある Target の先にエントリが無く、Target 名に `comments` も含まれず、S-5 のガードに届く前に読み飛ばされていた。正規化後の場所にヒットする中身を置き、ガードを外すと落ちることを確かめた。

**確認済み:** `cargo test --workspace`（lib 589・統合 414・gui 254）、`cargo lint`、`cargo fmt --check`。新しいテストは、それぞれ実装の分岐を外すと落ちることを確かめた。

**未検証:** 実際の Office ファイルで数値文字参照・CDATA・未定義の参照が現れる頻度。docx の本文パートの判定は `word/document.xml` の固定パスで行っており、`_rels/.rels` が別の名前の本文パートを指す docx では、本文があっても警告が出る（そのような docx は、これまでも本文を検索していなかった）。

---

## 2026-12-10 CI に綴りの検査（typos）を足した

**追加:** `.github/workflows/ci.yml` に `typos` ジョブ（`ubuntu-latest`、`crate-ci/typos@v1.53.0`）を追加した。設定はリポジトリ直下の `_typos.toml`（新規）で、誤検知だけを理由のコメント付きで除いている。正当な使い方が多い `odf`・`flate`・`ba` は語として許可した。ODF の名前空間（`fo:color` など）と NFD テストの文字列 `"caf\u{e9}"` は、語ごとには許可せず、その書き方にだけ当たる正規表現（`extend-ignore-re`）で除いた。前者の語は of/for の打ち間違いとして拾い続けるためである。`CONTRIBUTING.md`「品質チェック」に 1 段落足した。

**版の固定:** typos は版が上がると辞書が増え、コードを変えなくても指摘が出る。そのためメジャー版のタグでなく `v1.53.0` に固定した。版上げは Dependabot（github-actions、毎週）の PR で届き、その PR の CI で 0 件を確かめてから取り込む（ジョブのコメントに記載）。

**確認済み:**
- 追加前の指摘は 169 件で、すべて誤検知だった（`ODF`/`odf` 152、`BA`/`ba` 7、`flate` 4、NFD テストの文字列 4、ODF の名前空間 1。本物の綴り間違いは 0 件）。`_typos.toml` を置いた状態で、手元の typos-cli 1.53.0 の指摘が 0 件になる。
- `ci.yml` を YAML として読み込み、ジョブが `check`・`deny`・`typos` の 3 つになることを確かめた。`v1.53.0` タグが `crate-ci/typos` に実在することを GitHub API で確かめた。

**未検証:** GitHub Actions 上での実行（push 後の初回の CI で確かめる）。

---

## 2026-12-09 serde_json と calamine の脆弱性 advisory に対応した

**更新:** `cargo deny` の advisories が失敗していた 4 件に対応した。
- serde_json 1.0.154 → 1.0.157（RUSTSEC-2026-0649・0650・0659）。1.0.157 は公開から 2 日なので、`ARCHITECTURE.md` DP-BUILD-1 の緊急手順（`CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow cargo update -p serde_json --precise 1.0.157`）で入れた。DP-BUILD-1 によれば、公開から 7 日経つ 2026-12-14 より前に絞らない `cargo update` を実行すると、advisory の修正前の版に戻りうる（この場面での動作は未確認）ので、その間は `-p` で対象を絞る。
- calamine 0.38 → 0.39（RUSTSEC-2026-0628。細工した .xls でのパニックと巨大な確保）。0.40.0 は公開から 2 日なので見送った。0.39 で CFB の処理が `cfb` クレートに移り、`cfb`・`fnv` が依存に加わった。lock の再解決で、arboard・errno・rustix 1.1.6・tempfile・winapi-util・winreg の windows-sys の参照先が、もともと lock にあった 0.61.2 に寄った（新しい版は入っていない）。

**テスト:** `excel/xls.rs` の手組みの CFB は、`cfb` クレートの検証に通るよう、ヘッダーの mini stream cutoff（4096）と、ディレクトリのエントリの種別・兄弟・子のリンクを書くようにした。エラーを確かめる 2 本は、新しい実装のエラー文言（`failed to fill whole buffer`・`DIFAT chain includes duplicate sector index 0`）で照合する。どちらも、欠陥を取り除いたフィクスチャでは落ちることを確かめた。`searcher.rs` のタイムアウト 0 でパニックしたファイルのテストは、パニック源だった切り詰めた .xls が 0.39 でエラーになったので、`cfg(test)` の注入口（`PANIC_INJECTION_FILE_NAME`）に替えた。

**影響:** .xls の鎖の循環と Dimensions による確保は直った。全シートを密な配列で持つ経路は、シートの値・数式の範囲ごとに 1 億セルの上限つきで残る（`ARCHITECTURE.md`「外部依存クレート一覧」の calamine の行、`docs/KNOWN_LIMITATIONS.md`）。

---

## 2026-12-07 途中で壊れた XML の結合テストと、利用者向けの説明を足した

直前の「途中で壊れた XML を、黙って打ち切らず、警告またはエラーで知らせるようにした」（`ARCHITECTURE.md` DP-XML-9）の残りの作業。本番コードは変えていない。

**足したもの:**
- `tests/integration/xml_truncation.rs`（12 件）。`start_search` を通して、パーサーからスキップ一覧までを確かめる。docx・pptx・xlsx（シート 1 つが壊れる／重要な 4 パートが壊れる）・odt / ods / odp（`content.xml` が壊れる）・odp（マスター側の `styles.xml` が壊れる）と、それぞれの整形式の対照。切り方は「閉じタグの欠落」と「終了タグの不一致」の 2 通り。
- `docs/KNOWN_LIMITATIONS.md` に「途中で壊れた XML は、読めたところまでしか検索されない」、`docs/PARSERS.md` の制限事項に 1 行、`docs/TESTING.md` のファイル一覧に 1 行。

**確認済み:**
- 本番コードを 1 件ずつ手で壊して、結合テストが落ちることを確認した。`run_xml_loop_with` の `Eof` の深さ判定・`Err` の分岐、`require` を `Ok` を返すものに変更、`absorb` が理由を記録しない変更、docx・pptx・xlsx の `absorb` の全箇所、odp の `absorb`、xlsx の `require` 3 パート、ODF `content.xml` の `require`。
- 落ちなかった変異: docx・pptx・xlsx で、同じパートを複数の抽出関数が `absorb` するため、1 か所だけを変えても残りの呼び出しが警告を記録する（全箇所を変えると落ちる）。xlsx の `workbook.xml` は、最初のテストの入力に `workbookPr` が無く、`parse_date1904` の `require` が同じエラーを返していたため、シート一覧の `require` を単独では区別できなかった。実際の Excel の順序（`workbookPr` が `sheets` より前）に直したところ、`parse_workbook_sheets` の `require` を `absorb` に変えると、結合テストと単体テストの両方が落ちる。
- 処理時間（深さカウンタの追加分）: 63MB の合成 XML（800,000 段落）を、旧ループ（深さカウンタなし）と現在の `run_xml_loop_with` に、同じハンドラーで通した。release ビルド、8 回の中央値で、旧 232.9 / 220.8 / 218.5 ms に対して現在 228.7 / 219.2 / 217.1 ms（3 回の実行、比 0.98〜0.99）。遅くなっていない。
- `cargo test -q`（579 / 407 / 252）・`cargo lint`・`cargo fmt --check` が通る。

**未検証:**
- 実ファイルを通した検索全体の処理時間（上記はループ単体の比較。測定用のコードは残していない）。
- ODF の実ファイルでの偽陽性（リポジトリに ODF のフィクスチャがない）。
- 取り消し線を除外する設定のときの `styles.xml` の `require`（xlsx・ODF）を、結合テストでは通していない（単体テストで通している）。

**影響:** 利用者の見える動作は変わらない。壊れた XML の扱いが、文書で説明され、結合テストで守られる。

---

## 2026-12-07 途中で壊れた XML を、黙って打ち切らず、警告またはエラーで知らせるようにした

**不具合:** docx・pptx・xlsx・ODF の XML が途中で切れていたり壊れていたりしても、読み取りは `Eof | Err(_) => break` で黙って止まり、前半だけが「成功」として返っていた（ヒット 0 件・スキップ 0 件に見える）。quick-xml は、要素の途中で切れた入力や閉じタグの欠落を `Err` にせず `Eof` で返すので、`Err` だけを見ても検知できなかった。

**直し方:** `run_xml_loop()` が `Result<(), XmlTruncated>` を返す。打ち切りは、quick-xml が `Err` を返したか、`Eof` の時点で要素の深さが 0 でないこと（深さカウンタ。整形式の入力では追加のパースがない）。パース関数は `Result<T, Truncated<T>>` を返し、`Err` は読めた分を運ぶ。受ける側は 2 つ: `PartFailures::absorb`（部分結果で検索を続け、警告にする）と `require`（ファイル全体を `Err`）。ファイル全体を `Err` にするのは、xlsx の `sharedStrings.xml`・`styles.xml`・`workbook.xml`・`workbook.xml.rels`、ODF の `content.xml`、`skip_strikethrough` のときの `styles.xml`。docx・pptx の全パート、xlsx のシート・コメント・グラフなど、docProps、ODP のマスターは警告にとどめる。設計は `ARCHITECTURE.md` DP-XML-9、分類は DP-PARSER-16。

**確認済み:**
- 実装前に契約テストが落ちることを確認した（アサーション失敗）。各段で、`absorb`・`require` の取り違え、部分結果を捨てる変異、警告のパート名を空にする変異を手で入れ、対応するテストが落ちることを確認した。
- ミューテーション検査（差分の 226 件）: caught 183 / missed 4 / unviable 36 / timeout 3。timeout の 3 件は `Ok(Event::Eof)` の分岐を消した変異で、無限ループとして検出された。missed の 4 件は、既存の振る舞いのテスト不足（`extract_hf_text` の戻り値 3 件、`extract_drawing_texts` の空文字列フィルタ 1 件）で、テストを 3 件足し、手で入れた変異（`Ok(None)` への差し替え、`!` の削除）で落ちることを確認した。**この 4 件のツールによる再実行は、メモリ不足で停止され、結果が取れていない。**
- 偽陽性の確認: `tests/fixtures/` の docx 32・xlsx 15・pptx 3 を 2 つの条件で通して、打ち切りの警告・`Err` は 0 件だった。
- 既存テストの期待値は変えていない（呼び出しに `.unwrap()` を付けただけ。rustfmt の複数行化を含む）。`cargo test -q`（578 / 395 / 252）・`cargo lint`・`cargo fmt --check` が通る。

**未検証・範囲外:**
- ODF の実ファイルでの偽陽性の確認（リポジトリに ODF のフィクスチャがなく、合成した ZIP のテストのみ）。
- 処理時間の実測（整形式の入力で増えるのは深さカウンタの加減算だけの見込み。今後測る）。
- 検知できないもの: 引用符なし属性・二重属性（quick-xml が `Err` にしない）。未定義の実体参照・数値文字参照・CDATA の中身は、従来どおり捨てられる。odt・ods は `skip_strikethrough` なしでは `styles.xml` を解析しないので、壊れていても通知しない（検索で失うものは無い）。
- 6 形式 × 壊れた XML の結合テスト（`tests/`）は、別途足す。

**影響:** 壊れた・途中で切れた XML を含むファイルで、警告（`ファイルの一部を読めませんでした（…）。読めた部分だけを検索しました`）が出るようになる。xlsx の重要パートと ODF の `content.xml` が壊れたファイルは、これまで黙って部分結果や空を返していたが、エラーとして扱われ、検索されない。正常なファイルの検索結果は変わらない。

---

## 2026-12-07 docProps の実体参照（`&amp;` など）が捨てられていたのを直した

**不具合:** `docProps/core.xml`・`app.xml`・`custom.xml` の値に `&amp;` などの実体参照が含まれると、参照が捨てられていた（タイトル `A &amp; B` が `AB`、`R&amp;D` が `RD`）。そのため、`R&D` や `Q&A` のように `&` を含む語では、ドキュメントプロパティを検索してもヒットしなかった。

**直し方:** `zip_util.rs` の `LabeledPropsHandler`・`CustomPropsHandler` が持っていた、実体参照を捨てる上書き（`on_general_ref` の何もしない実装。前回の移行で現状として固定していたもの）を外し、既定の `on_text` への委譲に戻した（`ARCHITECTURE.md` DP-XML-6）。リーダーの `trim_text(true)` のままだと `A &amp; B` が `A&B` になって空白が消えるので、リーダーのトリムをやめ、ハンドラーが要素境界ごとのテキストのまとまりの両端から、ASCII の空白 4 文字（半角スペース・タブ・CR・LF）だけを落とす形にした（`ARCHITECTURE.md` DP-XML-8）。落とす範囲をリーダーと同じにしたのは、全角空白（U+3000）が要素境界で消えないようにするため。

**確認済み:** 実体参照・コメント・処理命令・CDATA を含まない入力の出力は変わらない。既存テストは 1 件も変えていない（ベクターの子要素を区切りなしで連結する `営業部開発部` も保たれる）。置き換えたのは、この不具合を固定していた特性テスト 2 件だけ。`A & B`・`R&D`・5 種の実体（`< > " ' &`）が文字に直るテスト、空要素・開始タグを挟む `x <br/> y`・`x <b>y</b>` が `xy` になるテスト、全角空白が境界で残るテストを足した。変異を手で入れて、対応するテストが落ちることを確認した。`cargo test -q`・`cargo lint`・`cargo fmt --check` が通る。

**既知の差:** コメント・処理命令・CDATA のイベントは `run_xml_loop` が捨てるので、要素境界にならない。その隣の空白は、従来は落ちたが、現在は残る（`A <!--c--> B` は従来 `AB`、現在 `A  B`）。独立レビューで見つかり、テストで固定した。実ファイルでの頻度は調べていない。

**未検証・範囲外:** 未定義の実体参照（`&foo;`）と数値文字参照（`&#12354;`）は、これまでどおり捨てられる（`resolve_ref` が解決するのは定義済みの 5 つだけ）。CDATA の中身が捨てられるのも従来からの挙動で、今回は直していない。いずれも実際の Office ファイルでの発生頻度は調べていない。

**影響:** docProps の値に `&` を含む語が、検索でヒットするようになる。それ以外の検索結果は、コメント・処理命令の隣の空白（上の「既知の差」）を除いて変わらない。

---

## 2026-12-06 XML の手書きループ 7 箇所を `run_xml_loop_with` に寄せた（振る舞いは変えない）

**変更:** 手書きの `read_event` ループを、`XmlParseHandler` と `run_xml_loop_with`（`xml_util.rs`。`trim_text` を引数に取り、`run_xml_loop` は `false` で委譲する）に移した。対象は `src/zip_util.rs` の `parse_labeled_props`・`parse_custom_props`・`parse_rels`、`src/excel/xlsx_xml.rs` の `parse_date_xf_indices`・`parse_workbook_sheets`・`parse_strike_xf_indices`、`src/odf/mod.rs` の `collect_strike_styles`。目的は、途中で壊れた XML が前半だけの結果になって黙って通る件を、ループの 1 か所で検知できるようにする下ごしらえ。

**移していないもの:** `parse_date1904`（`xlsx_xml.rs`）と `src/powerpoint/pptx.rs` のループは、途中で `return false` するため、この変更では触れていない。

**確認済み:** 各関数の現在の出力を固定するテスト 11 件を、移行前の実装で緑にしてから移した。移行後も同じテストが緑で、既存テストは 1 件も変更していない。`cargo test -q`・`cargo lint`・`cargo fmt --check` が通る。移行元の 7 ループはすべて `trim_text(true)` だったため、`trim_text` を引数にして保った。実体参照（`&amp;`）を捨てる現状（`docProps` のタイトル `A &amp; B` が `AB` になる）はテストで固定し、2 つのハンドラの `on_general_ref` は明示的に何もしない実装にした。

**ミューテーション検査:** 差分に対して 115 件を回し、caught 104 / missed 5 / unviable 6 だった。missed のうち 4 件は `xlsx_xml.rs` の `DateXfHandler`・`StrikeXfHandler` の状態リセット（`</cellXfs>`・`</fonts>`・`</font>` の終了処理）で、スキーマ順どおりの入力しか使っていなかったことによるテスト不足だった。順序を崩した入力のテスト 4 件を足し、両ハンドラに絞った再実行で 42 件中 41 件が caught になった。残る 1 件（`StrikeXfHandler::visit` の `"font" if self.in_fonts` の守りを `true` にする変異）は、当初「スキーマ上有効な入力では差が出ない」ことから等価として残そうとしたが、レビューで、整形式だがスキーマ上は無効な入力（空要素 `<fonts/>` が `in_fonts` を立てたままにする）で殺せると指摘された。テストを足し、変異を手で入れて、そのテストだけが落ちることを確認した（cargo-mutants での再実行はしていない）。スキーマ上有効な入力では差が出ない、という限定は正しい。

**空要素の扱いのテスト:** `LabeledPropsHandler::on_empty` を `on_start` に委譲する誤りは、最初のテスト群では捕まらなかった（空の `<dc:description/>` がルートの終了タグの直前にあり、バッファが空のため出力が変わらない）。直後に別の要素が続く入力のテストを足し、誤りを手で入れて落ちることを確認した。

**未検証:** 移行後に足したテスト（ODF の 2 件の強化版、状態リセットを見る `xlsx_xml.rs` の 5 件、空要素の `zip_util.rs` の 1 件）は、旧実装で実行していない。旧コードと新コードのロジックが同一であることは、コードの読解で確認した。

**影響:** 検索結果は変わらない。`&amp;` が落ちる件と、XML の打ち切りが通知されない件は残っており、別の変更で扱う。

---

## 2026-12-03 deny.toml から ttf-parser の ignore を外した

**設定:** `deny.toml` の `[advisories] ignore` から RUSTSEC-2026-0192（ttf-parser の unmaintained）を外した。cargo-deny 0.22.0（2026-11-19）で `advisories.unmaintained` の既定が `all` から `workspace` に変わり、ワークスペースの直接依存でない ttf-parser（pdf_oxide 経由）は検査されなくなった。検査されない advisory は ignore にも一致しないので、CI の deny ジョブに `advisory-not-detected` の警告が出ていた。CI は `cargo-deny-action@v2` の浮動タグで新しい cargo-deny を使うため、こちらの変更なしに挙動が変わった。直接依存の chrono（RUSTSEC-2026-0543）は引き続き検査されるので、その ignore は残した。

**確認済み:** 既定値の変更と、スコープ外の advisory が ignore の一致を記録する前に飛ばされることは、cargo-deny 0.22.0 のソース（`src/advisories/cfg.rs`・`src/advisories.rs`）と CHANGELOG（PR#924）で確かめた。変更後の `cargo deny --all-features --workspace check advisories` で `advisory-not-detected` が出ないこと。

**影響:** 推移依存が新たに unmaintained になっても、CI は検知しない。

---

## 2026-12-03 Dependabot の 3 件を取り込み、互換更新をまとめて上げた

**更新:** Dependabot の PR #23（walkdir 2.5.1）・#28（zip 9.8.2）・#27（`release.yml` の `taiki-e/install-action` を v2.90.10 の SHA に固定）を取り込んだ。あわせて、公開から 7 日を過ぎた semver 互換の更新を `cargo update -p` で上げた（zstd 0.14.5 / zstd-sys 2.2.0 で同梱の libzstd が 1.5.7 → 1.6.0、env_logger 0.11.12 経由で jiff 0.2 → 1.0.3、toml・zerocopy・pin-project・smallvec など。Dependabot の 2 件を含めて版が変わったのは計 27 件）。

**`cargo update` を素で実行できない:** pin-project-lite 0.2.7〜0.2.18 がすべて yank され（マクロの構文検査の不備の修正。RustSec の advisory はない）、tracing の要求 `^0.2.9` を満たす版が公開から 7 日未満の 0.2.19 しかないため、リゾルバが失敗する（`ARCHITECTURE.md` DP-BUILD-1）。lock の 0.2.17 は yank 済みでもビルドには使える。0.2.19 が 7 日を過ぎる 2026-12-09 までは `cargo update -p` で対象を絞る。

**対応していない:** calamine 0.38 に RUSTSEC-2026-0628（細工した `.xls`・`.xlsb`・`.ods` でパニックや際限のない確保、high）が出た。修正版の 0.39.0 は非互換の更新で、公開から 7 日未満（2026-11-29 公開）。本プロジェクトで calamine を通るのは `.xls` だけ。このため `cargo deny check advisories` は失敗する。

---

## 2026-11-28 ミューテーション検査の手順に、ステージ済み差分の扱いを足した

**ドキュメント:** `docs/TESTING.md`「ミューテーション検査」の「使い方」に2点を足した。レビュー依頼の前にステージ済みの変更を対象にする `git diff --cached` の例と、diff を取った後にソースを変えると `--in-diff` が「diff の内容とソースが一致しない」で止まるので、テストを足した後の再実行は `-f` / `-F` で対応前の missed をすべて含む範囲に絞る、という知見。後者はこれまで 2026-08-28 の CHANGELOG エントリにしか記録がなかった。コードは変えていない。

**確認済み:** `git show bbd3236 > d.diff` から `cargo mutants --list --in-diff d.diff` が exit 0 で `src/matcher.rs` の 10 候補を列挙すること。同じ diff に含まれる GUI クレートのファイルが候補に出ないのは、`--workspace` を付けない既定ではルートパッケージだけを走査するため（`--no-config` でも同じ結果）で、`.cargo/mutants.toml` の除外設定によるものではない。

**未確認:** `--in-diff` が止まる挙動は今回再現していない（出典は 2026-08-28 の記録）。

---

## 2026-11-26 Dependabot のクールダウンを Cargo と同じ 7 日にした

**設定:** `.github/dependabot.yml` の cargo と github-actions の両方に `cooldown.default-days: 7` を足した。`.cargo/config.toml` の `global-min-publish-age` は Dependabot には効いておらず、2026-11-26 JST に公開 5〜6 日の版（walkdir 2.5.1・zip 9.8.1）の PR が開いていた。そうした PR をマージしても、次の `cargo update` で古い版に戻る（`ARCHITECTURE.md` DP-BUILD-1）。2026-11-16 の項の「未確認」はこれで決着した。

**確認済み:** YAML として読み込めること。公式の options reference で cargo・github-actions とも `default-days` に対応していること（security updates には効かない）。

**未確認:** push 後の Dependabot の実行で cooldown が効くか、開いたままの PR（#21〜#23）がどう扱われるか。

---

## 2026-11-24 依存を更新し、chrono の unmaintained advisory を許容リストに入れた

**更新:** `cargo update` で semver 互換の 9 件を上げた（brotli 9.1.3・brotli-decompressor 6.3.2・zip 9.6.1・jiff 0.2.46・uuid 1.29.3・rand 0.10.4・pollster 1.0.2 など）。同時に上がった filetime 0.2.30 は下記のとおり削除した。7 日クールダウン（`ARCHITECTURE.md` DP-BUILD-1）で、公開から 7 日未満の版（zip 9.8.2 など）は入っていない。

**依存削除:** dev-dependency の `filetime` を外した。0.2.30 で `set_file_mtime` が非推奨になり `cargo lint` が落ちたため、テストで更新日時を設定するヘルパーを標準の `File::set_times` に置き換えた。

**advisory の許容:** chrono が unmaintained になった（RUSTSEC-2026-0543、推奨移行先は jiff / time）。pdf_oxide が chrono を必須依存として持つので、自前の使用箇所を移しても依存ツリーから消えない。`deny.toml` の `ignore` に入れて上流（pdf_oxide の Issue #3129）を待つ（経緯は `ARCHITECTURE.md`「外部依存クレート一覧」の chrono 行）。

**確認済み:** 全テスト通過、`cargo lint`・`cargo fmt --check`・`cargo deny check` 通過。置き換えたヘルパーは、更新日時を変えないように壊すと `modified_after_excludes_old_files` が落ちることを確認した。

---

## 2026-11-21 正規表現モードでは `;` で区切らないようにした

**修正:** 正規表現モードで検索パターン・除外パターン・ファイル除外パターンの3欄を `;` で分割していたため、`;` を含む正規表現（`\s*;` など）はそのままでは使えず、`;` を `\;` に書き換える必要があった。正規表現モードでは入力全体を1つの正規表現として扱う（複数語は `|`）。非正規表現モードの `;` 区切りと `\;` は変わらない（`ARCHITECTURE.md` DP-SEARCH-1）。

**見た目の変更:** 3欄のプレースホルダー・ツールチップと `docs/userguide.md` に、モードによる `;` の扱いの違いを書いた。正規表現モードでは「ヒットした語」列・語別集計が式全体の1語になる。

---

## 2026-11-16 Rust 1.100 に上げ、新しい標準 API と依存クールダウンを取り入れた

**更新:** `rust-version` 1.99 → 1.100（README・CONTRIBUTING の必要環境も同じ）。

**書き換え（挙動は変えない）:**
- `relative_display_path` を `Path::trim_prefix` で書いた（`strip_prefix(..).unwrap_or(path)` と同じ実装）
- 正規表現ボタンとソート方向の反転を `bool::toggle` で書いた
- 放棄可能スレッドのカウンタ解放を、自前の Drop 型から `std::mem::DropGuard` にした

**テスト追加:** 並べ替え中の列見出しを押し直すと昇順・降順が入れ替わる（今まで無かった）。

**依存クールダウン:** `.cargo/config.toml` に `registry.global-min-publish-age = "7 days"` を設定した（`ARCHITECTURE.md` DP-BUILD-1）。次の `cargo update` では、Cargo.lock にある 7 日未満の版がダウングレードされる（設定直後の dry-run で 15 クレート）。

**確認済み:** 1.100 でのクリーンビルドの `cargo lint` 警告ゼロ・全テスト通過。新規テストと DropGuard の解放テストは対象を壊して落ちることを確認した。

**未確認:** Dependabot の PR にこのクールダウンが効くか（Dependabot は独自に解決する）。`cargo coverage` の 1.100 での動作。

---

## 2026-11-06 日本語が極細で描かれ、ライトテーマで読みにくかったのを直した

**修正:** 同梱フォントの太さを指定した（`ARCHITECTURE.md` DP-UI-12）。

**見た目の変更:** ダークテーマの日本語も太くなる。

**確認済み:** 開発ビルドの実機で、ライトとダークの両テーマの表示を確認した。ライトテーマの読みやすさは利用者も確認した。

**未確認:** 修正後のリリースビルドでの表示。egui 0.36 のビルドとの直接の比較。

---

## 2026-11-05 egui 系を 0.37 に更新した（Dependabot PR #12 の置き換え）

**更新:** egui / eframe / egui_extras / egui_kittest 0.36 → 0.37、egui-notify 0.23 → 0.24、egui_inbox 0.13 → 0.14、egui_table 0.10 → 0.11。

**版の更新だけでは壊れる所を直した:**
- 実機のコピーと絵文字の表示。feature を明示した（`ARCHITECTURE.md` DP-UI-9）
- 余白の既定値の拡大による列幅と最小ウィンドウのあふれ。ボタンと入力欄の余白を 0.36 の値に固定した（`ARCHITECTURE.md` DP-UI-10）
- 行の帯・「N 件」・余白クリックが列幅の合計までに縮む問題。クリップを戻した（`ARCHITECTURE.md` DP-UI-11）
- 「並列スレッド数」のスライダーにアクセシブルな名前が無かった。ラベルに結び付けた
- 非推奨 API（`Id::new`・`WidgetType`・`UiBuilder::id`）の置き換え

**テストの変更:** `Event::MouseWheel` の新しい `source` に、Windows で実際に届く `Unknown` を指定した。`clicking_the_blank_part_of_a_hit_row_selects_it` の前提を `<` → `<=` に緩めた（場所列は中身の幅まで縮むので、場所のテキストの右端と該当箇所の左端が一致する。本体のアサーションは変えていない。旧テストの `<` が通っていた理由は特定できていない）。

**受け入れた見た目の変更:** 角丸と、ダークテーマのボタンと入力欄の文字の色は egui 0.37 の新しい既定に従う（`ARCHITECTURE.md` DP-UI-10）。

**確認済み:** `cargo test --workspace`・`cargo lint`・`cargo build --locked` が成功。開発ビルドの実機で、検索、ファイル別表示の行の帯と「N 件」、絵文字の表示、余白クリックの選択、場所クリックのクリップボードへのコピーを確認した。一覧表示も実機で確認した。表の領域の高さは既定ウィンドウで更新前の 548.75px と一致した（テストの実測）。

**未確認:** 新しいリリースビルドでの動作と、ライトテーマの実機での見た目。

---

## 2026-11-06 絶対パスでシートを指す xlsx が、全シート検索されていなかったのを直した

**症状:** `xl/_rels/workbook.xml.rels` の Target が `/xl/worksheets/sheet1.xml` のような絶対パスの xlsx は、全シートが検索されず、ヒット 0 件・スキップ 0 件で完了していた。パスの解決で `xl/` を前置していたため `xl/xl/worksheets/sheet1.xml` を探し、「不在」として飛ばしていた。openpyxl 3.1.5 はこの形式で書く（ソースで確認。openpyxl で実際に生成したファイルでは未実行で、手組みの同じ形式の ZIP で確認した）。

**対処:** シートのパスを `normalize_zip_path` で解決するようにした（`ARCHITECTURE.md` DP-PARSER-16）。**検索結果が変わる:** この形式の xlsx は、シートの内容がヒットするようになる。
- シートの中身に辿り着けない場合（r:id が rels に無い、Target が `xl/` の外、指すパートが ZIP に無い）は、スキップ一覧に載せるようにした。
- `/worksheets/sheet1.xml` のように `xl/` を省いた絶対パスは、以前は読めていたが、`xl/` の外を指すものとして読まず、スキップ一覧に載せる。OPC ではこの解釈が正しい（この形式を書く生成物があるかは未確認）。
- 外部コーパス（xlsx 10、pptx 2、docx 1）では、修正の前後でヒット数は変わらず、警告も出なかった。
- テストは、修正前に落ちること、または対応する処理を壊すと落ちることを確認済み。

## 2026-11-06 上限を超えたシートなどが、通知なしで読み飛ばされていたのを直した

**症状:** 展開後 50MB（S-2）を超えるシートを含む xlsx は、ヒットする語があっても、ヒット 0 件・スキップ 0 件で一瞬で完了していた（実測: 52MB のシート、ファイルは約 7MB、8ms）。docx の本文、pptx のスライド、コメント、グラフなどのパートも同じ経路で、上限超過や不正な UTF-8 で読めないと通知されなかった。

**対処:** 読めなかったパートを、スキップ一覧の「エラー」タブに理由つきで載せるようにした。残りのパートは検索するので、ヒットとスキップの両方に同じファイルが出ることがある。失敗を `None` に潰す `read_zip_entry()` は削除し、`PartFailures` に置き換えた（`ARCHITECTURE.md` DP-PARSER-16）。
- xlsx の `xl/workbook.xml` と ODF の `content.xml` は、上限超過でも理由が「見つかりません」になっていたので、本当の理由を出すようにした。xlsx の `xl/_rels/workbook.xml.rels` の失敗は、全シートが消えるのでファイルごとスキップにした。
- xlsx の `xl/styles.xml` を読めないときも、ファイルごとスキップにした。続行すると日付と取り消し線の判定が効かず、誤ったヒットと取りこぼしが出るため（レビューで発覚。ODF の `styles.xml` も取り消し線を除外するときは同じ）。
- ローカルヘッダーが壊れたパートも「不在」と混同していたので、読めなかったパートとして載せるようにした。一覧から探すパート（pptx のスライド、docx のヘッダーなど）も同じ。
- rels の Target の部分一致で `flowchart.png` のような画像まで読みに行っていたので、chart・drawing・comment の判定を `.xml` に絞った。これをしないと正常なファイルに警告が出る（レビューで発覚）。
- 上限超過の理由に「展開後 50MB まで」を加えた。
- `docs/SECURITY.md` S-2 を直し、`docs/KNOWN_LIMITATIONS.md` に「展開後 50MB を超えるシート・本文・スライドなどは検索できない」を足した。
- テストは実装前に落ちること、または対応する処理を壊すと落ちることを確認済み。パートごとの呼び出し箇所はテストで見ておらず、`read_zip_entry()` が無いことで守っている。

---

## 2026-11-06 同期実行のパニックで検索が止まる不具合を直し、.xls の残課題を記録した

**症状:** タイムアウトを 0 にしたときと、放棄スレッドが上限に達しているときは、ファイルを rayon のワーカーで直接検索していた。ここでパーサーがパニックすると、残りのファイルが検索されず、完了の通知も届かないので、画面が「検索中」のまま残るはずだった（検索スレッドの終了はテストで確認。画面は実機で未確認）。切り詰めただけの `.xls` でも起きる（`test_sample.xls` の 139 か所の切り詰めのうち 24 か所がパニック）。

**対処:** この 2 つの経路も別スレッドで検索して完了を待ち、パニックをそのファイルのスキップに留める（`catch_unwind` にしなかった理由は `ARCHITECTURE.md`「非同期処理の仕組み」）。別スレッドは呼び出し元の優先度を引き継ぐので、バックグラウンドモードの優先度は変わらない。スキップの理由は「このファイルの処理中に異常終了しました」に改めた。さらに、完了の通知なしで検索スレッドが終わったときは、エラーを表示して検索を終える（`ARCHITECTURE.md`「非同期処理の仕組み」）。

**回帰テスト:** `search_without_timeout_skips_panicking_file_and_finishes`（calamine が切り詰めでパニックしなくなると失敗するので、そのときは別のパニック源に差し替える）、`bounded_timeout_returns_disconnected_when_work_panics_at_cap`、`panicking_work_at_cap_does_not_leave_thread_local_for_next_work`、`scoped_thread_keeps_priority_of_caller`、`poll_ends_search_when_sender_is_gone_without_done`、`poll_does_not_report_error_when_done_arrived_before_sender_dropped`、`poll_keeps_searching_while_sender_is_alive`。実装を 1 か所ずつ壊す変更で、対応するテストが失敗することを確認した。

**残課題:** calamine 0.38 のメモリの経路は上流の修正を待つ。FAT の鎖だけでなく、シートの寸法やセルの位置からも大量に確保するので、記述を改めた（`docs/KNOWN_LIMITATIONS.md`「細工した `.xls` で…」）。確保の失敗はプロセスの異常終了で、今回の修正では防げない。

---

## 2026-11-05 calamine 0.38 の BIFF5 と DIFAT に回帰テストを足した

**背景:** 0.38 への更新（次のエントリ）で利用者に最も見える変化の BIFF5 のマルチバイト文字列と、DIFAT の経路にテストが無かった。製品コードは変えていない。このテストの追加で、次のエントリの「回帰テストはない」は解消した。

**回帰テスト（`src/excel/xls.rs`）:**
- `search_xls_file_finds_cp932_sheet_name_and_cell_in_biff5_workbook`: テスト内で組み立てた cp932 の BIFF5 ブックを `search_xls_file` で検索し、シート名と A1 の `日本abc` が両方ヒットすることを見る。
- `search_xls_file_returns_error_on_cyclic_difat_chain`: DIFAT の鎖が自分自身を指す 1024 バイトのファイルで、`search_xls_file` が鎖の上限のエラーを返すことを見る。

**壊して確認:**
- BIFF5: calamine を一時的に 0.37 に戻してこのテストだけを実行し、ヒット 0 件で失敗することを確認した。
- DIFAT: 0.37 ではメモリを際限なく確保するので、プロジェクトのテストとしては実行していない。テストのバイト列の組み立てをソースから抜き出した独立クレートで、確保量の上限（512MiB）を付けて実行し、0.37 が上限に達し、0.38 がすぐにテストの期待するエラーを返すことを確認した。確認したのは calamine 単体で、0.37 で `search_xls_file` を通してはいない。

**未確認:** 実ファイルの BIFF5 ブック。fixture は合成で、Excel が書いたファイルでは確かめていない。

---

## 2026-11-05 calamine を 0.38 に更新した（RUSTSEC-2026-0436）

**症状:** 細工した `.xls` を検索対象に含めると、CFB パーサーがパニックするか、小さなファイルでも際限なくメモリを確保するおそれがあった。影響はサービス拒否のみで、メモリ破壊はない。

**対処:** calamine を 0.37 → 0.38 に更新し、アドバイザリの 2 経路（短い末尾のディレクトリ、DIFAT の鎖）を解消した。**同じ種類の問題は別の経路で 0.38 にも残っている**（`docs/KNOWN_LIMITATIONS.md`「細工した `.xls` で…」、`ARCHITECTURE.md`「外部依存クレート一覧」）。使っている API に変更はなく、コードの修正は不要だった。

**検索結果が変わるもの:**
- BIFF5 の cp932 などのマルチバイトのブックは、文字列に NUL が挟まって化けていたので、英数字でもほとんどヒットしなかった。0.38 からヒットするようになる（合成ファイルで確認。実ファイルでは未確認）。
- `workbook` のような大小混在のストリーム名のブックが開けるようになる（`WORKBOOK`・`BOOK` は 0.37 でも開けた）。
- ディレクトリの末尾が途切れたブックは、ファイルごとスキップされていたが、先頭のエントリが正常なら開ける可能性がある（ソースからの判断。未確認）。

**回帰テスト:** `search_xls_file_returns_error_on_truncated_directory_sector`。ディレクトリのセクタが途切れた `.xls` を開いて、パニックせずエラーになることを見る。0.37 で失敗し 0.38 で成功することを確認した。

**確認済み:** `cargo test --workspace`・`cargo lint`・`cargo build --locked`・`cargo deny check` が成功。

DIFAT の経路は、合成ファイルで 0.37 が確保量の打ち切り（512MiB）に達し、0.38 がすぐにエラーを返すことを確認した。回帰テストはない。

**未確認:** リリースビルドと、実機での `.xls` の検索。残っている経路は calamine 単体の合成ファイルで確認したもので、アプリを通しては実行していない。

---

## 2026-10-27 検索後もメモリが 800MB 近く残る問題を直した（pdf_oxide のフォントキャッシュを無効化）

**症状:** PDF の多い 26,033 ファイルを検索すると、完了後もメモリが約 800MB 残っていた。ヒットが 10,657 件でも 0 件でもほぼ同じで、結果データは主因ではなかった。

**原因:** pdf_oxide がプロセス全体で持つフォントキャッシュ（上限 1024 件）が埋まったまま解放されていなかった。GUI を含まない計測用プログラムで、キャッシュを捨てると完了直後の 734MB が 56MB に下がること、Windows ヒープの整理では下がらないことを確かめた（実測は `docs/PERFORMANCE.md`「PDF のフォントキャッシュ」）。

**対処:** `start_search()` の先頭でキャッシュの上限を 0 にした（`ARCHITECTURE.md` DP-PDF-6）。同じフォルダでの完了直後は 74MB、所要時間は 294.0 秒 → 287.4 秒で遅くならなかった。テスト `tests/integration/pdf_memory.rs` は、実装前に上限 1024 で落ちることを確かめた。

**残っているもの:** 検索中のピーク（約 1GB）は、複数スレッドが同時に PDF を解析する分で、この変更では 1,253MB → 1,056MB にしか下がらない。対処しないことにした（理由は `docs/PERFORMANCE.md`「PDF のフォントキャッシュ」）。CMap キャッシュ（約 30MB）も残している。

**GUI での確認:** 利用者の別環境で、同じフォルダの検索後のメモリが下がったことを確かめた（数値は取っていない）。

**テスト件数:** 統合 366 → 367（追加 1 件）。lib・GUI は変化なし。

## 2026-10-25 GUI の見た目を整えた（テーマ切替で文字が小さくなる不具合・入力部の行間・表示切替・表の縦線・下線）と、Tab 押しっぱなしで表の外へ抜ける不具合を直した

**テーマを切り替えると文字が小さくなる不具合（バグ修正）:** 文字サイズ（Small 12.5pt・Body 14pt など）は、起動時のテーマにしか設定されていなかった。起動時と違うテーマに ☰ メニューで切り替えると、チップ・形式バッジ・「N ファイル · X 秒」・種別タグが egui 既定の 9pt になっていた。ライト・ダークの両方に設定するようにした（`ARCHITECTURE.md`「配色とコントラスト」）。実画面で、ダークで起動してライトへ、ライトで起動してダークへの両方の順で、チップの大きさが同じであることを確かめた。

**入力部の行間:** フォルダ欄・パターン欄・チップ行の間を 3px から 6px にした。入力部は 6px 高くなり、最小ウィンドウで 1 行目までの余裕は 232px から 226px になった（実測。`ARCHITECTURE.md`「ウィンドウ寸法は `app.rs` の定数が単一の真実源」の表を測り直した）。最小ウィンドウに入る行数は変わらない。

**「ファイル別｜一覧」の切替:** 選ばれていない側が枠のない文字で描かれ、押せる部品に見えなかった。両側に枠を描き、隙間なく並べて 1 組の切替にした。選ばれている側は、色に加えて 2px の太い枠（`visuals.selection.stroke` の色。パネル背景に 3:1 以上を `selection_stroke_meets_non_text_contrast` が固定）でも示す。✔ を付ける案は、最小ウィンドウのドリルダウン中に幅が足りず部品が重なったので採らなかった。1 組の中の Tab の順を見た目どおり（ファイル別 → 一覧）にし、ロールはラジオボタンにした（読み上げで 2 択と分かるように。UI アクセシビリティレビューの指摘）。

**表の列の区切り線:** ファイル別の見出し行の帯を縦に貫いていた区切り線（列幅のつまみ）を、入力欄・ボタンの輪郭より薄い色にした。ポインタを載せると従来どおり強く表示される。代わりに、何もしていないときは WCAG 1.4.11 の 3:1 を満たさない（ユーザー決定）。

**下線:** 結果の表の ▼/▶・フォルダ・ファイル名・場所に常に引いていた下線を、ポインタを載せたときとキーボードでフォーカスしたときだけにした（`ARCHITECTURE.md` DP-UI-5）。

**Tab の押しっぱなしで表の外へ抜ける不具合（バグ修正）:** 入力部の行間を変えたら、既定ウィンドウで「ファイル別で Tab を押しっぱなしにしても表の外へ抜けない」テストが落ちた。調べると、行間を変える前のコードでも、ウィンドウの高さ 690〜740（2px 刻み）のうち 14 通りで抜けていた。既定の 720 はたまたま通っていた。原因は、キーボードでフォーカスした行の上下に見せる余白（1 行）が、スクロールのアニメーションの遅れより小さいこと。余白を 2 行にした（`ARCHITECTURE.md`「UI 構造」の `scroll_into_view_on_key_focus` の説明）。高さを 2px 刻みで変えるテストを、一覧とファイル別それぞれ 2 本（行ピッチ 24 の 1 周期ずつ）足した。並列で走り、GUI テスト全体の実時間は約 13 秒（追加前は約 5 秒）。余白を 1 行に戻すとファイル別の 2 本がどちらも落ちる。一覧の 2 本は、余白 1 行でも落ちなかった（この範囲で一覧は抜けない）。アニメーションを切る案は、後退が全部の高さで抜けるようになったので採らなかった。

**テストの直し:** 入力部が高くなって表の領域が変わったので、`keyboard_page_down_moves_about_one_page_and_scrolls` の 1 ページの行数を実測し直した（表の領域 554.75→548.75px、22→21 行。コメントに「レイアウトが変わったら実測し直す」とある値）。`scroll_a_row_to_half_visible`（下端に半分かかる行を作る補助）は、表示領域の下端が行のどこで切れるかに依存していたので、どの位置でも作れるようにした。行間 3 と 6 の両方で通ることを確かめた。

**見つけたが直していないもの:** egui_table の列幅のつまみ（`Sense::click_and_drag` は FOCUSABLE を含む）が、名前もロールもない Tab の止まり先になっている。

**テスト件数:** GUI は 238 → 251（追加 13 件。1 件は従来どおり ignore）。lib・統合は変化なし。

## 2026-10-25 テスト整理のレビュー指摘に対応した（分割テストの RED 確認・アサートの共通化・改名の手直し）

**分割したツールバーテストの RED 確認:** 下の「テストコードを整理した」で 9 件に分けた `results_toolbar.rs` の `toolbar_fits_the_minimum_width_*` について、本番の `toolbar_plan` を一時的に「何も省かない」状態に変えて実行した。9 件すべてが失敗し、失敗メッセージのケース名（`全語ヒット … / 中断 …`・`語なし`・ドリルダウン版の 4 通り）も 9 通りに分かれていた。各テストが別々のケースを検証していることも、これで確かめた。変更は確認後に元に戻し、バックアップとの一致を `diff` で確かめた。

**アサートの共通化:** ドリルダウン版のヘルパーが通常版と同じ 4 つの配置アサートを書き写していたので、`assert_toolbar_parts_fit` に切り出して両方から呼ぶようにした。ドリルダウン版に固有なのは「限定中と解除」「解除とスキップ」が重ならないことの 2 つだけ。所要時間のコメントは、直列で約 1.4 秒、並列で約 2.5 秒という実測値に直した。

**改名の手直し:** `gif_japanese_pdf_with_embedded_fonts_is_not_scanned` は「スキャン（処理）されない」とも読めるため、`gif_japanese_pdf_with_embedded_fonts_is_not_misdetected_as_scanned` に改めた。旧名 `埋め込みフォントの日本語pdfはスキャン誤判定されない` に対応するのはこの名前。

**下のエントリの訂正:** 「規約は `docs/TESTING.md`「テストを書く際の注意事項」に移した」は誤り。規約は以前から同じ節にあり、内容を「テスト名は英語の snake_case、コメントとメッセージは日本語」に書き換えただけ。

## 2026-10-25 テストコードを整理した（テスト名を英語に統一・メッセージを日本語に統一・遅いテストを分割）

**テスト名:** 日本語名だった 40 件（`src/pdf.rs` 26・`src/matcher.rs` 4・`tests/integration/` の `search_progress_cancel.rs` 5・`gif_realworld.rs` 2・`pdf_table_duplicate.rs` 2・`main.rs` 1）を英語の snake_case に改名した。規約は `docs/TESTING.md`「テストを書く際の注意事項」に移した。過去のエントリが旧名で引いているテストは次のとおり: `すべてのテストファイルがmod宣言されている` → `every_test_file_is_declared_as_a_mod`、`進捗が最終的に総数へ到達する` → `progress_reaches_the_total`、`逐次パスを含む場合も進捗が総数へ到達する` → `progress_reaches_the_total_with_the_sequential_path`、`埋め込みフォントの日本語pdfはスキャン誤判定されない` → `gif_japanese_pdf_with_embedded_fonts_is_not_scanned`。

**メッセージとコメント:** 英語のアサート・panic メッセージ（`result.rs`・`odf/mod.rs`・`xml_util.rs`・`searcher.rs`・`gif_realworld.rs`）とコメント（`office_integration.rs` の fixture 注記、`xlsx_xml.rs` の `on_empty` の説明）を日本語にした。テスト部の区切りコメントは `// ─── x ───` に揃え、開発時の番号（「テスト1:」「追加テスト 1:」）を外した。関数内の手順見出しの `// --- x ---` は本番コードと同じ書き方なので残した。

**遅いテストの分割:** `results_toolbar.rs` の `toolbar_fits_the_minimum_width`（5 ケース）とドリルダウン版（4 ケース）は、10 万件の fixture を描くケースを 1 テスト内で順に回していた。これをケースごとに 9 テストに分け、並列に走るようにした。アサートの中身は変えていない。GUI テストのバイナリは 7.78 秒から 4.73 秒になった（どちらも同じマシンで `--report-time` を使って実測。並列で CPU を取り合うため、1 ケースあたりは約 1.4 秒から約 2.5 秒に延びている）。いまの律速は、狭い幅と広い幅で 2 回描く `toolbar_omits_format_badges_only_when_they_do_not_fit` と `rerun_button_becomes_an_icon_but_keeps_its_name`（各 4.1 秒）。

**テスト件数:** lib 482・統合 386（20 件 ignore）は変化なし。GUI は 231 → 238（2 件を 9 件に分けた分）。削除したテストはない。

## 2026-10-22 リリースワークフローのサードパーティのアクションを、コミット SHA に固定した

**リリースワークフロー:** `release.yml` は `contents: write` で配布物を公開するので、`taiki-e/install-action`（v2.87.30）・`Swatinem/rust-cache`（v2.9.3）・`softprops/action-gh-release`（v3.0.3）・`dtolnay/rust-toolchain` を 40 桁のコミット SHA に固定した（行末のコメントにバージョン）。固定した SHA は、それまで動くタグ（`@v2`・`@v3`）が指していたコミットと同じなので、挙動は変わらない。`actions/checkout` は GitHub 公式なのでタグのまま。`ci.yml` は書き込み権限がないため今回は触っていない。更新は Dependabot の github-actions（週次）が PR で出す。

**`dtolnay/rust-toolchain` だけ書き方が違う:** `@stable` はタグでなくブランチで、その先頭は `master` の履歴の外にある。README が「履歴外の SHA はいずれ GC されてワークフローが失敗する」と書いているので、`master` の SHA に固定し、`with: toolchain: stable` で渡す。入るのは `@stable` と同じく最新の stable。Dependabot は SHA がタグに紐づかない場合、最新のコミットに更新する（公式ドキュメント `https://docs.github.com/en/code-security/dependabot/ecosystems-supported-by-dependabot/supported-ecosystems-and-repositories` の GitHub Actions の節）。

**未確認:** Windows ランナーで実際にタグを打って動かしていない。Dependabot が SHA とコメントのバージョンをどう更新するかも、実際の PR が出るまで確認できない。更新 PR をマージしても、リリースが走るまで壊れに気づけない。

## 2026-10-22 テストが遅い原因を直した（依存クレートの最適化）

**設定:** `[profile.dev.package."*"]` に `opt-level = 2` を足した。依存クレートだけが対象で、自分のコード（ワークスペースのメンバー）は最適化しない。CI の `cargo test` で GUI のテストバイナリ（`egui_kittest` の UI テスト 230 件）だけが 195 秒かかっていた。遅いテストが数本あるのではなく、230 件が 1 件 0.9 秒前後で均一に重く、egui の描画とレイアウトを最適化なしの依存で回しているのが原因だった。

**効果（ローカル実測）:** GUI のテストバイナリが 4 スレッドで 63 秒から 11.4 秒、16 スレッドで 25.5 秒から 8.2〜9.0 秒になった。全テスト（`cargo test --locked`）と `cargo lint` は通過した。実測値と計測条件は `docs/PERFORMANCE.md`「テスト実行時間」。

**CI での実測（`ci.yml` の `check` ジョブ）:** GUI のテスト 230 件の実行が 144.9 秒から 21.4〜37.1 秒（約 4〜7 倍。同じコミットの再実行でもこの幅でばらついた）になった。キャッシュが温まった状態のジョブ全体は、約 6 分（変更前）から約 3 分 30 秒になり、差の大半は Test の短縮（約 3 分 → 約 1 分）。ステップ別の表とキャッシュ保存の扱いは `docs/PERFORMANCE.md`「テスト実行時間」。

**コスト:** 依存クレート全体が作り直しになる。プロファイルの変更を入れた最初の CI は、キャッシュのキーが変わったため約 30 分かかった（Build 16 分 13 秒）。CI のキャッシュのサイズは 1,035 MiB から 1,497 MiB に増えた（約 +45%）。GUI のテストビルドの別 target dir でのコールドビルドは 4 分 19 秒（変更前のコールドビルドは未計測）。

**未確認:** 依存が変わったとき（Dependabot の PR など）の再ビルドの時間。変更前の値は 1 回の実行だけで、平均ではない。

## 2026-10-22 リリースワークフローの cargo-about を、ビルド済みバイナリで入れるようにした

**リリースワークフロー:** `cargo install cargo-about --version 0.9.2 --locked --features cli` をやめ、`taiki-e/install-action`（`tool: cargo-about@0.9.2`。アクション自体の SHA 固定は上の項目）に変えた。毎回ソースからビルドして約 7.5 分かかっていたため。バージョンは従来どおり 0.9.2 に固定している。

**一次情報で確認したこと:** install-action の `manifests/cargo-about.json` に 0.9.2 と Windows 向け（`x86_64-pc-windows-msvc`）の項目がある。manifest の SHA256 は、cargo-about 公式リリース 0.9.2 の `.sha256` ファイルの値と一致した。install-action は README によると、既定でダウンロードしたファイルの SHA256 を検証する。

**未確認:** Windows ランナー上で実際に入り、既定シェルの `bash` から `cargo about` が見つかるか。短縮される時間は約 7.5 分というログからの見積もりで、実測ではない。次にタグを打つ実行で確認する。確認できなければ、`cargo install` に戻すか、`curl` とハッシュ検証で入れる方法に変える。

## 2026-10-22 リリースビルドの設定を、ビルド時間の短縮を優先に変えた

**設定:** `[profile.release]` を `lto = true`・`codegen-units = 1` から `lto = "thin"`・`codegen-units = 16` に変えた。GitHub Actions の Release ワークフローで、`cargo build --release` だけで約 22 分かかっていたため。ローカル（16 コア）のコールドビルドは 609 秒から 247 秒になった（約 2.5 倍速）。exe は 26.3 MB から 28.5 MB（+8.3%）に増える。

**実行速度:** 実ファイル 60 件のパーサーで +0.4%（形式別の最小値の合計）〜+1.3%（周ごとの中央値の合計）、GUI の 10 万件表示ベンチは誤差の範囲だった。ヒット件数は全形式で一致した。実測値と計測条件は `docs/PERFORMANCE.md`「リリースビルドのプロファイル」。

**未確認:** CI でのビルド時間は未実測（ローカル比からの推定は約 9 分）。数千件規模の検索と並列検索の速度も測っていない。次にタグを打つ実行で、ビルド時間と配布物の動作を確認する。

## 2026-10-22 公開前に、文書とコメントの古い記述を直した

**文書:** 公開履歴に存在しないコミットハッシュ（CHANGELOG・ARCHITECTURE・ソースコードのコメントの計 23 か所）と、公開しない内部メモ（`docs/superpowers/`）へのパス参照を外した。ソースコードはコメントだけを直し、挙動は変えていない。`docs/TESTING.md` の開発環境固有の言い回しを一般的な表現に直した。

**設定のコメント:** `deny.toml` の RUSTSEC-2026-0192 の理由を、実際の依存経路（`pdf_oxide` 経由。`cargo tree -i ttf-parser` で確認）に合わせた。`dependabot.yml` の github-actions のコメントを、新しいバージョンのタグへの追従という実態に合わせた。

## 2026-10-21 Dependabot の更新 PR を設定した

**依存:** `.github/dependabot.yml` を追加した。`cargo`（ルートの `Cargo.lock` が GUI 側も含む）と `github-actions` を毎週確認し、更新があれば PR を出す。egui 系（`egui*`・`eframe`・`epaint*`・`emath`・`ecolor`）はバージョン結合が強いので、1 つの PR にまとめる。これまで有効にしていたのは脆弱性アラートだけで、更新 PR は出なかった。設定ファイルの検証は構文（YAML）までで、Dependabot の実際の動作は push 後にリポジトリの Insights → Dependency graph → Dependabot で確認する。

## 2026-10-21 リリースの配布物を、ライセンス文書を同梱した ZIP にした

**リリース:** `office_grep.exe` と `license.html` を別々に添付していたのをやめ、`office_grep-<タグ>-windows-x64.zip` にまとめた。中身は `office_grep.exe`・`LICENSE-MIT`・`LICENSE-APACHE`・`license.html`・`THIRD_PARTY_NOTICES.txt`・`NotoSansJP-OFL.txt`。`THIRD_PARTY_NOTICES.txt`（新規）は、依存の `subsetter` が取り込んでいる fonttools などのコードの MIT 表示で、cargo-about は NOTICE ファイルを拾わないため `license.html` に載らない。exe だけが単体で渡ると、Apache-2.0（サードパーティクレート）と OFL 1.1（同梱フォント）が求めるライセンス文書が欠けるため。別に ZIP の SHA256 を `SHA256SUMS.txt` として添付する。README の「使い方」とライセンス節を ZIP 前提に直した。

**リリースワークフロー:** 全工程の既定シェルを PowerShell から bash に変え、途中の行が失敗したらそこで止まるようにした。`cargo install cargo-about` は、ローカルと以前のリリース実行で動いた 0.9.2 に固定した。ZIP の作成には `7z` を使い、Upload 工程には `fail_on_unmatched_files: true` を付けた。**このワークフロー全体（bash の既定化、Package 工程、glob でのアップロード、7z が使えること）は、まだタグを打った実行で確認していない。**

## 2026-10-21 公開前のセキュリティ点検で見つかった 3 件を直した

**修正:**
- **UNC パスの判定（S-9）:** `\/server/share` や `/\server\share` のように `\` と `/` を混ぜた UNC パスが拒否を通り抜けていたのを、先頭 2 文字が区切り文字（`\` か `/`）なら拒否するようにした。
- **CSV の消毒（S-3）:** 数式として解釈されうる値の消毒が「ヒットした語」「該当箇所」「完全な値」の 3 列だけで、ファイルパス・ファイル名・シート/セクション・場所と `skipped.csv` が抜けていた。全ての文字列列に適用し、先頭がタブ・CR の値も対象に加えた。
- **実行系ファイルの扱い（S-15、新設）:** 結果のダブルクリック・Enter で `.bat` `.ps1` `.exe` `.lnk` などを OS の関連付けでそのまま開くと実行されるため、これらはファイルでなく親フォルダを開くようにした。`a.bat.` のように末尾へ `.` や空白を付けた名前も同じ扱い。
- 3 件とも、旧実装で失敗するテストを先に書いて確認した。

**依存:** CI の cargo-deny が、`zip` 8.6.0 の脆弱性 3 件（RUSTSEC-2026-0367〜0369）で失敗した。いずれも `extract()` 系 API の脆弱性で、本ツールのコードはそれを呼ばない（依存クレート側は未確認）が、`zip` を 9 に、`calamine` を 0.37 に上げて解消した（calamine 0.36 が zip 8 を引いていたため、両方が必要だった）。zip 9 の `name()` が `Result` を返すため `zip_util::zip_names` を直した。zip 9 は宣言値より大きく展開されるエントリをライブラリ側で弾くので、S-2 の宣言値偽装テスト 2 件は、1 段目のメッセージでない Err を合格とするようにした（zip 9 ではライブラリが先に弾く）。2 段目の独自制限（実読み取り量の制限）は zip 9 の `ZipArchive` 経路では到達しない多重防御として残す（発火させるテストはない）。calamine 0.37 の .xls の修正に「埋め込みグラフなど入れ子の substream のセルがワークシートに漏れていた」があり、.xls の検索ヒットが減る場合がある。

**CI:** cargo-deny の工程は Docker コンテナ型のアクションで Linux でしか動かないため、`ubuntu-latest` の別ジョブに分けた。

**リリース:** タグ `v0.1.0-rc1` の Release ワークフローが「Generate license.html」で失敗し、exe が添付されなかった。最近の cargo-about は CLI を `cli` feature の後ろに置いており、`cargo install cargo-about --locked` だけではバイナリが入らない（ログでは警告が出たあと、次の行の `cargo about` が「no such command」で失敗した）。`.github/workflows/release.yml` のインストール行に `--features cli` を足した。打ち直した実行では次に、`cargo about generate ... > license.html` が「PowerShell でのリダイレクトは文字コードが壊れるので `-o, --output-file` を使うこと」というエラーで失敗した（Windows ランナーの `run:` は PowerShell で動く）。リダイレクトをやめて `--output-file license.html` に変えた。修正後のワークフローは、タグを打ち直した実行でまだ確認していない。

## 2026-10-20 分解形（NFD）の本文や結合文字を含む本文が、全角半角を無視する検索で見つからなかったのを直した

**修正:** 全角半角を無視するとき、検索語は文字列全体を NFKC で正規化するのに、本文は 1 文字ずつ正規化していた（半角濁点・半濁点だけは前の文字とまとめていた）。そのため、結合文字が検索語の側でだけ合成され、本文と食い違っていた。たとえば Mac で作ったファイルに多い分解形の `か` + U+3099 は、入力した `が` では見つからなかった。`cafe` + U+0301 のような結合アクセントや、ハングル字母も同じ。本文側の `matcher::normalize_text_with_map` を、一緒に正規化しないと結果が変わる文字をまとめてから NFKC するように変え、結果が文字列全体の NFKC と一致するようにした。仕組みは `ARCHITECTURE.md` DP-SEARCH-1「正規化の単位」。
- **挙動の変化（仕様として決定）:** 照合は正規化後の文字単位になる。`ｶﾞ` の中の `ｶ`、単独の濁点、分解形の `café` の中の `cafe` はヒットしない（`ｶﾞ` の `ｶ` は以前からヒットしなかった。`cafe` は以前はヒットしていた）。
- **見つけ方:** proptest（dev-dependencies に新規追加）の性質テスト「本文の部分文字列で検索すれば必ず見つかる」が反例を出した。テストの書き方は `docs/TESTING.md`「7. 性質テスト」。
- 既存のテスト `matched_terms_combining_character_matches_same_normalization_as_parser` / `exclude_pattern_combining_character_excludes_line_matching_parser_normalization` は、`cafe` が分解形の `café` にヒットすることを前提にしていたので、検索語を `café` に変えた。後判定が正規化を省くと 2 本とも落ちることを確認済み。
- 新しいテストは、結合文字（非スターター）を前の文字にまとめる処理を外すと落ちることを確認済み。手書きの例は合成の判定で救われて通ってしまったので、並べ替えが起きる例 `normalized_with_map_reorders_combining_marks` を足した。ハングル字母の合成の判定を外したときは性質テストが通ったままだったので、`normalized_with_map_composes_hangul_jamo` を足した。その後、性質テストが生成する文字にスターター同士で合成する組（オリヤ文字の母音記号）を足し、性質テストでも落ちるようになったことを確認済み。
- 速さ（`--release`、正規化だけ）: 日本語混じり 1.6MB×5 回は 212ms → 157〜170ms（3 回計測）、ASCII 1.08MB×5 回は 332ms → 7〜20ms（ASCII だけの文字列は素通しするため）。修正前の値は 1 回の計測。途中の実装は、文字を足すたびにまとまり全体を正規化し直していたため、結合文字が k 個続く入力で O(k²) になった（`e` + U+0301×10,000 で 747ms、倍にすると約 4 倍）。まとまりの正規化はスターターが来たときだけにして、同じ入力で 0.4〜0.8ms。
- **ハイライトの印の終端（レビューで発覚）:** まとまりの NFKC が 2 文字以上になる場合（`à` + U+0301、`b` + 半角濁点、タイ文字の声調記号など）、まとまりの途中で終わる一致の印が空や短くなっていた。今回の変更で入った回帰で、性質テストは「見つかるか」しか見ていなかったため拾えなかった。終端をまとまりの終わりまで広げ、同じまとまりの中の 2 つ目以降の一致には印を付けないようにした（抜粋・全文とも）。`㍻` → `平成` の途中で終わる一致の印が空になる従来の挙動も、これで直った。仕組みは `ARCHITECTURE.md` DP-PARSER-15。性質テスト「印の中身だけでも語に一致する」と手書きのテスト 3 本を足した。性質テストは修正前に落ちることを確認済み。終端の切り上げ（抜粋・全文）、重なる一致の切り詰め、含まれる一致の読み飛ばしのそれぞれを外すと、対応するテストが落ちることを確認済み。
- テストで守っていない点: 処理時間が線形であること（計時のテストは不安定なため入れていない）。
- 未対応: 全角半角を区別するとき（正規表現 ON のときを含む）は正規化しないので、分解形の本文は合成済みの語では見つからない（以前と同じ）。`docs/KNOWN_LIMITATIONS.md` に追記した。正規表現に `か\x{3099}` と書けば見つかることは確認済み。

---

## 2026-10-17 `run_with_bounded_timeout` のテストを `assert_matches!` に置き換えた

**変更（テストのみ。動作は変えていない）:** Rust 1.96 で安定化した `assert_matches!` を使い、`searcher.rs` のテスト 6 箇所の `assert!(matches!(…))` を置き換えた。これまでは失敗しても「一致しなかった」としか出なかったが、今は実際に返った値（`left: Completed(42)` など）が表示される。値を表示するために、`BoundedRun<T>` に `#[derive(Debug)]` を足した。`assert_matches!` は prelude に無いため、テストモジュールで `use std::assert_matches;` している。
- 必要な Rust のバージョン（`Cargo.toml` の `rust-version`）は、1.95 から 1.99 に上がっている。この変更で、テストは 1.95 ではコンパイルできなくなる。`README.md` と `CONTRIBUTING.md` の「Rust 1.95 以上」を「1.99 以上」に直した。
- 期待値をわざと `Completed(43)` に変えるとテストが落ち、実際の値が表示されることを確認済み。
- Rust 1.99 で使えるようになった機能をほかにも調べたが、置き換える箇所はなかった。`String::from_utf16le_lossy` で `text.rs` の UTF-16 デコードを置き換える案は採らなかった。encoding_rs と違って先頭の BOM を取り除かないため。
- allow-by-default の lint `dead_code_pub_in_binary`（1.97）も入れなかった。gui クレートはモジュールがすべて非公開なので、未使用の `pub` は既存の `dead_code` がすでに拾っている。workspace 全体で有効にすると、lib のテストハーネスで、gui から使っている `pub` 項目が誤検知される。

---

## 2026-10-13 日本語入力の確定と前後してクリックで欄を離れたとき、欄へ引き戻さないようにした

**修正:** 日本語入力の確定と同じころに欄の外（空白やボタン）をクリックすると、フォーカスが欄へ引き戻されることがあった。確定直後に欄がフォーカスを失ったときの引き戻しには、「マウスで離れたなら戻さない」という例外がある。ところがこの例外は押下で判定しており、egui 0.36 が空白やボタンのクリックで欄のフォーカスを外すのは解放のフレームなので、押下・解放・確定が同じフレームに揃ったときしか効いていなかった。今は、フォーカスを失ったフレームに押下かクリックがあった欄を記録し、次のフレームまで見る（別のテキスト欄へは押下のフレームで移るので、押下も見る）。確定のフレームの Enter は、クリックで離れた欄でも検索に使わない（離れた欄は次のフレームも「フォーカスを失った」扱いのため、移った先の欄の Enter で検索を起動していた）。仕組みと、守っていない並び（移った先が後に描かれ、確定が押下の次のフレームに届く場合。以前と同じ）は `ARCHITECTURE.md`「IME 制御」。
- テストを `input_panel.rs` に 8 本足した。押下・解放・確定の届くフレームを 4 通りに変えたもの（以前の例外でも効く同フレームの並びを含む）、欄の中をクリックした次のフレームと、別の欄から検索語欄へクリックで移った次のフレームに、確定と Enter が同時に届いても検索を起動しないもの（2 本）、フォルダ欄や日付「以後」の欄を押下したフレームに確定が届いても引き戻さないもの（2 本）。欄の中・別の欄の 2 本は、途中の実装（直近 2 フレームのクリックの有無だけで判定する、記録が欄ごとでない）が実際に壊していた。記録する・押下も記録する・次のフレームも見る・失ったフレームだけを記録する・欄ごとに見る・確定のフレームは Enter で検索しない、の各部品と、フォルダ欄の `gained_focus()` で確定フラグを戻す処理は、壊すと対応するテストが落ちることを確認済み。
- 未確認: winit が IME の確定をどのフレームで届けるか。そのため、ずれた並びが実機でどのくらい起きるかは確かめていない。

---

## 2026-10-13 詳細ペインの「全文」にもハイライトを付けるようにした

**変更:** 詳細ペインの全文は、これまでハイライトなしで出していた。理由は「全文に印を付け直すには検索時のパターンが要るが、入力欄は検索後に変えられる」だった。そこで、検索を始めた時点のパターンを保存し、全文のすべての一致にハイライトを付けるようにした。パターンは、パーサーに渡すものと同じ関数で組み立てる（`searcher::main_search_patterns` を新しく切り出し、`compile_patterns` もこれを使う）。PDF は fuzzy 版を使う。印を付けるのは `matcher::mark_all_matches`（新規）で、抜粋と違って範囲で切らず、省略もしない。仕組みは `ARCHITECTURE.md` DP-UI-7 (2)。
- `docs/KNOWN_LIMITATIONS.md` の「詳細ペインの「全文」はハイライトされない」を削除し、参照していた箇所を直した。`docs/userguide.md` の詳細ペインの説明も直した。
- 新しいテストはいずれも、実装前に落ちること、または対応する処理を壊すと落ちることを確認済み。0 幅の一致を読み飛ばす処理は、外すとループが終わらなくなる（テストはタイムアウトで失敗する）。全角半角を無視する設定の引き渡しは、全文を半角カナにしたテスト（`full_text_marks_follow_the_width_setting_of_the_last_started_search`）で守る。パターンは全角に正規化されるため、全文が全角だと設定を渡し忘れても通ってしまう。
- テストで守っていない点: `full_text_source` から描画（`hit_text`）への受け渡し。印の有無はアクセシビリティの名前に出ないため、kittest では確かめられない。

---

## 2026-10-13 PDF の読めなかったページを、スキップ一覧に表示するようにした

**変更:** PDF の一部のページで文字の取り出しに失敗したとき、これまでは黙って読み飛ばしていた。今は、残りのページを検索したうえで、スキップ一覧の「エラー」タブに「一部のページを読めませんでした（ページ 3, 7）。読めたページだけを検索しました」と表示する。ヒットが 0 件でも表示する（探している語が読めなかったページにあるかもしれないため）。パーサーの窓口 `FileSearcher` に、既定の実装つきの `search_with_warnings` を足し、PDF だけが上書きする。そのため、ほかのパーサーは変えていない。経路と確かめた範囲は `ARCHITECTURE.md` DP-PDF-4。
- 既定の判断として、新しい表示の種類は作らず、既存のスキップ一覧（「エラー」タブ）に載せた。同じファイルが、結果と「エラー」タブの両方に出ることがある。
- `docs/KNOWN_LIMITATIONS.md` の「PDF の一部ページが抽出に失敗しても通知されない」を、残る制限だけの「PDF の壊れたページが、通知されずに空のページとして扱われることがある」に書き換え、ロードマップの行を削除した。`docs/PARSERS.md` と、`docs/userguide.md`（「通知されません」としていた記述、スキップ一覧と `skipped.csv` の説明）も直した。
- 未確認・テストの限界: 内容ストリームが壊れたページと、存在しないオブジェクトを参照するページを合成して試したところ、pdf_oxide はどちらもエラーではなく空のテキストを返した。そのため、一部のページだけが失敗する PDF を作れず、PDF の上書きから検索ループまでの配線は端から端までのテストで守っていない。警告の文と送信は、それぞれ単体テストで確かめた（いずれも実装前に落ちることを確認済み）。

---

## 2026-10-13 ファイルの開き方についての文書を、実際の動作と公式の情報に合わせた

**変更（文書のみ。コードは変えていない）:** 設計書と利用者ガイドは「左ダブルクリック・Enter・詳細ペインの「ファイルを開く」は読み取り専用で開く」と書いていたが、読み取り専用の指定を付けて起動するのは Excel と PowerPoint だけで、Word などは OS の既定の開き方（編集できる状態）で開く。また、Microsoft の「Command-line switches for Microsoft Office products」を確認したところ、Excel の `/r` は読み取り専用で開くと記載がある一方、PowerPoint の一覧には `/r` も読み取り専用の記述も無かった。Word は、同じ一覧にローカルのファイルを読み取り専用で開くスイッチが載っていない（スイッチ以外の手段は調べていない）。Office URI スキームの読み取り専用の指定（`ofv`）は http / https だけが対象と書かれていた。調べた範囲と出典は `ARCHITECTURE.md` DP-UI-5「開き方」（新設の段落）。文書を実態に合わせる対応にとどめたのはユーザー決定。
- `ARCHITECTURE.md`: DP-UI-5 の操作表（左ダブルクリック・Tab → Enter・Enter）と DP-UI-7 (3) の「読み取り専用で開く」を、Excel / PowerPoint と Word などで書き分けた。
- `docs/userguide.md`: ボタン・操作の表と「ファイルを開く」の表を直し、Word は編集できる状態で開くこと・PowerPoint の読み取り専用は未確認であることを書いた。
- `docs/KNOWN_LIMITATIONS.md`: 「Word 文書は「開く」で編集できる状態で開く」「PowerPoint が読み取り専用で開くかは確認できていない」を追加した。
- 未確認: PowerPoint に `/r` を付けたときの実際の動作（開発環境に Office が無い）。ファイル名のツールチップは PowerPoint にも「読み取り専用で開く」と出るが、コードを変えない方針なので文言はそのままにした。
- レビューでの修正: Word について「起動方法が無い」と言い切っていた箇所を「公式の一覧に載っていない」に改めた。Office の実行ファイルが見つからないときは読み取り専用の指定が付かないことを書き足した。確かめていない画面の文言・操作手順を利用者向けの文から外した。

---

## 2026-10-13 「該当箇所」の抜粋の中にある一致に、すべてハイライトを付けるようにした

**変更:** これまでは最初の一致 1 か所だけにハイライトを付けていた。`;` 区切りで複数の語を指定したときに 2 つ目の語に印が付かず、同じ語が繰り返し出るときも同じだった。今は、抜粋（最初の一致の前後 40 文字）の中にある一致すべてに付ける。抜粋の範囲と長さは変えていない（範囲の外・端にかかる一致には付けない）。描画（`widgets.rs`）と CSV 出力は以前から複数の印に対応していたので、変更は `matcher.rs::highlight_match_from` だけ。仕組みは `ARCHITECTURE.md` DP-PARSER-15（新規）。
- `docs/KNOWN_LIMITATIONS.md` の「複数キーワード検索のハイライトは最初に見つかった1箇所のみ」を、残る制限だけの「「該当箇所」の抜粋に入らない一致にはハイライトが付かない」に書き換えた。`docs/userguide.md` の結果の列の説明も直した。
- 新しいテストはいずれも、対応する処理を壊すと落ちることを確認済み。範囲の外・端にかかる一致の判定、正規化前後の位置の対応（半角カナの濁点で文字数が変わる場合）がその対象。0 幅の一致を読み飛ばす処理は、外すとループが進まなくなるので壊しての確認はしていない（テストは 0 幅の一致に印が増えないことを確かめる）。

---

## 2026-10-13 .xlsx / .xls の日付セルを、2026/4/1 などの日付の書き方で検索できるようにした

**変更:** 日付・時刻の表示形式を持つセルを、格納値の通し番号（シリアル値。2026/4/1 は `46113`）ではなく、`2026/4/1`・`2026/04/01`・`2026年4月1日` の書き方で照合する。時刻があれば ` 9:00` を付け、時刻だけの値は `9:00` にする。結果の全文には、一致した書き方を出す。シリアル値ではヒットしなくなった。候補の書き方・シリアル値を外すこと・.xlsx と .xls を一緒に対応することは、ユーザー決定。仕組み・判定の出典・未検証の限界は `ARCHITECTURE.md` DP-PARSER-14。
- 候補は `excel/date_text.rs`（新規）が作り、.xlsx と .xls の両方が使う。そのため、同じ日付セルは形式によらず同じ書き方でヒットする。
- .xlsx は styles.xml の書式番号から日付を判定する（`parse_date_xf_indices`）。日本語版 Excel が書式文字列を書かずに番号だけで参照する組み込み書式（31 = `yyyy"年"m"月"d"日"` など）も、仕様の一覧に基づいて日付として扱う。1904 年基準のブックにも対応した。
- 既存のテスト `numeric_and_date_cells_use_stored_value_like_xlsx`（xls.rs）は、日付をシリアル値で照合する旧仕様を固定していた。ユーザー決定の仕様変更に合わせて、日付を日付の書き方で照合する `numeric_cells_use_stored_value_and_date_cells_use_date_texts_like_xlsx` に書き換え、経過時間のセルは格納値のまま、という条件を足した。
- `docs/KNOWN_LIMITATIONS.md` の「数値・日付セルは画面の表示どおりには検索できない」を、残る制限（桁区切り・パーセント・和暦など）だけの「数値セルと和暦の日付は画面の表示どおりには検索できない」に書き換えた。
- 実ファイル（GIF fixture `451-8-1_別表各種調達標準の比較.xlsx` の B1。組み込み書式 31、格納値 43552）が `2019年3月28日` でヒットし、`43552` ではヒットしないことを確認した。組み込みの日本語の書式番号を判定から外すと、このテストが落ちる。新しいテストはいずれも、対応する処理を壊すと落ちることを確認済み。
- 未確認: .xls で日本語版 Excel が和暦・年月日の書式の記録を書くか（書かないなら、その .xls の日付は通し番号で照合される）。
- レビューでの修正: 条件付き書式（`dxfs`）の `numFmt` が書式番号の判定を上書きしないようにし、空要素の `<cellXfs/>` の後ろの `xf` を数えないようにした。9999/12/31 より後の値は日付にしない。時刻だけの値にもゼロ埋めの候補（`09:00`）を足した。日付の判定をしない `parse_sheet_cells` はテスト専用にした。calamine から引き継ぐ癖（シリアル値 60）と、テストで守れない 1 行（.xls の 1904 年基準の受け渡し）は DP-PARSER-14 に書いた。

---

## 2026-10-12 xlsx のヘッダー/フッターで、書式コードに分断された語がヒットしない問題を修正

**変更:** ヘッダー/フッターの生の文字列をそのまま照合していたため、語の途中に書式コード（一部だけ太字にした `機&B密`、フォント指定、フォントサイズ）が入ると、その語がヒットしなかった。`split_hf_sections`（`excel/xlsx_xml.rs`）で書式コードを除き、左・中央・右の区画ごとに照合する。結果は区画ごとに分かれ、場所は `ヘッダー(左)` / `フッター(偶数ページ・中央)` のように表示する。ページ番号などのフィールドは `&[ページ番号]` のような Excel の表記で残す（区画とフィールドの扱いはユーザー決定）。仕様の出典・仕様に無い扱い・未検証の点は `ARCHITECTURE.md` DP-XLSX-5。
- 結果テーブルでは、ヘッダー/フッターをページ上の並び（ヘッダー → フッター、通常 → 偶数 → 最初のページ、左 → 中央 → 右）で並べる。場所の文字列のまま比べると中央 → 右 → 左の順になるため、並べ替えのキーだけを置き換える（`app_logic.rs::key_part`、`ARCHITECTURE.md` DP-XLSX-5）。
- `docs/KNOWN_LIMITATIONS.md` の「XLSX のヘッダー/フッターはセクション未分割」とロードマップの行を削除した。
- 書き直す前は見た目の問題（制御コードが見える）として扱い、優先度を低くしていた。KNOWN_LIMITATIONS を利用者の立場で見直したときに、取りこぼしだと判明した。
- 実ファイル（GIF fixture `438_コアデータモデル_DMD.xlsx` の `&L&28GIFコアデータモデル　&A`）で、場所が `ヘッダー(左)` になり、`&28` が除かれることを確認した。新しいテストはいずれも、対応する処理を壊すと落ちることを確認済み。

---

## 2026-10-12 IME の入力制御に守りのテストを追加

**変更:** 2026-04 の IME 修正（kittest 導入前）には回帰テストがなかったため、6 本を足した（`input_panel.rs`）。本体は変えていない。変換中の Tab でフォーカスが移らない（`lock_focus`）、確定と同じフレームの Enter で検索を起動しない（検索語欄・詳細の欄）、確定の次のフレーム以降の Enter では起動する（フレーム先頭のリセット）、Disabled を出さない IME でも別の欄にフォーカスすれば変換中の状態が解ける（`gained_focus`）、詳細の欄で IME なしの Enter が検索を起動する（対照）。いずれも守る行を壊すと落ちることを確認済み。
- egui_kittest の `Harness::event` は積んだイベントを 1 件ずつ別フレームで処理するため、同じフレームに届く確定と Enter は `input_mut().events` に直接積んで `step()` を 1 回呼ぶ。
- `handle_input_field_enter` の `no_mouse_press`（確定したフレームでもマウスで欄を離れたらフォーカスを戻さない）はテストにできなかった。確定と同じフレームのクリックを 3 通り試したが、ガードを外すと落ちる形を作れなかった。この分岐に届く入力経路は未検証。
- 「本番（Windows の winit）で確定と Enter が同じフレームに届く」という前提は `app.rs` のコメントによるもので、確かめていない。

---

## 2026-10-10 結果テーブルでキーボードによる行の選択と、選択行への操作ができるようにした

**変更:** マウスを使わずに結果の行を選び、選んだ行に操作できるようにした。↑↓・PageUp/PageDown・Home/End で選択を動かし（ファイル別表示では見出し行を飛ばす。表示範囲の外の行へ動かすと表がスクロールする）、Enter で読み取り専用で開き、Ctrl+C で場所をコピーし、Ctrl+E でフォルダを開く。詳細ペインの 3 つのボタンと Enter / Ctrl+E / Ctrl+C が 1 対 1 で対応する。次の行を決める処理は純粋関数 `navigate_selection`（`app_logic.rs`）、キーの処理は `results_view.rs` の `keys_enabled` / `handle_move_keys` / `handle_action_keys`。検索語欄・ポップオーバーの操作中は受け付けない。キーごとの競合と規則は `ARCHITECTURE.md` DP-UI-8、操作の一覧は DP-UI-5。
- `docs/KNOWN_LIMITATIONS.md` の「キーボードだけでは結果の行を選べない」を解消して削除し、代わりに「該当箇所の文字をクリックして行を選んだ直後の Ctrl+C は、場所ではなく該当箇所の全文をコピーする」を追加した（ユーザー決定: ラベルの文字列のコピーを優先する）。
- `docs/userguide.md` の操作の表にキー操作を追加した。
- 最終レビューの修正: `navigate_selection` の PageDown を `saturating_add` にし（`PageDown(usize::MAX)` で debug の桁あふれ panic。`navigate_page_down_with_a_huge_page_does_not_overflow` で固定）、↓ のスクロール（`keyboard_arrow_down_scrolls_to_the_row_below_the_view`）と PageDown の厳密な行数（`keyboard_page_down_moves_about_one_page_and_scrolls`）をテストで固定した。

**実機確認（release ビルド、GIF fixture「データ」で検索の 383 件・ファイル別表示）:** ↓（選択なし）で先頭ヒット、↓ 連打で見出し行を飛ばす、Ctrl+C で場所とトースト、該当箇所を 1 回クリックしてからの Ctrl+C は全文（トーストなし）、続けて ↓ → Ctrl+C で場所、ドラッグで選んだ一部の文字のコピー、Home → PageDown でのスクロール、End、検索語欄で Home/↑/↓ を押しても選択が動かない、ツールチップ表示中の ↑ で選択が動く、Ctrl+E でエクスプローラーが開く、をいずれも確認した。**Enter でファイルを開く操作は実機では未検証**（Word が起動して閉じられないため）。kittest 4 本（`keyboard_enter_*`）で被覆している。

---

## 2026-10-06 結果テーブルで Tab を押しっぱなしにしたときの守りのテストを追加

**変更:** Tab・Shift+Tab を押しっぱなしにしたキーリピート（60fps で 2 フレームに 1 回）でも、スクロールのアニメーションが追いつき、表の外へ抜けずに最後まで進み先頭まで戻れることを、一覧・ファイル別の両方でテストに固定した（`results_view.rs` の `held_tab_keeps_up_with_the_scroll_*`）。kittest は既定でスクロールのアニメーションを切るので、本番の既定値に戻したハーネスで回す。隣の行まで先回りして見せる余白を外すと落ちることを確認済み。描画が 1 フレームにリピート 1 回まで落ちる（30fps 前後）と追いつかないことは試験で確かめたが、直していない（アニメーションなしで瞬時にスクロールする案は、ファイル別表示の Shift+Tab が 2 フレームに 1 回でも抜けるようになり、かえって悪化した）。

---

## 2026-10-06 結果テーブルで Tab・Shift+Tab が表示範囲の外の行へ進めず、表の外へ抜ける不具合を修正

**変更:** 結果テーブルのセル（ファイル名・フォルダ・場所、ファイル別表示の ▼/▶）を Tab でたどると、見えている最後の行の先へ進めず、画面の先頭（入力部）へ抜けていた。Shift+Tab でも見出し行の裏で同じことが起きた。キーボードでフォーカスを受けたセルを、上下の隣の行まで見えるようにスクロールするようにした（`results_view.rs` の `scroll_into_view_on_key_focus`。仕組みは `ARCHITECTURE.md`「UI 構造」）。マウスのボタンが押されているフレームではスクロールしない（ダブルクリックの 2 回目が別の行に当たらないように）。一覧・ファイル別の両方で、Tab で最初は描かれていなかった行まで進み Shift+Tab で先頭まで戻れることと、マウス操作で表が動かないことをテストで固定した。

---

## 2026-10-06 ポップオーバーのチェックボックス・スライダー・更新日時の「以前」の欄にフォーカスの守りのテストを追加

**変更:** 種別・オプションのチェックボックス（`check_row`）を Space で切り替えて「既定: オン／オフ」が出ても、詳細の並列スレッド数のスライダーを矢印キーで動かして「既定: 0（自動）」が出ても、フォーカスが外れず続けて操作できることを確かめるテストを足した。更新日時の「以前」の欄にも、「以降」の欄と同じテストを足した。「以降」のテストだけでは、注記が 2 つの欄の間に入る崩れ方を検出できない。いずれも注記は部品の後ろに出るので今は安全で、本体は変えていない（`input_panel.rs`）。

---

## 2026-10-06 キャンセル・ツールバーのトグル・列見出し・見出し行のファイル名で、キーボードのフォーカスが外れる不具合を修正

**変更:** Tab で寄せた次の部品が、その前の部品の出入りでフォーカスを失っていた。いずれも明示 id で固定し、外れないことを確かめるテストを足した（仕組みは `ARCHITECTURE.md`「UI 構造」）。
- 検索中の「キャンセル (Esc)」: 進捗の件数や「処理中: …」が出たとき（`results_toolbar.rs` の `running_row`）
- ツールバー右寄せの「一覧」「ファイル別」・再検索: 幅を変えて形式バッジなどが省かれたとき（`done_row`）
- 一覧表示の並べ替えボタン・ファイル別表示の「すべて折りたたむ」: 詳細ペインが出入りしたとき（`results_view.rs`）
- ファイル別表示の見出し行のファイル名: 幅を変えてフォルダが出入りしたとき

---

## 2026-10-05 詳細ポップオーバーの更新日時の欄にフォーカスの守りのテストを追加

**変更:** 更新日時の「以降」の欄に 1 文字目を打って「既定: 空」が出ても、フォーカスが外れず 2 文字目が入ることを確かめるテストを足した（`input_panel.rs`）。日付の 2 つの欄は横並びの子 Ui に入り、注記はその後ろに出るので今は安全だが、欄の前に出入りする部品を置くと id がずれる。欄には名前が無いので、テストは「更新日時」のラベルと同じ行の入力欄で探す。

---

## 2026-10-05 検索語欄・フォルダ欄にフォーカスの守りのテストを追加

**変更:** 入力エラーのある検索語欄・フォルダ欄に 1 文字目を打ってエラーが消えても、フォーカスが外れず 2 文字目が入ることを確かめるテストを足した（`input_panel.rs`）。エラーの印は欄の枠を描くだけで部品を置かないため今は安全だが、欄の前にエラー表示を出す変更が入ると、結果の絞り込み欄と同じ不具合になる。

---

## 2026-10-05 結果テーブルで Tab で寄せたセルのフォーカスがスクロールや幅の変更で外れる不具合を修正

**変更:** 結果テーブルで Tab で寄せたセル（ファイル名など）が、少しスクロールして表示範囲の先頭行が変わったり、ウィンドウ幅が 1000pt をまたいで詳細ペインが出入りしたりすると、フォーカスを失っていた（Enter で開けなくなる）。セル・見出し行の中身の id を結果の番号で固定した（`results_view.rs` の `with_stable_id`。仕組みは `ARCHITECTURE.md`「UI 構造」）。

---

## 2026-10-05 詳細ポップオーバーの欄にもフォーカスの守りのテストを追加

**変更:** 詳細ポップオーバーの Grid の欄（`advanced_text_row`）でも、1 文字目を打って「既定: 空」が出たときにフォーカスが外れないことを確かめるテストを足した。除外の欄のテストと手順を共通のヘルパーにまとめた（`input_panel.rs`）。

---

## 2026-10-05 入力部のポップオーバーで自動 id がずれないことをテストで固定

**変更:** 入力部のチップと「☰」、ポップオーバーの中の欄を点検した。ポップオーバーの開閉状態や入力中の欄の id がずれる箇所はなかった（「既定: …」の注記は `ui.horizontal` の子 Ui の中か、その欄の後ろに出て、注記が変わるのは自分の欄を編集したときだけ）。この構造が崩れないよう、除外の欄に 1 文字目を打って注記が出てもフォーカスが外れないことを確かめるテストを足した（`input_panel.rs`）。

---

## 2026-10-05 スキップ一覧を開いたままウィンドウ幅を変えるとポップオーバーが閉じる不具合を修正

**変更:** 形式バッジ・語別表示が幅で出入りすると「⚠ スキップ N 件」ボタンの自動 id がずれ、ポップオーバーの開閉状態が別物になっていた。`push_id` では子の自動 id が固定されないため、`UiBuilder::id` の明示 id に替えた（`results_toolbar.rs` の `done_row`）。

---

## 2026-10-05 相対パスの区切りを `\` に統一、見出し行を「フォルダ → ファイル名」の順に

**背景:** 結果のパスだけが `/` 区切りで、検索フォルダ欄やエクスプローラーの表記と食い違っていた（`/` にした理由の記録はない）。ファイル別表示の見出し行は、ファイル名が先でフォルダが右にあるため、バージョン別のフォルダ構成でどこのファイルか分かりにくかった。

**変更:**
- 検索ルートからの相対パス（結果の `file_name`・スキップ／対象外の通知・走査エラー）を `\` 区切りにした（6 か所を `searcher::relative_display_path` に集約）。絞り込み欄は `\` で入力する。CSV 出力（結果・スキップ一覧）とクリップボードのコピー（場所のコピー）のパスも `\` 区切りになる。フォルダ順の並びが一部変わる。仕様は `ARCHITECTURE.md` DP-PARSER-4。
- ファイル別表示の見出し行を「▼/▶・バッジ・`フォルダ\`・ファイル名・N 件」の順にした。幅が足りないときはファイル名を優先する。仕組みは `ARCHITECTURE.md`「UI 構造」、操作は `docs/userguide.md`。

---

## 2026-10-05 結果の絞り込み欄で 1 文字目にフォーカスが外れる不具合を修正

**変更:** 「×」が欄の前に出入りして欄の自動 id がずれていたため、id を固定した（`widgets::ime_text_field_with_id`）。

---

## 2026-10-05 ファイル別表示に一括折りたたみ／一括展開

**背景:** 見出し行の ▼/▶ は 1 ファイルずつの開閉しかなく、ファイル数が多い結果を俯瞰しづらかった。

**変更:** ファイル別表示の表ヘッダー「該当箇所」列の右端に、一括トグル（「▼ すべて折りたたむ」／「▶ すべて展開」）を追加した。仕組みは `ARCHITECTURE.md`「UI 構造」、操作は `docs/userguide.md`。

---

## 2026-10-01 UI 再設計: 2 行入力・条件チップ・ファイル別の結果・詳細ペイン

**背景:** 入力部が縦に長く（対象種別・詳細設定・保存ボタンが常時並ぶ）、結果は 8 列の表だけで、
同じファイルのヒットが散らばって読みづらかった。進捗・絞り込み・統計も 3 つのパネルに分かれていた。
あわせて、実装前の調査で見つかった不具合 2 件（下記 P6・P1）を同時に直した。

**変更:**
- **入力部**を 2 行（フォルダ・パターン）と条件チップ 4 つ（種別・除外・オプション・詳細）に変えた。
  チップを押すとポップオーバーが開き、外側のクリックか `Esc` で閉じる（中のチェックを押しても閉じない）。
  既定から変えたチップは色に加えて「●」で示す（オプションと詳細のチップは「N 件変更」も出す。種別と除外は要約の文言そのもの）。変えた欄の横に「既定: …」を出す。
  「既定に戻す」でチップ 4 つをまとめて戻す。正規表現は「`.*`」トグルになった。保存・読み込み・テーマ切替は「☰」メニューへ移した。
  インラインで開閉する「詳細設定」（`CollapsingHeader`）は廃止した。
- **結果**を 1 行のツールバー（進捗・件数・語別・形式別の内訳・スキップ・絞り込み・表示切替・再検索）と、
  ファイル別のグループ表示（一覧表示はトグルで残した）に変えた。検索中は到着順の一覧で、完了時にファイル別に替える。
  スキップ一覧はポップオーバーになり、結果の表の位置を動かさない。一覧は 8 列から 6 列（種別バッジ・フォルダ・ファイル・場所・
  ヒットした語・該当箇所）になった。シート・場所・種別は並び順の隠しキーとして残してあり、並びの安定性は変わらない。
- **1 クリックで行を選択**し、ウィンドウ幅 1000 以上で**詳細ペイン**を出す（ファイル・場所・該当箇所とボタン 3 つ）。
  操作の原則を「1 クリック＝アプリ内の操作、ダブルクリック＝別のアプリで開く」に揃えたため、
  **フォルダ列の 1 クリックでエクスプローラーを開く動作はダブルクリックに変わった**。
- ステータスバーから件数を外し（ツールバーと重複するため）、入力エラーはフォルダ欄・パターン欄の枠を警告色にして示す。
- **不具合 P6**: 検索中に入力欄で Enter を押すと、検索が二重に起動していた。検索中は起動しない。
- **不具合 P1**: ドリルダウン（「この N ファイルで再検索」）が、対象を設定するだけで再検索しなかった。押すとすぐ再検索する。
- **記号の字形**: 条件チップの「▾」、見出し行の開閉記号「▾」「▸」、絞り込みのクリア「✕」が、同梱フォント（NotoSansJP と egui 既定）に字形がなく □ で描かれていた。字形のある「▼」「▶」「×」に変えた（`theme.rs` のテスト `ui_symbols_have_glyphs` が、本番コードの文字列リテラルから集めた UI の記号（ASCII・かな・漢字・全角記号以外）に字形があることを検査する）。
- **起動時のステータス文**: 「検索開始」を押すよう案内していたが、ボタンは「▶ 検索」に変わっていた。ボタン名の定数 `SEARCH_BUTTON_LABEL`（`search_controller.rs`）を、ボタン・起動時のステータス文・結果領域の空の案内文（`empty_state_guide()`）のすべてが参照するようにした。
- **チップの「▼」の余白**: 「▼」がチップの右の枠（角丸）に接していた。「▼」の後ろに空白を 1 つ足し、右側にも左側と同程度の余白を取った。
- **改行を含む該当箇所**: 結果の行（ファイル別・一覧とも）では、該当箇所に改行があると 2 行目の上半分が行の下端で切れて見えていた。結果の行では改行を空白 1 つに置き換えて 1 行で描く（PDF の抽出と同じ扱い）。詳細ペインの抜粋は改行を残す（`ARCHITECTURE.md`「ハイライト描画パイプライン」）。
- **ドリルダウン直後の panic** を直した。ツールバーの操作で結果とキャッシュが空になった同じフレームに、テーブルが古い行数で
  空のキャッシュを添字で引いていた。表示順キャッシュの更新を描画の直前にもう一度行い、行数も更新後の値から取る
  （`ARCHITECTURE.md` DP-SORT-8）。
- **セッション JSON**: `show_advanced` を廃止した（`ARCHITECTURE.md` DP-SESSION-3）。旧形式の JSON は引き続き読み込める。
- **保存済みの高さ・列幅はリセットされる**: パネルの ID（`input_panel_v2` ほか）とテーブルの `id_salt`
  （`results_list_v2`・`results_grouped_v2`）を付け替えたため、以前に保存されたパネルの高さ・列幅は引き継がれない
  （一覧・列の構成が変わったため。`ARCHITECTURE.md`「永続化される UI 状態に注意」）。

**文書:** `ARCHITECTURE.md`（UI 構造・最小ウィンドウの実測値・永続化される UI 状態・DP-UI-5 の改訂・DP-UI-6/7・DP-SORT-10）、
`docs/userguide.md`（画面説明の全面更新。保存完了が「ポップアップ」でなく通知（トースト）であるという食い違いを解消）、
`docs/KNOWN_LIMITATIONS.md`、`docs/PERFORMANCE.md`、`docs/TESTING.md`。
既知の制限のうち、インラインの詳細設定・スキップ一覧が前提だった 3 件を削除した。詳細設定の 2 件（詳細設定の行が 725.9px で右にはみ出す・低いウィンドウで詳細設定の
中身の高さが 0 になる）はインラインの詳細設定ごと廃止したため、残る 1 件（低いウィンドウでスキップ一覧が出ない）は
スキップ一覧をポップオーバーにして結果の表の位置を動かさなくしたためである。
新しく書いた制限は 4 件（キーボードで選択を動かせない・幅 1000 未満で詳細ペインが出ない・詳細ペインの全文はハイライトなし・
該当箇所が長いと横スクロールが要る）。

**最終レビューの修正:**
- **ファイル別表示の性能**: 絞り込みの打鍵や ▼/▶ のたびに全件ソートが走っていた。Folder・昇順の並びを件数が変わるまで
  使い回し、打鍵は絞り込み、▼/▶ は束ね直しだけにした（10 万件で 1 回 約 160 ms → 打鍵 約 45 ms・▼/▶ 約 12 ms。
  `ARCHITECTURE.md` DP-SORT-10、数値は `docs/PERFORMANCE.md`）。
- **ダークの控えめな文字のコントラスト**: 見出し行のフォルダ名・「N 件」・ヒット行の種別タグが、帯・選択行の上で AA 4.5:1 に
  届かなかった（3.56:1・3.83:1）。専用の色 `subdued_text_color` に替えた（`ARCHITECTURE.md` DP-UI-5）。
- 文書: DP-SORT-10 の「同じファイルのヒットが連続する」の誤りを直し、KNOWN_LIMITATIONS の詳細ペインの理由を
  DP-UI-7 への参照だけにした。
- **並べ替えの最終タイブレーク**: 「資料1.xlsx」と「資料01.xlsx」のように `natural_key` が衝突する別ファイルの行が、
  到着順しだいで入れ替わりうる状態だった。キー列が同値のときは `file_path` の昇順で決める（`ARCHITECTURE.md` DP-SORT-1）。
- **ドリルダウン対象の集計**: 打鍵 1 回の内訳を測ったところ、4 つの処理のうちドリルダウン対象の集計が最も重かった。
  アロケーションを減らし、10 万件でこの処理が 約 15 ms → 約 9 ms になった（`ARCHITECTURE.md` DP-SORT-10、
  内訳は `docs/PERFORMANCE.md`）。

**未計測:** ソートの実測値のうち、一覧表示のもの（`docs/PERFORMANCE.md`）は変更前の列構成のままで、再計測していない
（`ARCHITECTURE.md` DP-SORT-10）。ファイル別表示は 10 万件で実測した。

**テスト:** 最終のワークスペース全体の実行（`cargo test --workspace`）で、core 407 件・統合 360 件（`#[ignore]` 18 件を除く）・
GUI 159 件（ベンチ用の `#[ignore]` 1 件を除く）がすべて成功。最小ウィンドウ（700×420）の受け入れテストを追加し、一覧でヒット行 8 行以上（正規表現エラー帯・ドリルダウン中・「ℹ 正規表現」を
同時に出した状態では 7 行以上）、ファイル別で見出し 1 行 + ヒット 7 行以上（両状態とも）を固定した。
実機（リリースビルド）で次を確認した: `tests/fixtures/GIF` を「住所;氏名」で検索（725 件）、見出し行の「▼」「▶」での開閉、
1 クリックでの行の選択と詳細ペイン、ファイル別と一覧の切り替え、絞り込みの「×」でのクリア、700×420 で入力部・チップ・ツールバー・
結果の 1 行目が重ならないこと（詳細ペインは出ない）、フォルダ欄に貼り付けた直後のクリックでパターン欄にフォーカスが移ること、
条件チップのポップオーバー内の欄・フォルダ欄・パターン欄での日本語 IME 入力（オーナーが手で確認）。上の「記号の字形」「起動時のステータス文」「チップの「▼」の余白」
「改行を含む該当箇所」の 4 件は、この確認で見つけて直した。ダブルクリックで別のアプリを開く操作は実機で確認していない。

---

## 2026-09-29 ウィンドウが最小サイズを下回ったときに自動で広げる

**背景:** 実画面の確認で、最小サイズ（内寸 700×420）が守られるのはマウスでのリサイズだけだと分かった。
外部からのサイズ変更（ウィンドウ配置ツール等）では内寸 684×381 まで縮み、結果テーブルの 1 行目が消える。
その状態で終了すると、保存されたサイズで次回も最小値未満のまま起動していた。

**変更:**
- 毎フレーム内寸を確認し、最小値を下回った軸だけを最小値まで広げるようにした。最小化・最大化・フルスクリーン中は
  何もしない。補正要求が無視されて同じサイズが続く場合は再送しない。
- 最小サイズは文字の拡大（Ctrl+= のズーム）に追従する。拡大するとウィンドウが最小サイズ相当まで広がり、
  倍率を戻しても縮めない（どの倍率でも結果テーブルの 1 行目を残すため。ユーザー決定）。OS に渡す下限も、
  倍率や表示倍率（DPI）の異なるモニタへの移動に合わせて送り直すので、端をドラッグしても押し返しは起きない
  （モニタ間の移動は実機では未検証）。
  仕組みは `ARCHITECTURE.md`「ウィンドウ寸法は `app.rs` の定数が単一の真実源」。

**テスト:** 判定関数の単体テスト 6 本と kittest 10 本（最小値未満で `InnerSize` が発行される／以上では発行されない／
同じサイズで再送しない／最小化・最大化・フルスクリーン中は発行しない／初回・ズーム変更時・DPI 変化時だけ
`MinInnerSize` を送る／ズーム・DPI が変わったフレームでは `InnerSize` を見送り次フレームで出す）を追加。いずれも実装を壊して失敗することを確認済み。実画面で、
外部からの縮小・最小値未満で保存されたサイズからの起動が 700×420 に補正されること、最小化→復元・最大化→復元で
サイズが変わらないこと、倍率 2.0 でドラッグしても押し返しが起きないことを確認した。

---

## 2026-09-29 場所列のコピーを全形式に拡張

**背景:** 場所列のクリックコピーは Excel のセル行だけで、影響調査で見つけた Word・PDF・PowerPoint などの箇所を
調査表に貼るには、ファイル名と場所を別々に写す必要があった。

**変更:**
- 場所列を全行クリック可能にした。Excel のセル番地・範囲の行は従来どおり `シート名!場所`、それ以外は
  「ファイル名 区分 場所」（空欄と `-` は省く。例: `手順書.pdf ページ3`）をコピーする
  （`app_logic::location_copy_text`。旧 `excel_cell_address` を置き換え）。
- 場所が空の行（PDF・PowerPoint 本文など）には、斜体の「コピー」を押し場所として表示する。色は付けない
  （薄い色はダークテーマの縞模様の行でコントラスト AA を下回るため。`ARCHITECTURE.md` DP-UI-5）。
- 修正: Excel の図形行で `Sheet1!図形`、名前付き範囲の行で `Data!Data!$B$2` のような壊れた値をコピーしていた。
  セルアドレス形式にするのは、セル番地に紐づく種別（セル・コメントなど）で、場所がセル番地・範囲の行だけにした
  （ユーザー定義の文書プロパティ名 `Rev1` のようにセル番地に見える値も誤判定しない）。

**テスト:** `location_copy_text` のテスト 14 本（形式別・セル判定の否定ケース・種別の許可リスト。旧 `excel_cell_address` のテストを置換）と、docx 行・場所が空の行の
クリックコピーの kittest 2 本を追加。いずれも実装を壊して失敗することを確認済み。

---

## 2026-09-29 語ごとのヒット件数（ヒットしなかった語の表示）

**背景:** 影響調査で `;` 区切りの複数語を検索したとき、一度もヒットしなかった語は結果テーブルに現れず、
抜け漏れに気づく手段がなかった。

**変更:**
- 検索パターンが 2 語以上のとき、統計サマリーバーの末尾に「⚠ ヒットなし N 語」（警告色）または
  「✔ 全 N 語ヒット」を表示する。マウスを重ねると語ごとのヒット件数（行数）を一覧表示する。
  キャンセルした検索では「（中断）」を付け、ツールチップで中断時点の件数であることを示す。
  最小ウィンドウで結果テーブルの 1 行目を残すため、行は増やさず同じ行に置いた。
- 統計バーが 1 行に収まらないときだけ形式別内訳「(Excel N / …)」を省き、ホバーで表示するようにした。
  件数が 5 桁規模になると、従来の統計バー単独でも最小幅を約 31px はみ出していた（レビューで最大桁の fixture を
  使って判明）。語別ラベルは常に残す。
- `MatchResult::matched_terms` を `String` から `Vec<String>` に変更し、表示・ソート・CSV 用の連結は
  `matched_terms_label()` に一本化した。`\;` でエスケープした語を文字列の再分割で数え間違えないため
  （`ARCHITECTURE.md` DP-SEARCH-1）。CSV の出力内容は変わらない。

**テスト:** 語別集計（`\;` を含む語・0 件の語・単一語で空）、キャンセル判定、統計バー末尾ラベルの文言とツールチップ、
最大桁の件数・12 語で最小ウィンドウ幅に統計バーが収まること（ヒットなし/全語 × キャンセルあり/なし、1 語検索）、
内訳の省略とホバー表示、正規表現モードの `\;` を含む語の集計を追加。いずれも実装を壊して失敗することを確認済み。

---

## 2026-09-28 取りこぼしの通知漏れ修正・表計算の数値セル照合の統一

**背景:** 仕様の敵対的検証で、「見落としのない検索範囲」を黙って崩す経路が見つかった。

**変更:**
- 読めなかったフォルダ（アクセス拒否・存在しないルート等）をスキップ一覧の「⚠ エラー」に
  「フォルダを読み取れません」として表示するようにした。従来は走査エラーを黙って捨てており、
  「該当なし」と区別できなかった（`ARCHITECTURE.md` DP-PARSER-13）。
- シンボリックリンク・ジャンクションを「📁 対象外」に「リンク」として表示するようにした。
  従来から追跡はしていなかったが通知もなく、`docs/userguide.md` は逆に「リンク先を再帰探索する」と
  書いていた（誤記を削除）。追跡しない方針は S-14 として明文化（リンク先 UNC による S-9 迂回防止。
  検索ルート自体がリンクの場合は例外として追跡される点も記載）。フォルダ除外パターンはジャンクションにも
  名前で適用する（file_type が dir でなく symlink のため、除外したリンクが対象外一覧を埋めていた。レビュー指摘）。
- xlsx の `t="n"` を明示した数値セルを、`t` 省略時と同じく格納値で照合するようにした（両者は
  ECMA-376 上同じ意味）。xls の数値・日付セルも格納値で照合するようにした（従来は文字列セルのみ）。
  表示値ではなく格納値で照合する制限を `docs/KNOWN_LIMITATIONS.md` に明記（DP-PARSER-14）。
- ドキュメント: UNC パスの回避策（ネットワークドライブの割り当て）を利用者向けに記載。
  DP-SESSION-5 の参照切れ、`.doc`/`.ppt` スタブの挙動説明（「常に空結果」→スキップ一覧に表示）を修正。

**テスト:** `search_conditions.rs` に 3 件（走査できないフォルダ・ジャンクション・除外したジャンクション）、`xlsx_xml.rs` と
`xls.rs` に単体テスト各 1 件を追加。いずれも実装前に失敗することを確認済み。ジャンクションのテストで、
従来ジャンクションが「追跡されず・通知もされない」状態だったことを実測で確認した。

---

## 2026-09-28 拡張子によるバイナリ除外の見直し・BOM 付き UTF-16 の未知拡張子対応

**背景:** 拡張子だけではバイナリと断定できない形式がある、というユーザー指摘。

**変更:**
- `BINARY_EXTS` から `obj`・`pdb`・`lib`・`db`・`class` を削除した。いずれも同じ拡張子の
  テキスト形式（Wavefront OBJ・Protein Data Bank・SPICE/KiCad ライブラリ、独自形式の日本語
  テキスト .class 等）があるため。本物のバイナリは中身の NULL 判定で引き続き対象外になる
  （理由表示が「バイナリ形式（拡張子）」から「バイナリファイル（テキスト検索対象外）」に変わる）。基準: `ARCHITECTURE.md` DP-PARSER-12。
- 未知拡張子の NULL 判定で、先頭が UTF-16 BOM（`FF FE` / `FE FF`）のファイルを除外しないようにした。
  従来は regedit の `.reg`（UTF-16LE BOM 付き）などが、デコーダーは対応済みなのに「バイナリ」扱いだった。
- サイズ上限を超えた未知拡張子のファイルは、先頭 512 バイトでバイナリ判定し、バイナリなら
  「サイズ超過」のスキップではなく「バイナリファイル（テキスト検索対象外）」の対象外にした
  （表から外した大きい `.pdb` 等がスキップ一覧を埋めないように。レビュー指摘）。UTF-32LE BOM
  （`FF FE 00 00`）は UTF-16 の例外から外した（UTF-16LE として化けるため）。
- `docs/userguide.md` の対象外理由の表が、内容判定の理由を実際の表示と異なる「バイナリ形式（内容検出）」と
  記載していたのを「バイナリファイル（テキスト検索対象外）」に修正した。
- `Cargo.lock` の依存クレート更新（lock のみ）を同梱。

**テスト:** `search_conditions.rs` に 6 件追加（曖昧拡張子のテキストが検索される／同拡張子の実バイナリ
ヘッダーが内容判定で対象外になる／BOM 付き UTF-16LE・BE が検索される／BOM なし UTF-16・UTF-32LE BOM は
対象外になる／サイズ超過のバイナリは対象外、テキストはサイズ超過スキップ／サイズ超過の既知形式 .xlsx は
バイナリ扱いせずサイズ超過スキップ）。旧仕様を表していた
`test_class_is_binary_ext_not_target` は仕様変更に伴い削除した。内容判定テストは NULL 判定を
一時的に無効化して落ちることを確認済み。

---

## 2026-09-22 ユーザビリティ改善（発見可能性）3点

**背景:** マニュアルを見ずにツール上のみで機能に気づけるかという観点でのユーザビリティ検討（`ARCHITECTURE.md` DP-UI-5）。

**変更:**
- 結果テーブルのクリック可能セル（フォルダ列・ファイル名列・場所列）に下線と
  `PointingHand` ホバーカーソルを追加し、ホバー前から「クリックできる」ことが見た目で
  分かるようにした（詳細・トレードオフ: `ARCHITECTURE.md` DP-UI-5）。フォルダ列の
  ホバーテキストはパスのみだったのを「クリックでこのファイルのあるフォルダを開く\n{path}」
  （2行）に改め、3列とも動作を説明する形に揃えた（レビュー指摘）。
- 検索パターン欄のプレースホルダーとホバーテキストで、既存の `;` 区切り複数キーワード
  OR検索（2026-09-19 実装済み・DP-SEARCH-1）を明示するようにした（機能自体は無変更）。
- 詳細設定「サイズ上限」欄に `0 = 無制限` のホバーテキストを追加した
  （`criteria.rs` のフィールドコメントで既に確定していた仕様の表示漏れ）。当初はラベルに
  直接 `(0=無制限)` と表示する案だったが、レビューで当該行が最小ウィンドウ（700px）で
  実測右端 725.9px と本変更より前から幅をはみ出していることが判明したため
  （`ARCHITECTURE.md` DP-UI-5「未解決」）、既存の日付欄と同じ `on_hover_text` 方式に
  変更して幅を追加しない形にした。この既存のはみ出し自体は本変更の範囲外として
  `docs/KNOWN_LIMITATIONS.md` に記録し、未修正のまま残している。

**テスト:** ロジック変更を伴わない UI 文言・見た目の変更のため新規テストは追加していない
（既存方針: `theme.rs` の配線はテストで保証しない）。ただしレビュー対応の過程で、
詳細設定の当該行が最小ウィンドウ幅をはみ出すかを実測する一時テストを作成し、
本変更前から既にはみ出していること（pre-existing）・ホバー方式への変更後は幅の悪化が
ないこと（元の725.9pxに復帰）を確認した上で、恒久テストとしては残していない
（本変更範囲外の既存バグを検知し続けると赤いテストが残るため）。
既存の最小ウィンドウレイアウトテスト群（`cargo test -p office_grep_gui`、39件）・
`cargo lint`・`cargo fmt --check` がすべて
パスすることを確認し、高さ方向のレイアウト回帰がないことを裏付けた。

## 2026-09-19 検索パターンの複数キーワード一括検索（A2）+「ヒットした語」列

**機能:** 「検索パターン」欄に `;` 区切りで複数の語を書けるようにした（例:
`請求書;見積書`）。いずれかの語に一致する行がヒットし、どの語に一致したかを
結果テーブルの新設「ヒットした語」列（種別と場所の間、CSV では種別と該当箇所の間）に
`"語A; 語B"` の形で表示する。除外パターン・ファイル除外パターンと同じ `;` 区切り記法。
`;` 自体を検索したい場合は `\;` とエスケープする（3欄共通）。

**実装方針:** 主検索は結合した1本の正規表現（`matcher::build_combined_pattern` /
`build_combined_fuzzy_pdf_pattern`）でパーサーに渡す（パーサー側は無変更）。「どの語に
ヒットしたか」は `searcher.rs::search_file` が `dispatch()` の結果（`full_value`）に対して
語ごとの後判定パターン（`TermPattern`、`OwnedPatternSet` と同様に general/pdf を対で持つ）で
判定する。ファイル種別に応じて `.general`/`.pdf` を選ぶのは DP-PDF-5 と同じ理由
（PDF fuzzy モードでは `full_value` が空白入りになるため、詳細: `ARCHITECTURE.md` DP-SEARCH-1）。
`\;` エスケープの分割・アンエスケープは `matcher::split_search_terms` /
`split_filter_terms` の1箇所に集約し、検索パターン・除外パターン・ファイル除外パターンの
3欄で共有する。

**変更箇所:** `MatchResult` に `matched_terms: String` を追加（各パーサーは
`String::new()` で初期化するのみ）。`ResultColumn::MatchedTerms` を追加（8列目、種別と
場所の間）。CSV は8列（`ヒットした語`を種別と該当箇所の間に追加）。結果テーブルの既定
列幅合計を既定ウィンドウ幅に収めるため、該当箇所列を 350px→265px に縮小。

**テスト:** `matcher::split_search_terms` / `split_filter_terms` の単体テスト、
`searcher.rs` に複数語・`ignore_width`・PDF fuzzy 弁別・`\;` エスケープの単体/統合テスト、
`tests/integration/matched_terms.rs`（語0個エラー・PDF fuzzy 後判定）、
`tests/integration/csv_output.rs` / `exclude_pattern.rs` に追加。

**レビュー指摘の修正（2026-09-20）:**
- `compute_matched_terms` の後判定が `matcher::normalize_pattern`（文字列全体の NFKC）を使っており、パーサー側の照合（1文字ずつの NFKC）と正規化が食い違って結合文字を含む行で `matched_terms` が空になっていた。共通関数 `matcher::normalize_for_match`（1 行につき 1 回正規化し、全語・全除外パターンを同じ戻り値に照合）に一本化して修正。除外パターンが結合文字を含む行を除外できなかった不整合も同時に修正（詳細: `ARCHITECTURE.md` DP-SEARCH-1）。
- PDF fuzzy ページモードで、結合パターンが同じ行に複数回ヒットすると行が語の数だけ分裂していた（「同じ行は1行」というユーザー決定に反する）。次の検索開始位置をマッチ末尾ではなく行範囲の末尾まで進めるよう修正（詳細: `ARCHITECTURE.md`「PDF 検索処理」）。この変更は単一語の PDF fuzzy 検索にも及ぶ: 同じ行範囲（マッチが跨る行。fuzzy の `\s*` は改行を跨ぐため複数行になりうる）に語が 2 回以上現れる場合、従来は出現ごとに 1 行だったのが 1 行にまとまる（行モードと同じ粒度。その行範囲の外にある出現は引き続き別々に報告される）。

## 2026-09-19 PDF の file_not_contains 全件除外バグを修正（DP-PDF-5）

**症状:** PDF の「文字間の空白・改行を無視」（`pdf_fuzzy_whitespace`、既定 ON）が有効なとき、
ファイル除外パターン（`file_not_contains`）を1つでも指定すると、主検索にヒットした PDF が
必ず除外されて結果に出なくなっていた。Office ファイル・テキストファイルは影響なし。

**根因:** 「照合するパターン」が `parser_registry::dispatch()` の引数 `pattern` と
`criteria.search_pattern`（生文字列）の2経路に分かれていた。`pdf.rs::search_pdf_text` は
fuzzy 有効時に引数 `pattern` を捨てて `criteria.search_pattern` から独自にパターンを
再構築していたため、`file_not_contains` の第2パス（除外パターンを `dispatch()` に渡す経路）
でも常に主検索語で照合されていた。

**修正方式:** パターンを渡す経路を `parser_registry::PatternSet { general, pdf }` の1本に
統一。fuzzy 変換は呼び出し側の `searcher.rs::compile_patterns()` が主検索・
`file_not_contains` それぞれについて事前に行い、`dispatch()` は PDF のときだけ
`patterns.pdf` を渡す。`matcher.rs` に fuzzy 変換版の結合パターン構築
（`build_combined_fuzzy_pdf_pattern`）を追加し、既存の `build_combined_pattern` と
内部ヘルパーを共有させた。`pdf.rs::search_pdf_text` は引数 `pattern` をそのまま使うだけの
単純な形になった。

**テスト:** `src/pdf.rs` に RED 駆動の単体テスト（`pattern` 引数が `criteria.search_pattern`
より優先されることを確認）、`tests/integration/file_not_contains.rs` に合成 PDF
（`pdf_table_duplicate::build_pdf` を再利用して組み立てる、実 PDF フィクスチャ不使用）を
使った統合テスト6件（除外パターンが PDF にヒットしない場合は結果が残る／ヒットする場合は
除外される、および fuzzy ON/OFF で `PatternSet.general`/`.pdf` の配線が実際に切り替わって
いることを弁別する4件）を追加。`matcher.rs` に `build_combined_fuzzy_pdf_pattern` の
単体テスト3件を追加。

## 2026-09-19 図形名を検索対象に追加・PDF の失敗ページ読み飛ばし（並列開発 3 件の統合）

機能候補の検討（先行する内部の調査メモの続き）で
選んだ項目を、worktree 上の別ブランチで並列実装して main に統合した。コードは各ブランチの
コミット、ドキュメント追従（本エントリ・`docs/KNOWN_LIMITATIONS.md`）は統合後にまとめて行った。

### 機能追加: 図形名（`cNvPr` / `docPr` の `name` 属性）を xlsx / docx / pptx の検索対象に

- `ItemType::ShapeName`（"図形名"）を追加し、既存の代替テキスト（`descr`）収集と同じ要素・
  同じ走査範囲から `name` 属性を取り、`location="図形"` の独立行として返す。Excel/PowerPoint の
  既定名は「フローチャート: 判断 5」「テキスト ボックス 7」のように図形の種類を含むため、
  `prstGeom` の対応表を持たずに種類でも検索できる。ODF は対象外
- 実ファイル検証（`tests/integration/gif_realworld.rs` に `#[ignore]` スモーク 5 件追加）:
  pptx「フローチャート」→ 18 件、xlsx「図」→ 18 件、docx「図」→ 9 件。併せて既存の
  代替テキスト検索を pptx（7 件）/ docx（1 件）の実ファイルで初めて検証し、
  `docs/KNOWN_LIMITATIONS.md` の未検証項目から pptx/docx の代替テキストを除外した
  （xlsx の代替テキストは fixture に `descr` が無く未検証のまま）
- 2026-08-20 のトリアージで「実ファイル入手待ち」として最後尾に置いた課題2（図形の種類情報）は、
  `tests/fixtures/GIF/411_GIF説明資料.pptx` に `flowChartProcess`×12 / `flowChartDecision`×4 /
  `custGeom` / `grpSp` / `txBox` が実在することを確認して前提が外れた。今回はその (a) フラット版

### 改善: PDF の一部ページが抽出に失敗してもファイル全体をスキップしない

- ページループを純粋関数 `assemble_pages_text` に切り出し、失敗ページは空文字列のスロットとして
  `\x0C` 区切りを維持したまま残りを検索する（後続ページの「ページN」番号は不変）。全ページ失敗時のみ
  最初の失敗理由で `Err`
- 一部失敗かつ成功ページが空白のみの場合は `resolve_extraction_result` が「スキャンPDF
  （テキスト未検出）」ではなく抽出失敗理由を優先し、破損ページを画像 PDF と誤診断しない
- 単体テスト 12 件追加（0 ページ・先頭/末尾/連続失敗・優先順位 4 ケース）。仕組みは
  `ARCHITECTURE.md` DP-PDF-4 に記録
- 読み飛ばしたページの通知は未実装（パーサー共通の戻り値型の変更が必要）。
  `docs/KNOWN_LIMITATIONS.md` の項目を「通知されない」に書き換え、ロードマップに追加

### 性能: `file_not_contains` の N パターンを 1 本の正規表現に結合し再パースを 1 回に

- `matcher::build_combined_pattern` を追加。各パターンを従来どおり `build_pattern` で個別に検証
  （エラー文言の帰属を維持）した後、正規化・エスケープ済み文字列を `(?:p1)|(?:p2)|…` で結合し
  同じフラグで 1 本にコンパイルする。`searcher.rs` の第 2 パス（`dispatch()` 再呼び出し）は
  パターン数によらず 1 回になった。`exclude_pattern`（行レベル除外）は無変更
- 実測（release・論理コア 16・`tests/fixtures/GIF/` 130 ファイル・主検索「の」6,431 件、
  `start_search()`〜`Done`、各 3 回中央値）: N=5 で 1,125ms → 377ms、N=20 で 3,853ms → 401ms。
  ヒット件数は前後で一致。条件と計測手順は `docs/PERFORMANCE.md`
- 仕様変更 2 点を `ARCHITECTURE.md`「非同期処理の仕組み」と `docs/KNOWN_LIMITATIONS.md` に記録:
  サイズ上限 S-4 が各パターンに加えて結合後の 1 本にも適用されるようになった／正規表現モードで同名の名前付きグループを
  複数パターンに持つと重複名エラーになる
- 初回の計測は検索対象種別が全 OFF・サブフォルダ未走査で 2 ファイルしか検索しておらず
  2〜3 桁小さい値を記録していた（レビューで既存節との桁の不整合から発覚）。教訓として
  「N=0 の計測値が既存の実測と桁で整合することを先に確認する」手順を `docs/PERFORMANCE.md` に残した

### 発覚した既存バグ（未修正・別件）: PDF の第 2 パスが除外パターンを使っていない

`pdf.rs::search_pdf_text` は `pdf_fuzzy_whitespace`（既定 ON）のとき引数 `pattern` を使わず
`criteria.search_pattern` から作り直すため、`file_not_contains` の第 2 パスでも主検索語で照合され、
主検索にヒットした PDF はファイル除外パターンが非空なら常に除外される。今回の変更に起因しない
（変更前後で同じ挙動）。除外パターンの生文字列を PDF 経路まで届ける設計が必要なので別件で対応する。
`ARCHITECTURE.md` DP-PDF-5 と `docs/KNOWN_LIMITATIONS.md`（回避策: fuzzy OFF）に記録した。

## 2026-09-19 「非表示シート・行・列を除く」のラベルを実効範囲に合わせて修正

`exclude_hidden` は Excel/ODS のシート・行・列だけでなく PowerPoint/ODP・Word・ODT の
非表示要素も除外する（形式ごとの範囲は `docs/PARSERS.md`）のに、ラベルが Excel 部分しか
示していなかった（`docs/KNOWN_LIMITATIONS.md` に制限として記録されていた項目）。

- `crates/gui/src/app.rs`: ラベルを「非表示シート・スライド・隠し文字を除く」に変更し、
  定数 `EXCLUDE_HIDDEN_LABEL` へ切り出し（`SAVE_CRITERIA_BUTTON` と同じ理由でテストと共有）。
  ホバーで形式ごとの除外範囲（`.xls` 対象外を含む）を表示
- kittest テスト `exclude_hidden_checkbox_is_bound_to_form_field` を追加（ラベル定数で
  ノードが見つかり、クリックで `form.exclude_hidden` が ON になること）
- `docs/userguide.md` の設定表を更新、`docs/KNOWN_LIMITATIONS.md` から該当項目を削除

## 2026-09-14 外部OSS実ファイルによるOOXML準拠状況の検証・pivotCache実装見送りの確定

「実Office/LibreOfficeファイルでの検証が未実施」だった項目のうち、Apache POI test-data /
LibreOffice core qa の実ファイル（`tests/fixtures/external_corpus/`。git管理外・`GIF/`と
同様のローカル配置、出典・ライセンス・取得コマンドは `docs/TESTING.md` 参照）で3項目を
実行・確認した。

- **検証済みに変更**: xlsx テーブル名・pptx セクション名・docx `word/glossary/`。
  `search_xlsx_file`/`search_pptx_file`/`search_docx_file` を実際のファイルに通してヒットを
  確認し、`docs/KNOWN_LIMITATIONS.md`・`docs/PARSERS.md` の該当記述を更新
- 常設の `#[ignore]` スモークテスト `tests/integration/external_corpus.rs` を追加（4件。
  `gif_realworld.rs` と同じ位置づけ）
- **xlsx `pivotCache` 対応は見送りを継続**: 実fixture（`sc_PivotTable_CachedDefinitionAndDataInSync.xlsx`）
  の中身を確認したところ、フィールド名・値ともに由来ワークシートのセルの複製であり、
  対応済みの「ワークシート上のセル検索」と重複ヒットになる可能性が高いと判明。実装せず
  `docs/KNOWN_LIMITATIONS.md` に判断根拠を記録するに留めた

## 2026-09-13 テストスイートの品質レビュー・軽微なクリーンアップ(4件)

ユーザー依頼でテストスイート（統合テスト325件・`src/`インラインテスト約350件・GUIクレート
テスト37件）を精読レビュー。`docs/TESTING.md` に既に定義された「実装式の言い換えをアサーション
にしない」「振る舞いを直接観測する」方針への適合度を確認し、見つかった軽微な指摘を解消した。
重大な欠陥（保証すべき挙動を検証していないテスト等）は見つからなかった。

- `parser_registry.rs`: `odf_extensions_have_correct_category` が既存の `excel_extensions`/
  `word_extensions` と重複していた ods/odt のアサーションを削除し、新規情報だった odp のみに
  絞って `odp_extension_is_powerpoint` に改名
- `app.rs`: `opening_the_skipped_list_never_pushes_the_first_result_row_out` のループ配列から
  `h=420.0`（`min_window().y` と同値）を削除。テスト自身のdocコメントが「最小ウィンドウ
  だけでは足りない（早期 return で一覧が描かれず予約量が小さすぎても露見しない）」と明記して
  いたにもかかわらず配列に残っていた。このケースは `first_result_row_is_rendered_in_the_minimum_window`
  の `open_skipped=true` ケースでより広くカバーされている（`show_advanced` 両値を踏む）
- `odf_integration.rs`: `ods_hidden_sheet_included_by_default` / `odp_hidden_slide_included_by_default`
  のアサーションを `!results.is_empty()` から `assert_eq!(results.len(), 1, ...)` に強化
  （OOXML側の対応テストと検証粒度を統一）
- `app.rs`: テスト内に6箇所直書きされていた `"A1"` セレクタリテラルを `EXCEL_HIT_CELL_LABEL`
  const に、3箇所独立していた `format!("bad{i}.docx")` を `skipped_file_label()` ヘルパーに統合

## 2026-09-13 コード監査指摘の機械的クリーンアップ(3件)

自動コード監査ツール（2026-09-10実施）で見つかった軽微な過剰実装3件を解消。

- `FormState`（`src/session.rs`）のフィールド個別 `#[serde(default)]` を7箇所削除
  (container レベルと重複)。レビューで判明: このうち `max_file_size_mb_str` /
  `search_timeout_str` の2箇所は利用者可視の挙動変化を伴う。旧セッション JSON に
  当該キーが無い場合、欠損時フォールバックが型既定 `""` からコンテナ既定
  `"50"`/`"60"` に変わり、テキストボックスの表示が実効値と一致するようになる
  （検索結果自体は `app_logic.rs` 側のフォールバックで従来通り不変）。詳細:
  `ARCHITECTURE.md` DP-SESSION-6
- `SearchCriteria`（`src/criteria.rs`）のデフォルト値テスト3本を1本に統合
- `OfficeOpener`（`src/office_opener.rs`）の `Default` 経由の重複スモークテストを削除
- 上記挙動変化の回帰防止に `missing_fields_fall_back_to_container_default` テストを追加

## 2026-09-11 ダークモードの進捗バー文字色が読めない不具合を修正 + UI文字色アクセシビリティレビュー

ユーザー報告（ダークモードで検索状況の件数表示が黒文字/黒地でほぼ読めない、バーが進むと
見えるようになる）を受け、`ui-accessibility-reviewer` で `crates/gui` 配下の文字色を
全般レビューし、報告のあった不具合と関連項目を修正した。詳細な原因分析:
`ARCHITECTURE.md` DP-UI-4。

### 修正: 進捗バーの件数表示がダークモードで読めない（CRITICAL）

- ダークモードで検索状況の件数表示が黒文字/黒地でほぼ読めなかった不具合。原因・壊れ方の
  詳細は `ARCHITECTURE.md` DP-UI-4（ここには再掲しない）
- 件数表示をバーから独立したラベルに分離し、単一の背景（パネル色）の上だけに乗せる構成に
  変更（`app.rs::show_progress_panel`）。件数テキスト分の横幅が不要になったため、バー幅は
  300px → 160px（`PROGRESS_BAR_WIDTH`）に縮めた
- 併せて `theme.rs::progress_bar_colors()` を `progress_bar_fill_color()` に整理し、
  `search_button_colors()` の塗り色に統一（副次効果としてライトモードの塗り色とトラックの
  非テキストコントラストも 2.20:1 → 3.31:1 に改善。WCAG 1.4.11 の 3:1 未達だった旧ライト
  塗り色 `rgb(0,180,135)` は、黒文字を乗せる前提の色選定で、この観点のテストが無かった
  ＝テストの穴）
- 回帰テスト: `theme.rs::tests::progress_bar_fill_distinguishable_from_track`（塗り色とトラック色
  の非テキストコントラストのみを保証する。`.text()` を使わないこと自体は
  `app.rs::tests::progress_count_label_has_the_plain_label_role_not_progress_indicator` が、件数テキストの
  アクセシブルロールが `ProgressIndicator` ではなく `Label` であることを固定して保証する
  （egui `progress_bar.rs` は `.text()` 使用時に `WidgetType::ProgressIndicator` を割り当てるため、
  ロールで区別できる）

### 修正: 「処理中: &lt;ファイル&gt;」ラベルのフォントサイズ統一漏れ（MEDIUM）

- `.size(11.0)` の直書きが残っており、`theme.rs` U-1（Small を 11→12.5pt に統一）の対象から
  すり抜けていた。リテラル直書きだと今回と同じ形で再びすり抜けるため、`.size(12.5)` ではなく
  `.text_style(egui::TextStyle::Small)` に修正（`show_summary_bar` の同種ラベルも合わせて統一）
- 回帰テスト: `app.rs::tests::processing_file_label_uses_small_text_style_size`
  （期待値はリテラルではなく実際の `TextStyle::Small` 設定から取得する）

### 見送り: 検索総数未確定時のスピナー弧のコントラスト（MEDIUM）

進捗バーが不確定表示（`.animate(true)`）の間、移動する弧は egui 内部で
`Stroke::new(2.0, visuals.text_color())` で描かれ、`.fill()` 未指定時は既定の
`selection.bg_fill`（ダーク既定 `rgb(0,92,128)`）の上に乗る。ダークではこの組が 2.83:1 で
WCAG 1.4.11 の 3:1 をわずかに下回る。`visuals.text_color()` は `override_text_color` を
最優先で参照する（egui `style.rs`）ため、削除した旧ラベル配線と同じ `ui.scope` パターンで
色を上書きすること自体は技術的に可能。それでも今回は見送った。理由は影響が検索開始直後の
ごく短時間のみであることに加え、`theme.rs` のテストは色の**値**しか固定せず呼び出し側の
配線までは検証しない（`ARCHITECTURE.md`「配色とコントラスト」）ため、実装しても
「配線が外れてもテストは緑のまま」という同じ限界を抱えたままになるため。

## 2026-09-10 egui エコシステムを 0.34 → 0.36 系に更新（0.35 は飛ばし）

ブロッカーだった `egui-notify` が 0.23.0 で `egui ^0.36` に対応したため、egui 系依存を
一括更新した（`egui-notify` / `egui_inbox` / `egui_table` は egui の特定マイナー版に個別
固定されており単独更新不可、詳細: `ARCHITECTURE.md`「外部依存クレート一覧」エコシステム
結合の注意点）。据え置きの経緯は不要になったため `project_egui_035_migration` memory は
削除した。

- `egui` / `eframe` / `egui_extras` / `egui_kittest`: 0.34 → 0.36.2
- `egui-notify`: 0.22 → 0.23.0（ソース無変更、依存 `egui` req のみ更新するバージョンバンプ）
- `egui_inbox`: 0.11 → 0.13.0（doc コメントのみ変更、機能差分なし）
- `egui_table`: 0.8 → 0.10.0。`split_scroll.rs` の `clip_rect_margin` 参照削除は内部変更のみ。
  `Table::id_salt()` の引数型が `impl Hash` → `impl AsIdSalt` に、`TableState::id()` の型が
  `Id` → `IdSalt` に変わる公開 API 変更があるが、本プロジェクトは `.id_salt()` を呼ばず
  既定値を使用しているため対応不要
- **列幅の永続化キーが変わるため、更新後に一度だけ既定の列幅へ戻る**: `IdSalt` は `Id` と
  異なるハッシュシード（egui-0.36.2 `id_salt.rs`）を使うため、`egui_table` が保存していた
  永続化状態（`ARCHITECTURE.md`「永続化される UI 状態に注意」表の「結果テーブルの列幅」）の
  キーが一致しなくなる。ユーザーが手動リサイズした列幅はこの更新1回に限り既定値にリセット
  される（以降は通常通り記憶される）

### コード修正（機械的対応 + 実ビルドで発覚した2件）

- `Panel::show_inside` → `Panel::show`（egui #8192、0.36 で旧名が deprecated、内部実装は
  `show` への単純委譲でありシグネチャ完全一致）: app.rs 4箇所
  （`Panel::top` 2 / `Panel::bottom` 1 / `CentralPanel::default()` 1）
- `egui::ImeEvent::Preedit` がタプルバリアント → 構造体バリアント（`{ text, active_range_chars }`）
  に変更（リリースノート未記載、実ビルドで発覚）。空文字列で IME 解除・非空で IME アクティブという
  契約は変わらないため `text.is_empty()` 判定は従来の `s.is_empty()` と意味論的に等価
  （egui-winit 0.34/0.36 双方のソースで状態遷移が一致することを確認済み）。新規追加の
  `DeleteSurrounding`（カーソル周辺テキストの削除要求。編集自体は egui の `TextEdit` が処理する
  ため、ここではコンポジション状態の追跡上無視してよい）に対応。非推奨化された `Enabled` は
  no-op のまま、`Disabled` は元の `ime_composing = false` を残置（現行 egui-winit はもう発行
  しないが、コストゼロの安全策として維持）
- epaint 0.36 で `FullOutput` を `textures_delta` 未処理のまま drop すると panic するように
  なった（Debug ビルド保護）。`Context::run_ui` を手動駆動する2箇所のテスト
  （`app.rs` の `skipped_panel_tests` 補助関数 / `default_column_widths_fit_their_headers`）で
  戻り値を受け取り `textures_delta.clear()` を追加

### 影響なしを確認済み（一次ソース照合）

`Modifiers` の `RawInput` からの削除（プロジェクトは `..Default::default()` でフィールド
展開しており無関係）、`clip_rect_margin` 削除（未使用）、`impl Into<f32>` 引数削除・
`CharIndex`/`ByteIndex` 型厳密化（該当箇所なし）。MSRV は 0.36 で 1.95 に上がったが本プロジェクトは
既に `rust-version = "1.95"`。`cargo build` / `cargo test --workspace`（350 passed）/ `cargo lint` /
`cargo deny check`（advisories/bans/licenses/sources すべて ok）で確認済み。

## 2026-09-09 `matcher.rs` のミューテーション検査 missed 19件を解消 + 実バグ修正

直前の `.xls` fixture 監査（下記エントリ）で切り出した別タスク。
`cargo mutants -f src/matcher.rs --jobserver-tasks 1` の missed 19件（`normalize_text_with_map`
の半角半濁点分岐、`prepare_pattern`/`compile_regex` の境界値、`highlight_match_from` の
`from_char` ガードと前後コンテキスト境界の算術・比較演算子）を `docs/TESTING.md`
「ミューテーション検査」節の手順で全件解消した。

### 実バグ修正: `highlight_match_from` の末尾0幅マッチ panic（ユーザー入力の正規表現で到達可能）

missed の一部（`from_char == text.chars().count()` の match guard）を殺すテストを
書く過程で、**マッチがテキスト末尾から始まる**場合（`s_char_norm == char_map.len()`）に
`normalized.char_map[s_char_norm]` が範囲外添字アクセスで `index out of bounds` panic
することを発見した。空文字列（`char_map` が空 Vec）はこの特殊ケースにすぎず、
非空テキストでも `$` のような0幅マッチが末尾から始まれば同じ経路を踏む（例:
正規表現 `$` を `"abc"` に当てると再現）。つまり **正規表現モードで `$` 等を入力するだけで
到達するユーザー到達可能な不具合**だった。`catch_unwind` は無いが、既定のタイムアウト設定
（`DEFAULT_SEARCH_TIMEOUT_SECS = 60`）では `searcher.rs::run_with_bounded_timeout` が
panic をファイル単位で `BoundedRun::Disconnected` として捕捉し、「検索スレッドが異常終了
しました」というスキップエラーに変換する。プロセスは落ちず検索は完走するが、
**`$` を含むパターンで検索すると走査した全ファイルがエラー扱いになり実質0件になる**
（タイムアウトを 0 に設定した場合のみ検索スレッドごと落ち、`search_controller.rs` が
`Disconnected` を `Empty` と同一視するため UI が「検索中」のまま固まる）。
`orig_end` と同じ `.get(...).copied().unwrap_or(...)` 形に揃えて修正
（テストファースト: RED で panic を実測 → GREEN で修正。レビューで発生条件の記述不足
（C-2）とフォールバック値自体を弁別するテストの欠落（C-1）を指摘され、両方を追加対応した）。

### テスト追加（`src/matcher.rs` の `#[cfg(test)] mod tests`）

- `normalized_with_map_handakuten_halfwidth`: 半角半濁点（U+FF9F、例 `ﾌﾟ`→`プ`）。
  既存の `normalized_with_map_dakuten_halfwidth` は濁点（U+FF9E）のみで半濁点側が未検証だった
- `build_pattern_boundary_1000_chars_is_ok`: パターン長ちょうど1000文字（既存は1001のみ）
- `build_pattern_large_repetition_within_10mb_size_limit`: `size_limit` の乗算箇所
  （`10 * 1024 * 1024`）が壊れて閾値が縮むと `(?:a{500}){500}` の展開サイズで Err に変わる
  ことを弁別（実際の値は手潰しで実測して選定。DFA サイズを解析で見積もらない）
- `highlight_match_from_out_of_range_from_char_returns_none` /
  `highlight_match_from_exact_end_from_char_returns_some_empty_match`: `from_char` が
  範囲外／ちょうど末尾のガード分岐
- `highlight_match_from_context_end_uses_addition_not_multiplication`: 末尾側コンテキスト
  境界の `+`
- `highlight_match_from_leading_ellipsis_truth_table` /
  `highlight_match_from_trailing_ellipsis_boundary`: 先頭・末尾の `...` 付与条件
  （`||`/`&&`、`>`/`<`/`==`/`>=`/`<=` の境界値）を真理値表で弁別
- `highlight_match_zero_width_match_on_empty_text_does_not_panic`: 上記panicの回帰テスト（空文字列側）
- `highlight_match_from_zero_width_match_at_text_end_with_nonempty_text`: 上記panic修正の
  フォールバック値（`.unwrap_or(orig_chars.len())`）そのものを弁別する回帰テスト。
  空文字列側のテストだけでは `orig_chars.len() == 0` のため `.unwrap_or(0)` に書き換えても
  通り続けてしまう（`cargo-mutants` は `unwrap_or` の引数リテラルを変異させないため
  missed には出ない。手動で書き換えて RED を実測して確認済み）

結果: `cargo mutants -f src/matcher.rs --jobserver-tasks 1` で 72 mutants tested:
**64 caught, 5 unviable, 3 timeouts, missed 0件**（解消前は 45 caught / missed 19件）。
timeouts 3件（`normalize_text_with_map` の `+=`→`*=` 2箇所、`highlight_match_from` の
`from_char == 0` の `==`→`!=`）はテストの追加前から存在する既知の項目で、今回対応不能。

---

## 2026-09-09 テスト監査で発覚した `.xls` fixture 欠落を解消

「テストは信頼を生成しているか」という観点での監査で、`.xls` パーサーの正常系テストが
CI で実質的に何も検証していなかったことが判明したため修正した。

### 症状

`src/excel/xls.rs` の `search_xls_file_finds_cell_text` / `search_xls_file_sheet_name_matched`
は `tests/fixtures/test_sample.xls` を使うが、このファイルは `.gitignore` の
`/tests/fixtures/` 一括除外により**リポジトリ最初のコミットから一度も git 管理下に
無かった**。テスト側には `if !fixture.exists() { return; }` という早期 return があり、
fixture 不在時は「何も検証せず成功」として扱われる。実測（fixture を一時退避して
`cargo test` を実行）で確認: `0 ignored` のまま `3 passed` と表示され、`#[ignore]` の
ような区別が一切出ない。CI (`ci.yml`) はこのリポジトリ状態そのものなので、`.xls` の
セルテキスト検索・シート名検索という中核機能（`docs/PARSERS.md` が謳う対応範囲）は
**CI 開始以来一度も検証されていなかった**。

### 修正

- `test_sample.xls`（5.6KB、`.xls` 用の最小 fixture。中身の文字列は `TestSheet` /
  `target_cell` / `other_value` / `row2_data` / `Arial` のみで機密情報を含まない）を
  `.gitignore` の個別否定パターンで git 管理対象にした
  （`/tests/fixtures/` → `/tests/fixtures/*` + `!/tests/fixtures/test_sample.xls`。
  末尾スラッシュのディレクトリ除外には `!` 否定が効かないため、ワイルドカードへ
  書き換える必要があった）
- `src/excel/xls.rs` の2テストから `fixture.exists()` ガードを削除。fixture が
  常に存在する前提が成立するため、削除後は fixture 不在時にテストが正しく FAILED になる
  ことを実測で確認済み（`I/O error: 指定されたファイルが見つかりません`）
- `docs/TESTING.md`: ディレクトリ構成図と「fixtures ファイルの追加方法」節を実態に合わせて
  修正。統合テスト（`tests/integration/`）は実ファイル fixture を1件も使わず XML直渡し・
  メモリ上ZIP構築で完結している点、`GIF/` の実ファイルスモークテストが `#[ignore]` により
  CI の合格判定に含まれない構造上の事実を明記した
  （旧記述の「`*.xlsx` / `*.docx` ... 統合テスト用・git 管理」は最初のコミットの時点から
  実態と食い違っていた）

### 見送り・別件扱い

- `tests/fixtures/GIF/` の実ファイルスモークテストが CI で走らない件（大容量の外部ファイルの
  ため git 管理外、`--ignored` を CI に足しても失敗するだけ）は今回の対象外。
  `docs/KNOWN_LIMITATIONS.md` への追記も含め別途判断する
- 監査中に `cargo mutants -f src/matcher.rs` を実行したところ `highlight_match_from` /
  `normalize_text_with_map` 等の境界値比較（`>` `<` `==` の変異）で missed 19件を検出した。
  今回のテスト監査の主眼（fixture 欠落）とは独立の指摘のため対応は別タスクに切り出す

---

## 2026-09-09 S-2（ZIP bomb 対策）の強度差を解消

`xl/sharedStrings.xml` だけがヘッダー宣言サイズを偽った ZIP に対して無防備だった問題を
塞いだ（`ARCHITECTURE.md` DP-PARSER-11）。このギャップは 2026-09-08 のダウンサイジング
変更以前から存在しており、あの変更が作ったものではない。

### 修正

- `zip_util.rs`: `read_zip_entry_result()`（`Result<Option<String>, String>`）を新設。
  `read_zip_entry()` はその薄いラッパーになり、S-2 の上限判定は1つの実装だけが持つ
- `excel/xlsx.rs`: `xl/sharedStrings.xml` の `by_name` 直読みを廃止。これで
  `by_name` / `by_index` の直接呼び出しは `src/` 全体から無くなった。
  直読みしていた理由（「不在」なら空で続行・「読み取り失敗」なら中断、という
  使い分けが `Option` ではできない）は `read_zip_entry_result()` が引き取っている
- 上限超過を「黙って切り詰めて成功扱い」から `Err` に変更。切り詰めた結果を正常な
  結果として流すと検索ヒットが静かに漏れるため。副作用として `read_zip_entry()` も
  宣言値を偽ったエントリに対して「切り詰めた `Some`」ではなく `None` を返すように
  なるが、正常な ZIP では到達しない経路なので well-formed なファイルの挙動は不変

### 前提の確定（`zip` 8.6 のソース確認）

`e.size()` の検査だけで足りるか（＝クレート側が展開後サイズをバウンドしているか）を
先に確定させた。バウンドしていない:

- `compression.rs::Decompressor::new()` の deflate 分岐は
  `flate2::bufread::DeflateDecoder::new(reader)` を上限なしで生成する。
  `uncompressed_size` 引数には `allow(unused)` が付いており、deflate だけの
  ビルドではこの値を使わないとクレート自身が宣言している
- `Crc32Reader` もバイト数を数えず、CRC 検証は全量を展開し終えた EOF 後に走る
- `Stored`（無圧縮）エントリだけは `compressed_size` で `take()` されるため増幅が
  効かない。攻撃が成立するのは deflate 経路だが、xlsx は実質すべて deflate

### テスト

- `tests/integration/security.rs` に S-2 セクションを新設（`dev-dependencies` に
  `flate2` を追加。`Cargo.lock` に既存の 1.1.10 を再利用するためビルドコストは不変）。
  `zip::write::ZipWriter` は常に正しいサイズを書くため攻撃を再現できず、
  最小構成の ZIP を手組みして `uncompressed_size` だけを差し替えるビルダーを置いた
  （CRC32 と `compressed_size` は実データどおりにする。後者が嘘だと deflate ストリームが
  途中で切れ、上限チェックではなく別の理由で失敗して検証にならない）
- 2層構成の意図と `#[ignore]` にしなかった根拠（実測 0.98 秒 / 壊れていると 25.2 秒）は
  `docs/TESTING.md` の S-2 の項に記録した

### 攻撃可能性の評価（対処判断の根拠）

ローカル DoS のみ（RCE も情報漏洩も無い）。成立には細工した `.xlsx` を検索対象
フォルダに置く必要があり、深刻度は低い。ただし増幅要因が2つある: S-6（ファイルサイズ
上限）は OS メタデータで判定するため deflate の圧縮率上限 1032:1 を使えば 4MB の
ファイルが 4GB に展開されて素通りし、rayon 並列検索では複数の細工ファイルが同時に
展開される。修正コストが極小である点と併せて、対処する判断をした。

---

## 2026-09-08 重複実装の統合と死んだコードの削除（挙動変更なし）

### 削除（呼び出し元が自身のテストしか無かったもの）

- `office_opener.rs::build_open_args()` と単体テスト3本。`#[allow(dead_code)]` が付いており
  本番の呼び出し元は無く、しかも実際に使われている `OfficeOpener::open_with_args()` とは
  引数設計が食い違っていた（`/x` は Excel 側に付く / `/r` は `read_only` 次第）。
  読む人を誤導するだけの並行実装だったため削除
- `file_format.rs::FileFormat::is_searchable()` と単体テスト2本。同じく本番呼び出し元なし

### 統合（重複していた実装を1箇所へ）

- `zip_util.rs`: `read_doc_props()` を新設し、xlsx / docx / pptx が個別に持っていた
  `docProps/{core,custom,app}.xml` の読み出し（xlsx・pptx は 54 行の完全コピペ）を集約 →
  `ARCHITECTURE.md` DP-PARSER-10
- `zip_util.rs`: `parse_core_props()` と `parse_app_props()` の 45 行が1文字違わず同一だったため
  `parse_labeled_props()`（タグ名→ラベルの対応表を受け取る）へ統合
- `powerpoint/pptx.rs`: slideMaster / slideLayout / notesMaster / handoutMaster を走査する
  42 行 × 4 の同型ブロックを、パス接頭辞とセクション名の表で回す1ループに（173 行 → 40 行）
- `odf/mod.rs`: `search_odf_file()` を新設し、3形式で同一だった入口処理（ZIP オープン →
  content.xml/styles.xml 読み出し → 取り消し線スタイル収集 → パス埋め込み）を集約 →
  `ARCHITECTURE.md` DP-XML-7
- `odf/mod.rs`: `style-name` 属性の取り出しを `style_name()` に集約（3形式・計4箇所）
- `zip_util.rs`: `parse_core_props` / `parse_custom_props` / `parse_app_props` を非公開化。
  `read_doc_props()` を唯一の入口にして、パーサー側が個別パートへ直接手を伸ばす経路を塞いだ
- `ARCHITECTURE.md` の XLSX / DOCX / PPTX フロー図3枚を `read_doc_props()` に統一。
  非公開化した関数名を図が指したままだと DP-PARSER-10 の「唯一の入口」宣言と矛盾するため。
  あわせて、図では末尾に置かれていた docProps が実装では本文より先に処理される点と、
  図から抜けていた `core.xml` を補った（後者2つは本変更以前からのズレ）

### 実測

- `src/` + `crates/gui/src/` で 211 行追加 / 573 行削除（正味 −362 行、15,799 → 15,437）
- 挙動保存リファクタのため新規テストは追加していない。代わりに新設した共通経路ごとに
  ミューテーション（ラベル差し替え・表エントリ削除・条件無効化）を入れて
  既存テストが RED になることを確認済み
- `cargo test --workspace` 全通過（lib 344 / 統合 310 / GUI 34）、`cargo lint` 警告なし

### ドキュメント修正（コード変更なし）

- `ARCHITECTURE.md`「ZIP セキュリティヘルパー（zip_util.rs）」節が、実在しない関数
  `open_zip_entry()` を主語に S-1（パストラバーサル）と S-2（展開サイズ上限）を
  1つの関数の処理として説明していた。実体は `normalize_zip_path()` と `read_zip_entry()`
  という責務の異なる2関数で、`docs/SECURITY.md` の S-1/S-2 は最初から正しい場所を
  指していた（誤っていたのは ARCHITECTURE.md の散文のみ）。`git log -S` で
  `open_zip_entry` が `src/` に存在したことは一度も無いと確認済み
- 同節の「シンボリックリンク → エラー」は実装の裏付けが無いため削除し、代わりに
  「ZIP エントリをファイルシステムへ展開する処理が無いので検査経路自体が存在しない」
  という理由を明記した（黙って消すと後から「穴を塞ぐ」修正を誘発するため）
- `ARCHITECTURE.md` XLSX フロー図にも同じ `open_zip_entry` の誤記があったため是正。
  あわせて「各パートは `read_zip_entry` 経由」という全称記述に例外を明記した ──
  `xl/sharedStrings.xml` だけは `by_name` で直接開いて S-2 を自前チェックし、
  読み取り失敗時に `None`（スキップ）ではなく `Err`（検索中断）を返す。
  共有文字列が欠けると検索ヒットが静かに漏れるためで、全称のまま放置すると
  将来この自前チェックが「冗長」として削られうる。あわせて、この自前チェックには
  `read_zip_entry` の `take(MAX_ENTRY_BYTES)` による二重防御が無い（`e.size()` の
  検査だけ）ことも明記した ── S-2 の強度差は本変更以前から存在する
- `docs/TESTING.md` の S-8 の記述が、本変更で削除した `build_open_args` を
  テスト対象として挙げていたので `normalize_registry_path` に差し替え
- `docs/SECURITY.md` の S-5 行が `xlsx.rs` / `xl/` のみを挙げていたが、同じガードは
  `docx.rs`（`word/`）・`pptx.rs`（`ppt/`）にも実在するため3形式に是正。
  制約のレジストリは SECURITY.md が正典であり、ARCHITECTURE.md 側だけ広げると乖離する

`docs/KNOWN_LIMITATIONS.md` には追記しない（利用者から見た挙動の差が無く、
「なぜ・回避策」を書く対象にならないため）。

### 見送り

- `crates/gui/src/app.rs`（2,325 行）: egui の UI 構築は線形なのが正常で、`show_*` の
  共通化は可読性を下げる。最小ウィンドウのレイアウト回帰テストも繊細なため触らない
- `excel/xlsx_xml.rs`（2,064 行）: ハンドラごとにコンストラクタ引数も戻り値型も異なり、
  ジェネリックで束ねると 30 行の削減と引き換えに読みにくくなる

---

## 2026-09-07 設計判断に DP-ID を導入し ARCHITECTURE.md を参照可能な粒度へ再編

### 構造変更: 「注意事項・設計判断」の項目化

- 単一見出しの下に 34 項目・32.3KB あったセクションを 8 サブシステム（`SESSION` / `PARSER` /
  `ASYNC` / `PDF` / `XML` / `XLSX` / `SORT` / `UI`）へ再編し `###` 見出しを付与
- 各項目に `DP-<サブシステム>-<連番>` を採番して `####` 見出しにした。**この変更で採番を確定する**
  （以降 ID は再利用しない。項目を削除しても欠番のまま残す）
- 他所から独立に引用されうる規則が同居していた項目を分割し 34 → 44 項目に
  - `DP-SORT-1`〜`4`: タイブレーク連鎖 / `ResultColumn` enum / 連鎖の向き / `natural_key`
  - `DP-SORT-7`〜`9`: 第2段の不変条件 / 再計算タイミング / 純粋関数の置き場
  - `DP-XLSX-1`〜`3`: `CellContext` / `on_empty` の非対称 / inlineStr の粒度
  - `DP-XLSX-6`: コメントへのふりがな除外の非適用、`DP-XML-6`: `on_general_ref` の既定実装
- 分量の多い項目に `**結論**` / `**壊れ方**` / `**トレードオフ**` / `**回帰テスト**` /
  `**関連**` の要約行を追加
- 他ドキュメントからの参照 17 箇所を「注意事項・設計判断」から DP-ID へ付け替え
  （`ARCHITECTURE.md` 内部 6 / `docs/KNOWN_LIMITATIONS.md` 3 / `docs/PERFORMANCE.md` 3 /
  `docs/PARSERS.md` 2 ほか）。本ファイルの既存 13 箇所は履歴のため変更しない
- 採番規約の正典を `ARCHITECTURE.md`「注意事項・設計判断」冒頭に置いた

理由: 18 本の参照がすべて 32.3KB の同一セクションを指しており、参照が対象を絞れていなかった。
本文の記述内容は変更していない（構造の付け替えのみ）。

---

## 2026-08-29 ODF の実体参照欠落を修正、表示順キャッシュを純粋関数化、列を enum 化

保守性調査（ビルド時間・コード品質）で見つかった項目への対応。

### 1. `.odt` / `.ods` / `.odp` で `&` を含む語が検索にヒットしない不具合を修正

**症状**: `.odt` の本文 `<text:p>R&amp;D Division</text:p>` が `RD Division` として
抽出され、「R&D」で検索してもヒットしない。エラーにならず静かに落ちる。

**原因**: `quick-xml` は実体参照を `Event::Text` ではなく `Event::GeneralRef` として
独立に配る。`XmlParseHandler::on_general_ref` の既定実装が **no-op** だったため、
オーバーライドし忘れたハンドラーではテキストが丸ごと欠落していた。
オーバーライド状況は xlsx 10 / docx 5 / pptx 3 に対し **ODF は 0 件**で、
ODF のテストに `&amp;` を含むフィクスチャも 1 件も無かった。

**修正**: 既定実装を安全側（`on_text` へ委譲）に変更した。属性しか読まないハンドラーは
`on_text` 自体が no-op なので影響しない。これに伴い、`on_text` と完全に同一だった
18 箇所のオーバーライド（xlsx 10 / docx 5 / pptx 3）を削除した。

**スコープ**: この修正が効くのは `run_xml_loop` を経由する経路のみ。
`zip_util.rs` の `parse_core_props` / `parse_custom_props` / `parse_app_props` は
独自ループで `Event::GeneralRef` を無視するため、OOXML の docProps
（`<dc:title>R&amp;D</dc:title>` 等）は依然として `&` が落ちる。**既存の欠陥であり
今回の差分が作ったものではない**。ODF は `meta.xml` を読まない（`content.xml` /
`styles.xml` のみ）ので ODF 側への影響はない。

**テスト**: `.odt` / `.ods` / `.odp` に 1 件ずつ RED を作ってから修正。さらに、
オーバーライドを削除した OOXML 側の主要動線（xlsx のセル値・docx の段落）に
実体参照のテストが 1 件も無かったため 2 件追加した。既定を no-op に戻すと
これら 5 件と既存の 3 件（`entity_ref_concatenated` /
`parse_conditional_formats_*`）が落ちることを確認済み。

### 2. dev プロファイルのデバッグ情報を削減

`[profile.dev] debug = "line-tables-only"` + `[profile.dev.package."*"] debug = false`。

| 指標 | 変更前 | 変更後 |
|------|-------|-------|
| `target/` サイズ | 4.6 GB | **2.1 GB** |
| コールドビルド（`cargo test --no-run`） | 118.8 秒 | **89.5 秒** |
| ウォーム（パーサー 1 ファイル touch） | 6.5 秒 | 4.4 秒 |

時間は測定ばらつきが大きく（同一構成で 118.8 秒と 181.5 秒を観測）、対照が 53% 遅かった
バッチは破棄した。**サイズの方が再現性のある指標**で、時間は「少なくとも −25%」と読む。
`debug = 0` 一律の方がわずかに速い可能性はあるが、パニック時に自分のコードの行番号を
失う代償に見合わないため line-tables-only を採る。2026-08-28 に記録したリンク時の
コミット逼迫にも効く方向の変更。

### 3. 表示順キャッシュの再計算を `app_logic.rs` の純粋関数へ切り出し

`show_results_table()` の中にあった 70 行（並べ替え・絞り込み・ドリルダウン対象の
重複排除）を `compute_sorted_order` / `filter_sorted_order` / `drilldown_files` として
core 側に移した。あわせて:

- **キャッシュキーを型で守るようにした**: `FilterOrderKey` が `SortOrderKey` を入れ子に
  持つことで、「第2段キーは第1段キーの上位集合」という不変条件がコメントではなく
  構造で保たれる
- **描画順への暗黙依存を解消**: 再計算を `AppState::refresh_view_order()` に集約し、
  `draw_app` が描画前に 1 回だけ呼ぶ。以前は「保存 (N 件)」ボタン（入力パネル・
  `CentralPanel` より先に描画）などが「今フレームで結果テーブルが描画された」ことに
  暗黙依存していた
- **統合テストの手書きコピーを廃止**: `tests/integration/app_logic.rs` の `sort_indices` は
  本番のパイプラインを再現したコピーで、`cached_sort_key` 等に触れるテストは
  リポジトリ全体でゼロ件だった。本番関数を呼ぶ薄いラッパーに置き換えた結果、
  `compute_sorted_order` の `ascending` を潰すミューテーションが
  `filtering_a_sorted_list_equals_sorting_the_filtered_list` に殺されるようになった
  （以前は緑のまま通っていた）

### 4. 結果テーブルの列を `ResultColumn` enum に

`RESULT_COLUMNS` / ソート可否判定 / セル描画の `match` / `sort_key` / `TIEBREAK_COLS`
という 2 クレート 4 箇所に散っていた素の `usize` を 1 つの enum に統合した。
特に `TIEBREAK_COLS: [usize; 5] = [0, 1, 3, 5, 4]` は、列を 1 つ挿入すると
**サイレントに別の列を除外**する形だった。ガードとして
`tiebreak_chain_accounts_for_every_column`（全列が連鎖か除外理由のどちらかで説明される）、
`tiebreak_chain_order_is_fixed`（連鎖の**並び**が旧 `[0, 1, 3, 5, 4]` と等価）、
`result_columns_match_enum_order`（表示定義と enum の並びが一致）を追加し、
いずれもミューテーションで落ちることを確認済み。網羅性のテストだけでは
`Location` と `Kind` の入れ替えを検出できなかったため、並びのテストを別に立てている
（コミット前レビューの指摘）。

### 5. OOXML 共通ヘルパーを `xml_util.rs` へ移動

`collect_tag_texts` / `extract_chart_texts` / `extract_diagram_texts` が
`excel/xlsx_xml.rs` にあり、`word/docx.rs` と `powerpoint/pptx.rs` がそこから `use`
していた。ARCHITECTURE.md の依存グラフに無い `word/ → excel/` と
`powerpoint/ → excel/` の辺が実装側にだけ存在していたことになる。
PowerPoint 専用の `extract_pptx_comment_texts`（xlsx からの参照はゼロ）は
`powerpoint/pptx.rs` へ移した。移動後、`src/word/` と `src/powerpoint/` から
`crate::excel::` への参照はゼロ件。

### 検証

`cargo test` 693 件通過、`cargo lint`（`-D warnings`）通過、`cargo fmt --check` 差分なし、
`cargo build --release` 通過。
`#[test]` の総数は 685 → 702（新規 18 件、削除 1 件）。削除したのは
`sort_key_large_col_returns_empty`（範囲外の列インデックスが空文字を返すことの確認）で、
`ResultColumn` への移行により範囲外の列が型として表現できなくなったため。

---

## 2026-08-28 ミューテーション検査で名指しされたテストの不足を解消

### 背景

同日の「ミューテーション検査が実用域に入ったのでドキュメントを更新」で記録した
missed 26 件（`src/xml_util.rs` 22 件・`src/zip_util.rs` 4 件）への対応。
実装は変更せず、テストのみを追加した。

### なぜ missed だったのか

**共通の構造**: 「条件を満たさないときに状態を書き換えない」側のガードは、
文書レベルのドライバでは踏めない。`<w:r>` / `<a:r>` の開始が `run_strike` /
`run_vanish` をリセットするため、ガードを `true` に潰して誤って立ったフラグが、
次のテキストに届く前に消えてしまう。既存テストはすべて文書ドライバ経由だった。

個別の原因:

- `WmlRunState` の `exclude_hidden`（`<w:vanish>`）分岐が **lib テストから一度も
  true にされていなかった**。テストヘルパー `run_wml_para` が `skip_strikethrough`
  だけを引数に取り、`RunFilter` の残り半分を `Default` で埋めていたため。
  `tests/integration/` 側には `exclude_hidden` のテストがあるが、
  `.cargo/mutants.toml` の `additional_cargo_test_args = ["--lib"]` により
  ミューテーション判定には参加しない
- `DmlRunState` には `WmlRunState` にあたるドライバテストが 1 件も無かった
  （`dml_is_strike` 単体のテストのみ）
- `parse_core_props`: 既存テストが `props.len() == 5` と先頭 3 要素しか検証しておらず、
  `keywords` / `description` のラベルが空文字になっても件数が変わらなかった
- `parse_custom_props`: `</property>` 判定を `!=` に潰すと、値の確定が最初の内側要素の
  End（`</vt:lpwstr>`）で起きる。既存フィクスチャは property が子要素を 1 つしか
  持たないため出力が完全に一致していた
- `parse_rels`: `Relationship` 判定を `true` に潰しても、ルート要素 `<Relationships>` は
  `Id` 属性を持たないため結果に現れなかった

### 変更内容

- `src/xml_util.rs`
  - テストヘルパー `run_wml_para` の引数を `skip_strikethrough: bool` から
    `RunFilter` に変更（片方のフラグだけ露出させると、もう片方の分岐が
    lib テストから一度も踏まれない）。`skip_strike()` / `exclude_hidden()` を併設
  - `<w:vanish>` の除外を検証するドライバテストを追加
  - run 状態機械のガード条件を直接検証するテストを 7 件追加（`mod tests` は
    `xml_util` の子モジュールなので非公開フィールドを参照できる）
  - `DmlRunState` 用のドライバ `run_dml_para` と、基本テキスト・取り消し線除外・
    `<a:fld>`（スライド番号フィールド）の 3 テスト、コンテナ外イベントの 2 テストを追加
- `src/zip_util.rs`
  - `parse_core_props_all_fields` に `keywords` / `description` のアサーションを追加
  - `parse_custom_props_value_committed_at_property_end` を追加（`vt:vector` で
    子要素が 2 つある property を使い、値の確定が `</property>` であることを固定）
  - `parse_rels_ignores_non_relationship_elements` を追加

### 結果（cargo-mutants 再実行）

| 対象 | 対応前 missed | 対応後 missed |
|------|--------------|--------------|
| `src/xml_util.rs` | 22 | **2**（いずれも等価ミューテーション） |
| `src/zip_util.rs` | 4 | **0** |

26 件中 24 件が caught に変わった（missed の同一性は候補の識別子で突き合わせて確認）。

**2 つの列は走査スコープが異なる。** 対応前は `--in-diff /tmp/d.diff -f <file>`
（`src/xml_util.rs` 50 候補 / `src/zip_util.rs` 43 候補）。テストを追加すると
`--in-diff` が「diff の内容とソースが一致しない」で止まるため、対応後は
`-f src/xml_util.rs -F 'RunState'`（37 候補）と
`-f src/zip_util.rs -F 'parse_core_props|parse_custom_props|parse_rels'`（41 候補）で
対象関数を直接指定した。どちらのスコープも対応前 missed 26 件を全て含む。

### 残した 2 件（等価ミューテーション・対応不能）

- `src/xml_util.rs:134:20` `replace match guard self.in_r with true in WmlRunState::on_end`
- `src/xml_util.rs:190:20` `replace match guard self.in_r with true in DmlRunState::on_end`

どちらも `"r" if self.in_r => { self.in_r = false; None }` のガードを `true` にするもの。
ガードが偽になるのは `in_r` がすでに `false` のときだけで、そのときアームが行う
`self.in_r = false` は no-op であり、アームもフォールスルー `_` も等しく `None` を返す。
**観測可能な差が存在しないため、これを殺すテストは書けない。**
テストの不足ではなく cargo-mutants 側の限界。

### 副産物: 実装の気になる点（今回は変更せず）

`DmlRunState::run_strike` をリセットするのは `"r" if in_container` アームだけなので、
取り消し線付き run の直後に同じ段落内で `<a:fld>` が来ると、フィールドのテキストにも
取り消し線判定が引き継がれる。今回追加した `dml_fld_rpr_is_not_run_formatting` は
先行 run を取り消し線なしにしてこの経路を避けている。実ファイルでの影響は未確認。

### 補足: timeout 3 件について

`-F parse_*` で絞ると `Ok(Event::Eof) | Err(_)` アームの削除が 3 件現れ、いずれも
timeout になる（パースループが終端しなくなるため）。missed ではないので対応不要。
`--in-diff` を付けていた対応前の実行では候補に入っていなかった。

---

## 2026-08-28 ミューテーション検査が実用域に入ったのでドキュメントを更新

### 背景

2026-08-27 に cargo-mutants を導入した時点では、フル実行が遅く（1 候補あたり約 62 秒 +
ベースラインビルド 284 秒）、かつ並列ビルドが失敗するため `--jobserver-tasks 1` が
必須だった。そのため用途を「候補の列挙のみ」に限定し、実際に潰すのは手動としていた。

その後のワークスペース分割と統合テストの 1 バイナリ化により
前提が変わったため、実測し直して記述を全面的に改めた。

### 何が変わったか（2026-08-28 実測）

| | 導入時（2026-08-27） | 現在 |
|---|---|---|
| ベースラインビルド | 284 秒 | 約 90 秒 |
| 1 候補あたり | 約 62 秒 | **約 7〜8 秒** |
| `--jobserver-tasks 1` | 2026-08-27 の対照実験では、指定しないと既定の並列でビルドが失敗した | **指定なしで完走**（3 候補・43 候補の 2 回で確認） |
| 候補の二重計上 | 1258 件中 629 件が重複 | **重複なし**（629 件） |

`--jobserver-tasks 1` なしで完走することは 2 回の実測で確認した。並列ビルド失敗の
**機構は 2026-08-27 時点から未特定のままだが、構成変更で発生条件が消えたと見られる**
（未検証）。なお 2026-08-27 の記録では「再実行すると通る」ことも観測しており、
ゼロからのビルドだけが失敗する性質だったと読める。今回のベースラインビルド 2 回は
まさにその条件を通っている。

1 候補あたりのコストが 1/8 になったのは、ワークスペース分割（GUI クレートの分離）と
統合テストの 1 バイナリ化の**両方が効いている**（寄与の切り分けはしていない）。
ゼロからのベースラインビルドが 87〜104 秒に収まっていることが、eframe/egui が
ビルド対象に入っていない根拠になる。

**当時「フル実行は日常の推奨ではない」と結論した根拠は、ミューテーション検査という
手法の性質ではなく、クレート構成が粗かったことだった。** 現在は 1 ファイル分なら
数分で終わるため、変更したファイルを 1 つずつ回すのが基本になる。

### 変更内容

- `docs/TESTING.md`「ミューテーション検査」節を全面改訂。コスト表を実測値に更新し、
  「基本方針（列挙は自動・実行は手動）」「例外: フル実行」「落とし穴: 新規ビルドを
  並列で走らせると失敗する」の 3 節を削除した（現状に当てはまらないため。ただし
  `jobserver_tasks` が設定ファイルに書けない件だけは、構成に依存しない事実であり
  E0463 再発時の復旧経路になるため補足として残した）。
  手動ミューテーションは「どのテストが捕まえたかを知りたいとき」の手段として残す
- `.cargo/mutants.toml` のコメントを更新。`--jobserver-tasks 1` を必須とする記述を削除

### 判明したテストの不足（対応済み）

実行して見つかった missed を記録しておく。対応は上記
「ミューテーション検査で名指しされたテストの不足を解消」で完了（26 件中 24 件が
caught に変化。残り 2 件は等価ミューテーションで対応不能）。

- `src/zip_util.rs`（43 候補中 4 missed）: `parse_core_props` の対象 5 フィールドのうち
  `keywords` / `description` を検証するテストが無い（`title` / `subject` / `creator`
  は caught）。ほかに `parse_custom_props` の属性名比較、`parse_rels` の
  `Relationship` 判定
- `src/xml_util.rs`（50 候補中 22 missed）: `DmlRunState` の `on_start` / `on_end` に集中。
  `in_container` / `in_r` のガードと `on_end` の戻り値が守られていない

---

## 2026-08-28 統合テスト 18 本を 1 バイナリへ統合（ビルド時間・メモリ枯渇の解消）

### 背景

`cargo test` が異常に遅く、しばしば `memory allocation of N bytes failed` /
`link.exe error 1102` で落ちていた。落ちると `target/` に切り詰められた rmeta が残り、
以降のビルドが `only metadata stub found for rlib dependency test` で連鎖失敗する。
加えてビルド中に C ドライブのディスクアクティブ時間が異常に上がる現象があった。

### 原因（1.5 秒間隔のリソースサンプリングで特定）

`.cargo/config.toml` の `-C target-feature=+crt-static` により、テストバイナリは
1 本あたり約 20 MB の静的リンクになる。`tests/*.rs` が 18 ファイルあったため、
cargo が `link.exe`（プロセス名の表示は `Microsoft® Incremental Linker`）を
ファイル数だけ並列起動していた。実測:

| 時刻 | link.exe | link 合計 | コミット使用 / 上限 | 空き物理 | C: ディスク |
|------|---------|----------|------------------|---------|-----------|
| ビルド前 | 0 | 0 | 37,549 / 49,133 MB (76.4%) | 19,056 MB | 1% |
| +8 秒 | 15 | 16,654 MB | 55,289 / 57,516 MB (96.1%) | 1,351 MB | 38% |
| **+11 秒** | 15 | **19,374 MB** | **58,547 / 58,552 MB (100.0%)** | **251 MB** | **613%** |
| +13 秒 | **16** | **20,152 MB** | 57,715 / 59,516 MB (97%) | 870 MB | 347% |

**コミット上限が 49,133 → 59,516 MB へ自分で伸びている**。Windows がビルド中に
ページファイルを約 10 GB 緊急拡張していた。C ドライブの異常なディスク負荷の正体は
これで、ビルド成果物の書き込みではなくページファイルの拡張とページアウトだった。
拡張が間に合えば完走し、間に合わなければ OOM する — つまり OOM は運の問題だった。

さらにリンク直後の新品バイナリ（合計 222 MB）は初回実行時にウイルス対策の
スキャン対象になり、コールドで 36.8 秒（同じバイナリの 2 回目は 3.4 秒）かかっていた。

いずれもバイナリ本数に比例するため、束ねることが唯一の構造的な対処になる。

### 変更内容

- `tests/*.rs` 18 本を `tests/integration/` へ移動し、`tests/integration/main.rs` が
  `mod` で束ねる構成にした。cargo は `tests/<dir>/main.rs` をディレクトリ全体で
  1 バイナリとして扱い、配下の他の `.rs` を独立ターゲットとして検出しない
- 束ねる理由・実測値は `tests/integration/main.rs` 冒頭コメントを正典とする
- 個別実行の書き方が変わった:
  - `cargo test --test docx_parser` → `cargo test --test integration docx_parser::`
  - `cargo test --test gif_realworld -- --ignored` →
    `cargo test --test integration -- --ignored gif_realworld::`

### 効果（同一条件・同一セッションでの実測）

| 指標 | 統合前（18 本） | 5 本統合（14 本） | **全統合（1 本）** |
|------|---------------|-----------------|------------------|
| パーサー touch → `cargo test` | 38 秒 | 30 秒 | **11〜12 秒** |
| link.exe 最大同時数 | 16 | 16 | **2** |
| link.exe 合計コミット | 20,152 MB | 16,281 MB | **2,716 MB** |
| システムコミット ピーク | 100.0% | 97.9% | **81%** |
| 空き物理メモリ 最小 | 251 MB | 2,855 MB | **15,933 MB** |
| C: ディスクアクティブ 最大 | 613% | 56% | **15%** |
| テストバイナリ | 20 本 / 約 290 MB | — | **3 本 / 95 MB** |
| **テスト件数** | **660** | **660** | **660**（変化なし。別途ガード 1 件を追加し 661） |

アイドル時のコミットが 76.1% なので、統合後にこのビルドが要求する追加メモリは
全体の 5% 弱。**OOM は運の問題ではなく構造的に起こらなくなった**。
ページファイルの緊急拡張も発生しない。

### 落とし穴とその防御

`tests/integration/` にファイルを追加したら `main.rs` に `mod` を 1 行足すこと。
忘れるとそのファイルはコンパイルされず、**エラーにもならず黙って無視される**。
テスト総数の一致では「1 ファイルまるごと落ちて偶然同数」を排除できない。

そのため `main.rs` にガードテスト
`すべてのテストファイルがmod宣言されている` を 1 件追加した（総数 660 → 661）。
ディレクトリの `.rs` 一覧と `main.rs` 自身の `mod` 宣言を突き合わせるので、
**この検査自体に保守は要らない**。`mod` を 1 行削って RED になること、
そのとき同時に `310 filtered out` が `305 filtered out` に減る
（＝テストが黙って消えていた）ことを実測で確認済み。

なお `.cargo/config.toml` の `lint` エイリアスを
`clippy --all-targets -- -D warnings` に変更した。既定の `clippy` は
**テストターゲットを対象にしない**ため、統合テストのコードが lint されていなかった。

---

## 2026-08-28 ワークスペース分割（パーサー層 / GUI 層）

### 背景

パーサーを 1 ファイル変更するだけで egui/eframe をリンクする bin ターゲットの
ビルドが走っていた。加えて `src/main.rs` が `src/lib.rs` と同じ 18 モジュールを
`mod` で再宣言していたため、同じ 15,000 行が lib 用と bin 用で 2 回コンパイルされ、
core の 319 テストが bin ターゲットでも重複実行されていた。

### 変更内容

- ワークスペース化。ルートパッケージ `office_grep` を lib 専用のパーサー層とし、
  UI を `crates/gui/`（`office_grep_gui`）へ分離した
  - `src/{main,app,theme,widgets}.rs` → `crates/gui/src/` へ移動
  - bin 名は `office_grep` のまま（`release.yml` が `target/release/office_grep.exe`
    を固定パスで参照しているため）
  - `tests/` 18 本・`tests/fixtures/`・`assets/` は移動していない
- `[workspace.dependencies]` に全依存のバージョンを集約
- `default-members = [".", "crates/gui"]` を明示。ルートが `[workspace]` と
  `[package]` を両方持つ場合、既定ではルートパッケージのみが対象になり、
  `cargo test` / `cargo build` / `cargo clippy` が gui を素通りする
- `exclude = [".worktrees"]` を追加。`.worktrees/` 配下に git worktree を作ると
  cargo が親を遡ってこのワークスペースを見つけ、
  `current package believes it's in a workspace when it's not` で落ちる
  （計測用の worktree を作って実際に踏んだ）
- `SearchController::set_searching_for_test` を `#[cfg(test)]` から
  `#[doc(hidden)] pub` へ。`#[cfg(test)]` はクレート単位で評価されるため、
  別クレートになった gui の UI テストから見えなくなったため
- `.cargo/mutants.toml` の `exclude_globs` を新パスへ、
  `.cargo/config.toml` の `coverage` エイリアスに `--workspace` を追加
- **監査ツールのスコープ修正**（どちらも exit 0 で成功しながらスコープだけ縮む silent failure）
  - `.github/workflows/ci.yml` の cargo-deny-action に
    `arguments: --all-features --workspace` を指定。`--workspace` は
    「マニフェストが仮想マニフェストのとき」のみ自動適用されるため、
    `[workspace]` と `[package]` を併せ持つ本ルートでは明示が必要
  - `.github/workflows/release.yml` の `cargo about generate` に `--workspace` を追加。
    付けないと配布 exe がリンクしている egui / eframe / winit / glow / rfd の
    帰属表示が license.html から丸ごと落ちる
  - `about.toml` に `private = { ignore = true }` を追加。分割前は `office_grep` が
    ルートパッケージで走査対象外だったが、分割後は gui のパス依存になり、
    cargo-about がリポジトリ全体を走査して
    `assertion failed: self.is_char_boundary(idx)` で panic するため。
    収録クレート数は分割前 391 件 → 分割後 390 件（差は未公開の `office_grep` 自身のみ）

### 効果の実測（統合テスト統合の前に測定した第一報）

| 計測 | 分割前 | 分割後 |
|------|--------|--------|
| コンパイルフェーズ（`Finished ... in`） | 20.33 秒 | 15.96 / 19.51 秒（`-p office_grep`） |
| `cargo test` 全体（wall clock） | 48 秒（有効サンプル 1 本） | 47 / 47 秒 |
| `cargo test -p office_grep`（wall clock） | — | 40 / 51 秒 |
| 実行テスト数 | 979 | 660 |
| core の依存クレート数（dev 込み） | 446 | 179 |

この依存クレート数の縮小は**そのまま監査スコープの縮小の機構でもある**。
cargo-deny / cargo-about はワークスペースルートが実パッケージの場合
「アクティブパッケージ = core」だけを見るため、明示的に `--workspace` を渡さないと
GUI 側の約 267 クレートが監査と帰属表示から exit 0 のまま抜け落ちる（下記の対処を実施済み）。

この時点では**削減はコンパイルフェーズの 2〜3 秒にとどまり、wall clock の差は
測定ノイズ（同一コマンドで 40 秒と 51 秒）に埋もれていた**。bin ターゲットの
重複コンパイルと eframe のリンクが、統合テスト 18 本のリンクと**並行に**走って
いてクリティカルパスに乗っていなかったためである。

### 再評価（統合テスト統合後）— 分割は 35% の短縮として現れた

上記の結論は**統合テスト 18 本がボトルネックだった状態での測定**であり、
その後の統合（このファイルの次のエントリ）でボトルネックが消えたことで、
それまで並列実行の陰に隠れていた bin ターゲットの重複が**露出して支配項になった**。
統合済みの状態で分割の有無だけを比較した実測:

| 構成（どちらも統合テスト統合済み） | `cargo test` | 実行テスト数 |
|--------------------------------|-------------|-------------|
| 分割なし | 16〜18 秒 | 979 |
| **分割あり** | **11 秒** | **660** |
| （参考）分割あり `-p office_grep` | 9 秒 | 629 |

**5〜7 秒 / 約 35% の短縮。** 分割しないと `src/main.rs` が全モジュールを `mod` で
再宣言するため、bin ターゲットが 15,000 行を再コンパイルし core の 319 テストを
二重実行する。これが 979 と 660 の差にそのまま出ている。

**教訓**: ボトルネックが複数あるとき、支配項の陰にある改善は「効果なし」に見える。
最初の測定で分割を「効果なし」と結論づけたのは、測定自体は正しかったが
**その時点のボトルネックが別にあった**ためだった。

構造面で得られたもの:

- `cargo tree -p office_grep -e all` に egui / eframe / egui_kittest が 0 件。
  境界が manifest で強制され、grep での確認が不要になった
- core の 319 テストの重複実行が消えた（979 → 660）

### 計測環境の制約

18 本のテストバイナリを並列リンクするとコミット可能メモリ（上限 49 GB /
空き約 13 GB）が枯渇し `memory allocation of N bytes failed` で落ちる。
一度 OOM すると `target/` に切り詰められた rmeta が残り、以降のビルドが
`only metadata stub found for rlib dependency test` で連鎖失敗する。
計測 6 本中 3 本がこれで失われた。

---

## 2026-08-27 ミューテーション検査に cargo-mutants を導入（候補列挙用）

### 背景

quick-xml 0.42 移行で手動ミューテーション検査を行った際、手で選んだ 2 箇所が
一括置換したタグ名比較を 1 つも含んでいなかった。人間の選定は「危ないと思った箇所」に
偏り、その偏りは自分では見えない。`cargo-mutants` は導入済みだったが未使用だった。

### 変更内容

- `.cargo/mutants.toml` を追加。bin 専用モジュール（`src/app.rs` / `src/theme.rs` /
  `src/widgets.rs`）と COM スタブを除外する。bin 専用モジュールは `src/lib.rs` ではなく
  `src/main.rs` が宣言しており `cargo test --lib` の対象外なので、残すとテストの質と
  無関係に必ず MISSED になる。`src/app.rs` はさらに、それだけで候補が 177 件出て
  一覧が使い物にならなくなる
- `docs/TESTING.md` に「ミューテーション検査」節を追加
- `.gitignore` に `mutants.out/` を追加

### 用途を「候補の列挙」に限定した理由（実測）

| 手段 | 1 候補あたり | 初期コスト | `zip_util.rs` の 86 候補 | コミット差分全体 |
|------|-------------|-----------|------------------------|-----------------|
| `cargo mutants --list` | — | — | — | 1 秒（ビルドしない） |
| 手で潰す | 6 秒 | なし | — | — |
| `cargo mutants` フル実行 | 約 62 秒 | ベースライン 284 秒 | 約 95 分 | 約 22 時間 |

候補数は `-f` で絞らないと一気に増える。本移行のコミット差分全体では 1258 件
（うち相異なるのは 629 件。`src/lib.rs` と `src/main.rs` が同じモジュール群を宣言する
都合で lib / bin 分が二重に数えられる）。相異なる 1 件あたりの実コストは約 124 秒
＝手動の約 20 倍になる。

フル実行は遅いうえ caught / missed しか報告しないため「どのテストが捕まえたか」が
分からない。一方 `--list` は 1 秒で人間が思いつかない候補
（`delete match arm "Company"` 等）を並べる。したがって
**列挙は自動・実行は手動**という分担にした。フル実行の手順も残すが日常の推奨ではない。

### 判明した環境上の問題: 新規ビルドを並列で走らせると失敗する

`cargo-mutants` は一時領域でゼロからビルドするが、その状態で並列ビルドすると
`E0463 can't find crate for office_grep` や
`crate X required to be available in rlib format` で落ちる。対象クレート名は毎回変わる。
ビルド後に調べると `.rlib` は正常で、再実行すると通る。

対照実験: 依存 10 クレートを `cargo clean -p` で消し（76 ファイル・1.8 GB）、同一条件で
`cargo test --no-run` を実行 → `-j 1` は成功（165 秒）、既定の並列は失敗（52 秒）。

**確認できたのは「並列度を下げると再現しない」ことだけで、機構は未特定。**
pipelined compilation における `.rmeta` 先行と `.rlib` 要求のずれ、あるいはウイルス対策
ソフト等による新規書き込みファイルの一時的なロックが候補だが、いずれも未検証。

したがってフル実行時は `--jobserver-tasks 1` が必須。設定ファイルには書けない
（`jobserver_tasks` は未対応キーで、書くと `unknown field` でコマンド全体がエラー終了する）
ため、コマンドラインで毎回渡す。

切り分けの結果、以下はいずれも原因ではなかった: ディスク容量（`C:` 空き 18.7 GB →
`D:` 空き 358 GB でも同じ）、メモリ（失敗時のコミット空き 12 GB）、`.rlib` の破損、
cargo-mutants 固有の問題（素の `cargo test --no-run` をクリーンなクローンで実行しても
同じように失敗する）。通常の開発では `target/` が既にあるため踏まない。

---

## 2026-08-27 quick-xml を 0.42 へ更新（`&[u8]` → `&str` API 移行）

### 背景

quick-xml 0.42.0 は API 全体を `&[u8]`/`Vec<u8>` から `&str`/`String` へ移行する破壊的更新。
`cargo update --dry-run` には現れない（0.x のマイナー番号上げは semver 非互換）。
セキュリティ上の緊急性はなかったが、変更が全面的で先送りするほど追従コストが増えるため実施した。

### 変更内容

- `Cargo.toml` の `quick-xml` を 0.41 → 0.42
- タグ名・属性名の比較を `local_name().as_ref() == b"tag"` から `== "tag"` へ
  （10 ファイル・262 箇所、異なり 96 種のバイト列リテラル）。
  `LocalName` が `AsRef<str>` を実装するため `.as_ref()` 自体は残る
- `decoded_and_normalized_value(ver, reader.decoder())` → `normalized_value(ver)`（8 箇所）。
  `Reader::decoder()` は 0.42 で削除された
- `BytesText`/`BytesRef` の `decode()` 削除に伴い `Deref<Target = str>` 経由へ（7 箇所）
- `Attribute::value` が `Cow<str>` になったことで UTF-8 検証が不要になり、
  `std::str::from_utf8(&a.value).ok().map(...)` 形式の 3 箇所が単純な代入に縮んだ
- `attr_str_bytes(value: &[u8])` → `attr_str(value: &str)` にリネーム（実態と名前の乖離解消）。
  `odf/mod.rs` の `as attr_str` 別名も不要になり削除
- `CollectTagTextsHandler` / `ExtractHfTextHandler` の `tag_bytes: &[u8]` を `tag: &str` に変更し、
  構築時の `.as_bytes()` が消えた
- MSRV は影響なし（0.42 の要求は 1.86、本プロジェクトは既に edition 2024 / rust-version 1.95）

`src/` の差分は 283 行追加・341 行削除で、移行後のほうが短くなった。
`Cow<str>` 化で UTF-8 検証・`.as_bytes()` 変換・`decode()` の `Result` ハンドリングが
まとめて不要になったため。

### 検証

- `cargo test` 全緑（失敗 0 件）、`cargo lint` 警告 0 件、`cargo deny check` は advisories/bans/licenses/sources すべて ok
- `cargo test -- --ignored` の実ファイルスモークテスト 9 件も合格（docx/xlsx/pptx/pdf/SmartArt）。
  合成フィクスチャは名前空間プレフィックスが整っており、実ファイルのプレフィックス変化を
  再現しないため、パーサー全体のタグ比較を書き換えた本変更では実ファイル検証が必須
- **エンティティ参照経路をミューテーションで確認した。** 0.42 の `BytesText` は
  `content: Cow<str>` を「escaped content」として保持し `Deref` がそれをそのまま返すため、
  0.41 の `decode()`（文字コード変換のみ・エンティティ解決なし）と意味論が一致する。
  これはソースで直接確認したうえで、テストが実際に守っているかを2つのミューテーションで検証した:
  - `zip_util::resolve_ref` を `None` に潰す → `entity_ref_concatenated` に加え
    条件付き書式のテスト2件が失敗。`<formula>A1&gt;100</formula>` のような**数式中の比較演算子**が
    `Event::GeneralRef` として届いており、この経路が稀なエッジケースではなく主要動線だと判明した
  - 属性の `normalized_value` を `value.clone()` に潰す → `parse_rels_target_entity_ref_decoded` が失敗
- calamine / pdf_oxide が quick-xml 0.41 に依存するため 0.41 と 0.42 が併存する。
  間接依存側の追従待ち（詳細: `ARCHITECTURE.md`「外部依存クレート一覧」）

---

## 2026-08-26 スキップ一覧が結果テーブルを画面外へ押し出す問題を修正

### 背景

同日の前項で分割した残件。進捗パネルに高さ上限が無く、スキップ一覧を開くと結果テーブルの
1 行目がステータスバーの裏へ押し出されていた（実測: 最小ウィンドウで行下端 455 に対し
ステータスバー上端 393）。検索結果があるのに表が空に見える点は前項と同じだが、
原因は別（前項は結果領域そのものの不足、こちらはパネルの上限欠如）。

### 変更内容

- 進捗パネルに `max_size` を設け、中身のスキップ一覧の高さ上限をパネルの外で算出して
  渡すようにした（入力パネルと同じ形）。予約量は `RESULTS_STACK_RESERVE`
- **`max_height(120.0)` が一度も効いていなかったのを発見・修正した。** スキップ一覧の
  `ScrollArea` は可用領域を埋めており、パネル高が内容から決まる不動点にハマっていた。
  実際の高さは常に `min_scrolled_size` の床である 64px で、ウィンドウをどれだけ広げても
  3 行しか出ていなかった。行高 × 件数から高さを計算して `max_height` と
  `min_scrolled_height` の両方に渡す形に変え、既定ウィンドウで上限どおり 6 行出るように
  なった（詳細: `ARCHITECTURE.md`「永続化される UI 状態に注意」）
  - 内容高は `show_rows` の内部式（`(行高 + item_spacing.y) * 件数 - item_spacing.y`）と
    同じものを使う。行間を落とすと、上限に当たらない件数でもビューポートが内容より
    短くなって常にスクロールバーが出る
  - 2026-08-22 の `.max(0.0)` と同じ床打ちが原因。あちらは「上限が効かない」症状が
    出たが、こちらは床が 64px という「それらしい高さ」を与えるため、
    仕様に見えて発覚しなかった
- 予算が 1 行に満たないときはスキップ一覧を描かない。最小ウィンドウでの優先順位は
  「結果テーブルの 1 行目を必ず残す」（利用者向けの記述:
  `docs/KNOWN_LIMITATIONS.md`「低いウィンドウではスキップ一覧を開いても中身が出ない」）

### 検証

- `opening_the_skipped_list_never_pushes_the_first_result_row_out`: 高さ 6 通りで
  結果 1 行目がステータスバーに隠れないことと、既定ウィンドウで一覧が 5 行以上
  「上限の矩形に収まっている」ことを同時に見る（押し出し防止だけなら「常に描かない」
  実装でも通ってしまうため）。行数はノードの存在では数えない。`show_rows` は
  `ceil(viewport / 行ピッチ) + 1` でビューポート外に必ず 1 行余分に構築するため、
  存在数は実際に見える行数より多く出る
- `opening_the_skipped_list_is_a_no_op_in_the_minimum_window`: 最小ウィンドウでは
  開閉で結果行の位置が動かないこと
- `first_result_row_is_rendered_in_the_minimum_window` にスキップ一覧の開閉を足して 4 通りに
- `skipped_list_shows_every_row_when_they_fit_under_the_cap`: 上限に当たらない件数で
  最終行が切れないこと
- 弁別力の確認（4 通り。いずれもアサーション失敗であってコンパイルエラーではない）:
  `RESULTS_STACK_RESERVE` 138 → 60（行下端 451 > 上限 393 で FAIL）、
  早期 return の無効化（最小ウィンドウで結果行が 388 → 391 に動いて FAIL）、
  `min_scrolled_height(height)` → `(0.0)`（既定ウィンドウで一覧が 1 行に潰れて FAIL）、
  内容高から行間を落とす（下がり幅 75 < 必要な高さ 79 で FAIL）
- 実測した表示行数（幅 700・スキップ 12 件・完全に見える行のみ）: 420px は 0 行、
  460px 1 行、500px 3 行、540px 5 行、600px 以上は上限の 6 行。
  一覧が伸びる帯では結果行との余裕は一貫して 20px

---

## 2026-08-26 最小ウィンドウで結果行が 1 件も描画されない問題を修正

### 背景

2026-08-22 の UI テスト導入時に持ち越した課題のうち、「レイアウトテストが未検索状態しか
通っていない（結果 1 件以上・進捗パネル表示ありの状態を一度も踏んでいない）」を回収した。
検索後の状態でテストを書いたところ、無改造の実装で FAIL した。

### 変更内容

- **本物のバグを検出・修正した**: ウィンドウ内寸の下限（700×400）では、検索結果が
  1 件あっても結果テーブルの行が 1 件も描画されない。ヘッダー行と「1 件」のサマリーは
  出るため、表が空に見える。詳細設定の開閉に関わらず再現する。実測で 405px 不成立・
  410px 成立だったので、`with_min_inner_size` の高さを 400 → 420 に引き上げた
  （仕組みと寸法の内訳: `ARCHITECTURE.md`「ウィンドウ寸法は `app.rs` の定数が
  単一の真実源」）
  - なお、当初この原因を `RESULTS_MIN_HEIGHT`（160px）の不足と記述していたが誤り。
    実測ではこの寸法域で入力パネルの上限は binding しておらず、成否を決めていたのは
    「1 行目の下端 379 とステータスバー上端の位置関係」だった。上限式から演繹せず
    実測を採る（同種の誤りの記録: 2026-08-22 の `.max(0.0)` の訂正）
  - **同じ「表が空に見える」現象を起こす経路がもう 1 つ残っている。** 進捗パネルに
    `max_size` が無く、スキップ一覧を開くと結果行が画面外へ押し出される（実測:
    最小ウィンドウで 1 行目が y=439、画面下端は 420）。根本原因が別で設計判断も要るため
    別コミットに分けた（→ 同日の上項「スキップ一覧が結果テーブルを画面外へ押し出す問題」で修正）
- ウィンドウ寸法を `app.rs` の `DEFAULT_WINDOW_SIZE` / `MIN_WINDOW_SIZE` に一元化し、
  `main.rs` とレイアウトテストの両方がこれを参照するようにした。従来は `main.rs` の
  `with_inner_size` とテストの literal に同じ値が二重に書かれていた

### 検証

- `first_result_row_is_rendered_in_the_minimum_window` を追加。最小ウィンドウ・結果 1 件で
  行のノードが構築され、かつステータスバーに隠れていないことを詳細設定の開閉 2 通りで
  確認する。ヘッダー行の有無では検出できない（領域が潰れてもヘッダーは描かれる。
  実測: 高さ 400px でヘッダー上端は y=337 に存在するが行は 0 件）。比較相手を画面下端
  ではなくステータスバー上端にしてあるのは、画面下端だと行が下部パネルの裏に完全に
  隠れていても通ってしまうため
- 弁別力の確認（3 通り）: `MIN_WINDOW_SIZE` の高さ 400（→ 行が構築されず FAIL。
  アサーション失敗であってコンパイルエラーではない）、`DEFAULT_WINDOW_SIZE` を
  [1000, 300]（→ 列幅テストとクリックコピーテストが FAIL し、定数の間接参照が
  生きていることを確認）、`min_scrolled_height(0.0)` → `(64.0)`（＝ 2026-08-22 に
  修正したバグの復元。新テストと `input_panel_leaves_room_for_results` の両方が FAIL）
- `input_panel_leaves_room_for_results` は寸法を 1100×400 から最小ウィンドウ 700×420 へ
  変更した。上記の 3 番目の変異で、新寸法でも元のバグを検出できることを確認済み。
  役割は未検索状態の担当に限定し、検索後の状態は新テストが受け持つ

### ドキュメント

- `ARCHITECTURE.md`「UI 構造」のツリーで `draw_app` の子要素が兄弟として並んでいた
  インデントを修正した
- `docs/TESTING.md` の見出し番号の重複（1,2,3,3,4,5）を修正した

---

## 2026-08-22 egui_kittest 導入と UI テストの追加

### 背景

UI のレイアウト回帰とクリック可能セルの sense（`response.clicked()` が実際に反応するか）を
テストで検証できるようにするため、テストハーネス `egui_kittest` を dev-dependency として
導入した（詳細: `ARCHITECTURE.md`「外部依存クレート一覧」の dev-dependencies）。

### 変更内容

- `App::ui` から `draw_app(ui, state)` を抽出した。`eframe::Frame` に public コンストラクタが
  無くテストから `App::ui` を直接呼べないため。`_frame` は元々未使用で `OfficeGrepApp` は
  `state` しか持たないため、eframe への依存を含まない純粋な移動。疎通確認として
  `harness_can_drive_the_app` を追加した
- **本物のバグを検出・修正した**: レイアウト回帰テストを書いたところ、無改造の実装で
  FAIL した（ウィンドウ高 400px・詳細設定を開いた状態でボタン下端 302.5 > 上限 240）。
  原因は `ScrollArea` の `min_scrolled_size`（既定 64px）が `max_height` を床打ちすること
  （詳細: `ARCHITECTURE.md`「永続化される UI 状態に注意」）。直前の 2026-08-21 の修正
  （`.max(0.0)`）はこの床打ちのため無効だった。`.min_scrolled_height(0.0)` を追加して
  解消した。トレードオフとして、低いウィンドウでは詳細設定を開いても中身の高さが 0 に
  なる（`docs/KNOWN_LIMITATIONS.md`「UI・操作の制限」）
- 本番の `Context` 初期設定（フォント・配色）を `theme::configure_context` に切り出した。
  テストハーネスから本番と同一のフォント・配色を適用するため
- 「場所」列のクリックコピーが実装以来一度も動いていなかった回帰（`Label` に `sense` が
  無く `clicked()` が恒久的に false）を検出するテストを追加した。2026-08-21 の修正で
  本体は直っていたが、その回帰を検出するテストが無かった。本番コードの変更はゼロ

### 検証

- レイアウト回帰テストは 2 本。恒真アサーションになる 1 本
  （`action_buttons_stay_inside_panel_when_window_is_short`）は削除し、代わりに残る 2 本が
  3 通りの mutation すべてを検出することを確認済み（`ACTION_ROW_RESERVE` 60→10 でボタン
  下端 270 > 上限 240、`CollapsingHeader` 常時展開で 348/378、`max_height` → `INFINITY`
  でボタン下端 276 > 上限 240）
- クリック可能セルの sense テストは 3 本。「ノードが存在する」だけでは元のバグを
  検出できない（sense の無い `Label` でも AccessKit ノードは生成されるため）ので、
  `platform_output.commands` に `OutputCommand::CopyText` が積まれたかを直接観測する
- 詳細なテストの書き方・`run()`/`step()` の使い分けは `docs/TESTING.md`「UI レイアウト・
  操作テスト」を参照

## 2026-08-21 UI アクセシビリティ修正と theme.rs の新設

### 背景

UI レビュー（静的解析 + egui 0.34.3 のソースとの突き合わせ）で、コントラスト不足 8 件・
機能不全 1 件・キーボード操作の欠落 1 件を検出した。

コントラスト不足の多くは **`panel_fill` を (203,203,210) に暗くした副作用**である。
egui 既定（gray 248）の前提で選ばれていた `warn_fg_color` / `hyperlink_color` /
`weak_text_color()` が、暗い背景の上で 1.8〜2.4:1 まで落ちていた。
また交互行 `faint_bg_color` は「縞を目立たせる」ために暗くされていたが、
これは**本文コントラストを 3.30:1 に落とす方向の修正**だった（縞の視認性を可読性で買う形）。

### 変更内容

**`src/theme.rs` を新設**し、配色の単一の真実源とした（詳細: `ARCHITECTURE.md`「配色とコントラスト」）。
呼び出し側に直書きされていた色はテストから見えず、「テストは緑だが実画面は不合格」になるため、
`Visuals` の上書きと直書き配色の両方をここへ集約している。
`#[cfg(test)]` で WCAG コントラスト比を検証する 11 テストを併置した。

コントラスト修正（すべて修正前 → 修正後）:

| 箇所 | 修正前 | 修正後 | 対応 |
|------|--------|--------|------|
| ダークのマッチハイライト | 3.72:1 / 3.41:1 | 4.68:1 / 5.11:1 | 白文字 → 暗色（ライトと同値） |
| ライトのステータス警告 | 1.84:1 | 4.87:1 | `warn_fg_color` を (150,45,0) に |
| ライトのドリルダウン表示 | 1.82:1 | 5.14:1 | `hyperlink_color` を (0,83,125) に |
| ライトの交互行 | 3.30:1 | 6.20:1 | `faint_bg_color` をパネルより明るく |
| ダークの交互行 | 3.80:1 | 4.89:1 | 本文色 gray(140) → gray(160) |
| 検索開始ボタン | 2.83:1 / 4.01:1 | 7.42:1 / 5.23:1 | 白文字 → 黒文字 |
| 進捗バーの文字 | 2.06:1 / 3.11:1 | 7.42:1 / 7.88:1 | 黒文字 + `override_text_color` |
| 正規表現エラー枠 | 4.28:1 | 5.17:1 | 前景を (180,50,0) に |
| 処理中ファイル名 | ダーク 2.31:1 | 5.82:1 | テーマ非依存の直書きを解消 |
| hint_text（全欄） | 2.41:1 / 2.67:1 | 4.55:1 / 4.79:1 | `weak_text_color` を明示 |
| 区切り線・入力欄の輪郭 | 2.35:1 / 線幅 0 | 3.12:1 / 3.42:1 | 輪郭色を 1 色に統一 |

`weak_text_color` の明示により、通常本文との輝度差はほぼ無くなる。この `panel_fill` では
「薄める」方式の弱調が成立しないため、空状態のガイダンスは `.italics()` で差をつけている。

機能・操作性の修正:

- **「場所」列のクリックコピーが一度も動かなかった**（`app.rs`）。`Label` の既定 sense は
  `Sense::hover()` で、`.selectable(false)` は click sense を付与しない。ツールチップだけが
  「クリックでコピー」と表示され続けていた。`.sense(Sense::click())` を追加
- ファイル名列を **Enter で開けるように**した（WCAG 2.1.1）。`selectable(true)` は
  select_sense から `FOCUSABLE` を外すため Tab で到達できず、起動手段が
  `double_clicked()` のみでキーボード経路が存在しなかった。
  代償としてファイル名のテキスト選択は失われる
- 絞り込み欄を `widgets::ime_text_field` 経由にした。`lock_focus` を直接使っており、
  IME が `Disabled` を発行しない環境で Tab が塞がれる可能性があった
- アイコンのみボタン（`✕` ×2、`解除`）にツールチップを追加。同じ `✕` が
  「スキップ一覧を閉じる」と「絞り込みをクリア」で別機能だった
- 無効化されたチェックボックス・検索ボタンに `.on_disabled_hover_text()` を追加
- **「詳細設定」の中身だけ**を高さ上限付き `ScrollArea` にした。狙いは、詳細設定を開くと
  低いウィンドウで下端のボタン行に到達できなくなる問題（`Panel::top` は内容を
  クリップするだけでスクロールしない）の解消。

  **訂正（2026-08-22）:** この時点では実際には直っていなかった。`ScrollArea` の
  `min_scrolled_size`（既定 64px）が `max_height` を床打ちするため、ここで加えた
  `.max(0.0)` は無効なままだった（詳細: `ARCHITECTURE.md`「永続化される UI 状態に注意」）。
  実際に解消したのは 2026-08-22「egui_kittest 導入と UI テストの追加」（上記）。

  当初はパネル直下に `ScrollArea` を置いたが、これは**誤り**だった。egui の `Panel` は
  前フレームの内容 rect を永続化して次フレームの高さにする作り（`panel.rs` の
  `let rect = inner_response.response.rect` → `PanelState::store`）なので、
  パネル直下に `ScrollArea` を置くと「内容の高さ = パネルの高さ」となり、
  パネルが自分の現在の高さを再生産し続ける**不動点**にハマる。
  しかも `set_clip_rect` ではみ出しが見えないため症状が出ない。
  実機では、上限を緩めてもパネルが永続化された高さから伸びない形で表面化した。

  上限値はパネルの**外**（ルート ui）で算出して引数で渡す。パネル内の
  `available_height` から求めると `ScrollArea` が可用高さでクランプされ
  （`scroll_area.rs` の `available_outer.size().at_most(max_height)`）、同じ不動点に戻る。
  さらに「ここまでに積まれた高さ」を定数で見積もると、外れたときにボタン行が
  パネル上限の外へ押し出されて消える。`ui.cursor().top()` で**同一フレームに実測**し、
  引くのは後続分（`ACTION_ROW_RESERVE`）だけにしている。測定点はスクロール領域を
  作る直前に置く（呼び出し元で測ると折りたたみヘッダー自身を取りこぼす）
- 既定列幅の合計を 1110px → 1075px に。既定ウィンドウ内寸 1100px を超えており、
  **起動直後に最重要の「該当箇所」列がはみ出していた**。
  各列はヘッダー文字が収まる幅を下限とした（ヘッダーは Button 描画のため左右 padding を伴い、
  ソート中の列はさらに " ▲" が付く）
- 結果テーブルの行高を 22px → 26px（クリックターゲット 24px 確保）、
  本文サイズを `theme::TABLE_FONT_SIZE` に統一（13.0 の直書きを解消）

- **進捗パネルを、表示するものがあるときだけ描くようにした**。
  `Panel::top("progress_panel")` は `min_size(34.0)` を持つため、検索していない・
  結果もスキップ一覧も無い状態でも 34px を占有し、縦が狭いときに結果テーブルを
  そのぶん圧迫していた。判定は `AppState::has_progress_content()`。

### レイアウトのテスト

結果テーブルの列定義を `RESULT_COLUMNS`（ヘッダー文字列と既定幅の組）に一本化し、
`header_cell_ui` に重複していたヘッダー配列を廃止した。あわせて 2 つのテストを追加:

- `default_column_widths_fit_their_headers` — 本番と同一のフォント（NotoSansJP）と
  テキストスタイルを積んだ `egui::Context` 上に実際の `Button` を組み立て、
  その rect を実測してヘッダー文字が収まるか検証する。
  「全角 1 文字 = フォントサイズ px」という概算では取りこぼす
  （実測では「拡張子」に 67.2px、「シート/セクション」に 142.2px 必要）。
  意図的に旧値へ戻して両方が検出されることを確認済み。
- `default_column_widths_fit_the_default_window` — 合計が 1100px 以内であること。

このためにフォント・テキストスタイルの設定を
`theme::configure_fonts_and_text_styles()` へ切り出した。

なお **egui_table は列幅を、egui は パネル高さを永続化する**ため、既定値の変更は
新規ユーザーにしか反映されない（詳細: `ARCHITECTURE.md`「永続化される UI 状態に注意」）。

### ドキュメント

`ARCHITECTURE.md`「UI 構造」が実装と乖離していた（`SidePanel::left` / `ScrollArea` /
`CentralPanel` 内の進捗パネル — いずれも現コードに無い。実際は `Panel::top` × 2 +
`Panel::bottom` + `CentralPanel`）。この誤りがレビューの前提に伝播したため、実装に合わせて更新した。

---

## 2026-08-20 スキップ一覧の行仮想化を復旧（退行修正）

### 背景

ドキュメント整合の調査中に、スキップファイル一覧（エラー / 対象外タブ）の行仮想化が
失われていることが判明した。**未実装ではなく退行**である。

- 2026-03-24「改善: UI応答速度改善」で `ScrollArea+for` → `TableBuilder::rows()` に置き換え、行仮想化を導入
- 2026-04-09 のコミット「TableBuilder周辺のCell・行ハイライトを整理」が、**「ソート・行選択・ヘッダー不要なパネルに TableBuilder は過剰」**という理由で `body.rows()` ごと素のループへ置き換え

TableBuilder が過剰という判断自体は妥当だったが、**`.rows()` が同時に仮想化 API でもある点が
機能の棚卸しから漏れた**。列挙した機能（ソート・行選択・ヘッダー）の外側にあった性質が落ちた形。

`not_target_files` は検索対象外の拡張子をすべて積むため容易に数万件へ達する。
egui は毎フレーム再描画するので、コストは「開いた瞬間」ではなくパネルを開いている間ずっとかかる。

### 変更内容

- `app.rs`: 2タブに重複していた描画を `show_skipped_list()` に集約し、`ScrollArea::show_rows` で行仮想化（設計判断・再発防止の詳細: `ARCHITECTURE.md`「注意事項・設計判断」）
- 行ピッチは `text_style_height(Body)` と `spacing().interact_size.y` の**大きい方**を渡す。`Grid` の `min_row_height` の既定が `interact_size.y`（= 18.0）で下限として効くため、Body の行高（およそ 16）だけで見積もると約10%短くなる（詳細: `ARCHITECTURE.md`「注意事項・設計判断」）
- 縞模様は `Grid::start_row(range.start)` で絶対行番号に位相を合わせる
- `striped` / `min_col_width(300.0)` / `Label::truncate()` の見た目は維持

**`TableBuilder` には戻していない**。当時の「このパネルに TableBuilder は過剰」という指摘は正しく、
`ScrollArea::show_rows` なら `egui` だけで仮想化できて実測も最速だったため（下表 B）。

### 性能（10万件・release・ヘッドレス egui で1フレーム）

| 方式 | 1,000 件 | 10,000 件 | 100,000 件 |
|---|---|---|---|
| A: 現状（ScrollArea + Grid + 全件ループ） | 1.10 ms | 12.32 ms | 141.43 ms |
| B: ScrollArea::show_rows + Grid ← **採用** | 0.02 ms | 0.02 ms | 0.02 ms |
| C: TableBuilder + body.rows（退行前の方式） | 0.05 ms | 0.04 ms | 0.04 ms |

修正後の本番 `show_skipped_panel` 実測: 1千件 0.04ms / 1万件 0.02ms / 10万件 0.02ms。

### 検証

- `app.rs::skipped_panel_tests` 2件（両タブ）。**描画された図形数ではなくレイアウトされたテキスト数**（`Context::fonts` → `num_galleys_in_cache`）を見る。`ScrollArea` が描画をクリップするため図形数は仮想化の有無で変わらず、最初に書いた図形数ベースのテストは仮想化なしのコードで通ってしまった
- テストの実効性を確認済み: 実装を一時的に旧方式へ戻すと `100件=103 → 10000件=10003` で FAILED、復旧すると `100件=11 → 10000件=11` で ok
- 全テストバイナリ21本 green、`cargo clippy --all-targets` 警告0

## 2026-08-20 結果テーブルのソートを暗黙のタイブレーク連鎖 + 自然順に変更

### 背景

「ソート条件を複数設定したい、もしくはメインのソート条件以外に暗黙のソートを効かせたい」という要望から着手した。調査の結果、要望の背後に2つの既存不具合があった。

1. **同キー行の並びが実行ごとに変わる**: `app.rs` のソートは単一キー（`sort_key()` の `String` 1本）+ `sort_unstable_by` だった。加えて検索結果は rayon ワーカーから mpsc で送られるため `results` への到着順が非決定的で、安定ソートに変えるだけでは解決しない
2. **数字が辞書順で並ぶ**: `sort_key()` が素の文字列比較のため、シート列で `スライド1 → スライド10 → スライド11 → スライド2`、場所列で `B10 < B5` になっていた

### 変更内容

- `app_logic.rs`: `natural_key()`（数字連続部を10桁ゼロ埋め）を追加。`sort_keys()` が返す各列のキーに適用する（数字を含まない列では実質 no-op）
- `app_logic.rs`: `sort_keys()` を追加。選択列を先頭に、フォルダ → ファイル名 → シート/セクション → 場所 → 種別 → 該当箇所 の固定順キー列を返す。**テーブルが表示する全列を含めることで連鎖が必ず終端する**（設計判断: `ARCHITECTURE.md`「注意事項・設計判断」）
- `app_logic.rs`: `compare_sort_keys()` を追加。先頭キーのみ昇順/降順に従い、タイブレークキーは常に昇順
- `app.rs`: フィルタ/ソートキャッシュを二段に分離。ソート順序は絞り込み文字列に依存しないため別キーでキャッシュする
- `sort_key()` は無改修（契約を変えていないため既存テスト17件はそのまま）

### ユーザー可視の変化

- ソート列を選んだときの並びが実行ごとに再現するようになった。CSV 保存も `cached_filtered_indices` 経由（`app.rs`）なので同じ順序になる。**ソート列未選択（既定状態）は従来どおり到着順**で、そこは非決定的なまま
- シート/セクション列・場所列が数値順に並ぶ
- 降順ソート時、同一グループ内のファイル名は昇順のまま保たれる

### 性能

キー生成が 1 → 約13アロケーション/行に増えたため、ソート1回のコストが約30倍に悪化した。
これが**毎フレーム走る経路**（絞り込みボックスの打鍵中・検索中の結果流入中）に乗っていたため、
次の2つで解消した。

- キャッシュを二段に分離し、絞り込みの打鍵ではソートを再実行しない
- 検索中は並べ替えを保留し、完了後に一度だけ並べ替える（`results` が毎フレーム増えるため、
  ソートすると全体で O(n² log n) になる。**検索中の並びは到着順になる**という可視の変化がある）

実測値は `docs/PERFORMANCE.md`「結果テーブルのソート」に集約（採らなかった選択肢も同節）。

### 検証

- `natural_key` 6件 / `sort_keys`・`compare_sort_keys` 7件（`src/app_logic.rs`）
- 到着順非依存・自然順・降順タイブレーク・二段化の不変条件 5件（`tests/app_logic.rs`）
- 到着順非依存テストの実効性を旧ロジックで確認済み（4要素でも forward/reversed で並びが変わることを実測）
- 全テストバイナリ21本 green、`cargo lint`（clippy -D warnings）clean、`cargo build --release` 成功

## 2026-08-18 PDF 検索で表領域の語が二重ヒットする不具合を修正

### 背景

`pdf.rs::search_pdf_file()` が使う `pdf_oxide` の `extract_text()` は、内部で `extract_tables: true` を固定しており、検出した表領域を `Table::render_text()` で再出力する。ソース（`pdf_oxide-0.3.77/src/document.rs::assemble_text_from_spans`）を読んだところ設計は「置換」で、表セルに属する span は本文フローから `retain` で除去されるが、その判定は **セル bbox への包含（±0.1pt）** と **セルテキストとの完全一致** の2段しかない。

### 修正

- `pdf.rs`: `extract_text()` → `extract_text_with_options(page_idx, &ConversionOptions { extract_tables: false, .. })` に変更（設計判断・重複条件の詳細: `ARCHITECTURE.md`「注意事項・設計判断」）

### 調査結果

- **重複する条件**: 1個の `Tj` が複数セルにまたがる span（固定幅フォントで1行を空白整列して描き、罫線を引く帳票系プロデューサ）。この span はセル bbox に収まらずセルテキストとも一致しないため本文に残り、表としても再出力される
- **重複しない条件**: セルごとに `Td` で位置決めする一般的なプロデューサ、および1個の `TJ` 配列でオフセット指定するケース（オフセットで span が分割されるため）
- **タグ付き PDF では起こり得ない**: 構造ツリー側の分岐に入る PDF は、計算した `tables` を使わずに捨てる（`extract_tables: true` は純粋な無駄処理だった）。ただし `/MarkInfo /Suspects true` はタグなし側に落ちる
- **実フィクスチャでは未発生**: `tests/fixtures/GIF/` の実 PDF 9本はすべてタグ付きで `tables=0`。よって今回の再現は合成 PDF による**機構の存在証明**であり、実ファイルでの発生頻度の証拠ではない
- **無効化はコストゼロではなく受容したトレードオフ**: タグなし分岐で上流の並び順ゲートが1つ死ぬ（未再現のリスク。分岐条件と受容の根拠: `ARCHITECTURE.md`「注意事項・設計判断」）

### 検証

- 新規 `tests/pdf_table_duplicate.rs`: 行まるごと1個の `Tj` で描いた表で `Widget` が **2件→1件**（Red→Green）。セル単位描画の回帰ガードは修正前後とも green
- 全テスト green（テストバイナリ20本 + doctest）、`cargo clippy --all-targets` / `cargo fmt --check` clean
- 実 PDF を使う `--ignored` テスト3件（`gif_realworld`）も green。ワークツリーにフィクスチャが無いため本体チェックアウトから PDF 9本をコピーして実行した

## 2026-08-17 xlsx のふりがな（`<rPh>`）を検索対象から除外

### 背景

`grep -rn "rPh|phoneticPr" tests/ src/` が 0 件で、ふりがなに対するフィクスチャが1件も存在しなかった。のちに inlineStr の run 収集を `WmlRunState` に委譲した結果、`<is>` 直下の `<rPh>` も本文と連結されるようになったが、これは新規の欠陥ではなく `ParseSharedStringsHandler` が以前から持っていた挙動を継承したもの。どちらの経路もテストで固定されていなかった。

実測した変更前の挙動（両経路とも同じ）:

- `parse_shared_strings` → `["経費精算ケイヒセイサン"]`
- `parse_sheet_cells` → `[("A1", "inlineStr", "経費精算ケイヒセイサン")]`

### 判断

**ふりがなを除外する**（設計判断の詳細: `ARCHITECTURE.md`「注意事項・設計判断」）。

- `full_value` / `highlighted` は UI・CSV に出るため、連結すると表示テキストが壊れる
- 基底文字列と読みをまたぐ誤マッチが起きる（`"経費ケイヒ"` に対する `"費ケ"` 等）
- ふりがなは IME 変換時の自動生成で、本文の著述内容ではない
- 読み側の再現率は失っても本文でヒットするため回復可能。誤マッチは回復不能
- calamine の xlsx リーダーも `is_phonetic_text` フラグで同じ除外をしている。`.xls` で使う BIFF リーダーは別実装だが ExtRst ブロックを読み飛ばすため、結果として `.xls` 側とも挙動が揃う

採らなかった選択肢: ふりがなを別 `ItemType` として出す案。本文を汚さず再現率も保てるが、需要が観測されておらず `<rPh>` の実ファイル出力形式も未検証のため見送り。

### 変更

- `excel/xlsx_xml.rs`: `ParseSharedStringsHandler` / `ParseSheetCellsHandler` に `in_rph` を追加し、`<rPh>` 配下の `<t>` を本文に連結しないようにした
- **フラグは Start イベントでしか立てない**（意図的な非対称）。両ハンドラーの `on_empty` は `<strike/>` 等の空要素を拾うため Start と同じ処理に転送しており、空要素 `<rPh/>` でフラグを立てると `</rPh>` が来ずに以降の本文が丸ごと落ちる。`<f t="shared" si="N"/>` と同じ罠
- `<si>` / `<c>` の開始・終了でフラグをリセットし、未閉じ `<rPh>` の被害範囲を1コンテナに限定
- `WmlRunState::on_end` は `b"t"` で `in_t` に関係なく `Some` を返すため、`on_end` は呼んだうえで `in_rph` のとき結果を捨てる（`on_start` 側のゲートが将来緩んでも取りこぼさないため）
- `ARCHITECTURE.md` / `docs/PARSERS.md` を更新

### テスト

- 単体6件（`xlsx_xml.rs`）: sharedStrings / inlineStr それぞれで「単一 `<rPh>`」「複数 run + 語ごとの複数 `<rPh>`」「空要素 `<rPh/>` で本文が落ちない」
- 統合6件（`tests/office_integration.rs`）: 読み（`ケイヒ` / `ゴウケイ`）が0件、本文とふりがなをまたぐ語（`算ケ` / `額ゴ`）が0件、本文がヒットし `full_value` にふりがなが混入しない

### 検証

- 検出力を `git stash` で実測。修正前は統合6件中6件が FAILED（`full_value` は `"合計金額ゴウケイキンガク"`）、修正後は全件 ok。件数だけを見るテストでは「除外できている」と「そもそもカタカナがマッチしない」を区別できないため、`full_value` を直接固定した
- `cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` clean、`cargo test` 920 passed / 0 failed
- フィクスチャは CT_Rst のスキーマ順（`t?, r*, rPh*, phoneticPr?`）に一致。実 Excel ファイルでの `<rPh>` 出力形式の検証は未実施

## 2026-08-17 `start_search()` を4関数に分割（リファクタリング）

### 背景

4ヶ月前の未マージブランチで「Critical #2」として挙がっていた指摘のうち、現在も有効だった分割部分を実装した。同ブランチの他の指摘の扱いは 2026-08-16 のエントリを参照。

前段として安全網テストを追加済み。分割で関数境界を跨ぐ `done_count` / `total` / `cancel` は、取り違えても結果件数が変わらないため既存テストでは検知できない。

### リファクタリング

- `searcher.rs`: `start_search()`（419行）を **42行**のオーケストレーターにし、`compile_patterns()` / `enumerate_target_files()` / `build_thread_pool()` / `process_files()` に分割（設計判断: `ARCHITECTURE.md`「注意事項・設計判断」）
- 並列パスと逐次パスで同一だった失敗理由の振り分けを `send_file_error()` に集約。**`Ok` 側は集約していない**（並列側だけ結果送信中にもキャンセルを見る意図的な非対称があり、まとめると振る舞いが変わるため）
- `Done` の送出を `start_search()` に集約した。各段階は `Error` を送って `None` を返すのみ
- 振る舞いは不変。プロダクションコードのみの変更で、テストは1行も変更していない

### 検証

- 全テスト green（テストバイナリ19本 + doctest）、`cargo lint` / `cargo fmt` clean
- 最大の移動である `enumerate_target_files` は、元コードの該当ブロックと空白正規化後に行単位で照合し、意図した差分（`&criteria` → `criteria`、`Done` 送出の呼び出し側移動、`Some(files)` の追加）以外に差異がないことを確認した。行数の一致は根拠として弱いため（欠落と余分な空行が相殺しうる）、内容の行単位照合を根拠とする
- `compile_patterns` は移動ではなく書き直し（2つの逐次ループをクロージャに集約）。エラー文言のうち「ファイル除外パターンエラー」は `tests/file_not_contains.rs` が固定しており、テスト通過をもって等価を確認できる
- レビューで**`SearchMsg` の欠落を1件検出・修正**した。`Progress(0, total)` を `process_files()` の先頭に移した結果、スレッドプール構築に失敗する経路で `Progress` が送られなくなっていた（旧実装ではプール構築より前に送出）。呼び出し側へ戻して順序を復元済み。この経路は `max_search_threads` の上限クランプ（S-10）と `or_else` フォールバックにより実質到達不能だが、振る舞い不変を基準とする以上は差異として扱った

### 教訓

ブロック単位の抽出では、移動したブロックの**内側だけでなく前後の境界も**確認する必要がある。今回は `Error` → `Progress` の境界だけを見て「順序を構造で保証した」と判断し、`Progress` → プール構築 `Error` という後ろ側の境界を見落とした。

## 2026-08-17 `start_search()` の進捗・キャンセルに安全網テストを追加

### 背景

`start_search()`（419行）を `enumerate_target_files()` / `build_thread_pool()` / `process_files()` に分割する前段。分割前にどの振る舞いがテストで固定されているかを調査した。

統合テスト6ファイルが `start_search` 経由で動いており「どのファイルを対象にするか」「何を結果として返すか」は厚く覆われている。キャンセルも「開始前にキャンセルすると `Done` が届き結果が0件」が `search_conditions.rs::cancel_before_start_receives_done_without_deadlock` で固定済み。一方 `SearchMsg::Progress` / `CurrentFile` を検証するテストは0件だった。

問題は穴の位置で、分割時に関数境界を跨いで受け渡すのは `done_count: Arc<AtomicUsize>` / `total` / `cancel` であり、これらを取り違えても**結果件数は変わらないため既存テストでは検知できない**。

### テスト

- `tests/search_progress_cancel.rs` を新設し5件追加（プロダクションコードの変更なし）
  - キャンセル済みならファイル処理に入らない（`CurrentFile` を観測点にする）
  - 進捗の総数が対象ファイル数と一致し、最初が `(0, 総数)`
  - 進捗が最終的に総数へ到達する
  - **逐次パスを含む場合も進捗が総数へ到達する**（`.doc` を1件混ぜる）
  - 処理したファイルが `CurrentFile` で通知される
- 全件について変異注入で弁別力を実測した（並列側キャンセルガード削除・逐次側キャンセルガード削除・両パスの `fetch_add` → `load` 置換・`total` の取り違え）。この過程で得た再利用可能な教訓は `docs/TESTING.md`「テストを書く際の注意事項」に記録した

## 2026-08-17 xlsx インライン文字列の run 分割を解消（振る舞い変更）

### 背景

`on_empty` 経由の stale フラグ調査（同日）のレビュー副産物として、run 粒度の非対称が判明した。sharedStrings は `</si>` で run を連結する（`parse_shared_strings_multi_run`）のに対し、inlineStr は `</t>` ごとに結果へ push していた。消費側（`excel/xlsx.rs`）はエントリ単位で独立にマッチするため、**run をまたぐ語が inlineStr セルでは非ヒットになり、同じ見た目のセルでも sharedStrings 格納ならヒットする**という差が出ていた（同一セルの重複行も発生）。加えて inlineStr は run 単位の取り消し線（`<rPr><strike/>`）を見ておらず、セル単位スタイルしか効いていなかった。

### 変更

- `excel/xlsx_xml.rs`: `ParseSheetCellsHandler` の inlineStr 収集を `WmlRunState` に委譲し、push 地点を `</t>` → `</c>` に移した。1セル1エントリになり、run 単位の取り消し線除外も sharedStrings と揃う（設計判断の詳細: `ARCHITECTURE.md`「注意事項・設計判断」）
- run コンテナの判定は `<is>` ではなく「`<c>` の内側か」で行う。`<is>` を省く生成系があっても取りこぼさないため
- `parse_sheet_cells()` に `skip_strikethrough` 引数を追加（`exclude_hidden` と隣接させず末尾に置き、bool の取り違えがコンパイルエラーになるようにした）
- `<v>` 経路（`t="s"` / `t="str"`）は無変更

### 影響

inlineStr セルの検索結果が変わる。run をまたぐ語がヒットするようになり、同一セルの重複行がなくなる。`skip_strikethrough` ON のとき取り消し線 run のテキストが結果から消える。実ファイルでの inlineStr の出現頻度は未検証。

### テスト

- 単体5件・統合3件を追加。すべて変異を注入して RED を実測してから残した
- 既存の防御テスト `empty_t_element_does_not_leak_into_next_run` は実装後に期待値を `["前半後半"]` へ更新し、変異再注入で `["前半前半後半"]` の RED になることを確認（防御力の維持を実測）

## 2026-08-16 `on_empty` の対象要素リストの二重管理を解消（リファクタリング）

### 背景

直前のコミット（`CellContext` 集約）のレビューで指摘された項目。`ParseCellFormulasHandler::on_empty` が持っていたホワイトリスト `b"col" | b"row" | b"c"` は `CellContext::handle_start` が処理する要素集合と一致している必要があるが、両者を結ぶ仕組みがなかった。将来 `CellContext` に要素を追加したとき、数式ハンドラーの `on_empty` にだけ届かない不整合が生じ、**コンパイラは検知しない**。

### リファクタリング

- `excel/xlsx_xml.rs`: `ParseCellFormulasHandler::handle_structural()` を追加し、`on_start` / `on_empty` の両方をこれ経由にした。要素集合は `CellContext::handle_start` の1箇所にのみ存在する（詳細: `ARCHITECTURE.md`「注意事項・設計判断」）
- 振る舞いは不変。`on_empty` を `on_start` 転送に変異させると `parse_cell_formulas_shared_formula_ref_does_not_leak_value` だけが落ちることを、変更後の構造でも実測で再確認した

## 2026-08-16 xlsx_xml.rs のセル・スキップ判定を `CellContext` に集約（リファクタリング）

### 背景

4ヶ月前の未マージブランチ（2026-04-25）で指摘されていた「Critical #1」を、現在のコードに対して実装し直した。ブランチ自体は取り込まず破棄する。理由は、拡張子マッピングの集約先を `file_format.rs` にする設計で、その後 main が採った `FileSearcher::extensions()`（各パーサーが自分の拡張子を持つ）と正反対であり、さらに 2026-07-02 に廃止した `docs/CODEMAPS/` の更新を含むため。

同ブランチの他の指摘の現状: 「Critical #3（拡張子マッピングの単一の真実源化）」と「A/B（`.expect()` の除去）」は main が別設計で解決済み。「D（テスト5件追加、210→215）」は現在 290件超で追い越し済み。「Critical #2（seq_files のキャンセルチェックを par_iter 側と対称に追加）」は事実誤認で、分岐点の時点で既に `for file_path in &seq_files` の先頭に `if cancel.load(...) { break; }` が存在していた。残る「Critical #2a（`start_search()` の分割）」は現在も有効な指摘だが、`searcher.rs` のテストが薄く安全網の調査が先に必要なため本コミットには含めない。

### リファクタリング

- `excel/xlsx_xml.rs`: `ParseSheetCellsHandler` と `ParseCellFormulasHandler` に重複していた非表示行/列・取り消し線の状態と判定を `CellContext` に集約（実装詳細・`on_empty` を共有しない理由: `ARCHITECTURE.md`「注意事項・設計判断」）。`<col>` / `<row>` / `<c>` の解釈が各2箇所→1箇所、スキップ条件式が3箇所→`should_skip_cell()` 1箇所になった（134行削除 / 119行追加）
- 振る舞いは不変。既存テストが安全網として機能することを確認したうえで実施した

### テスト

- 着手前に `parse_cell_formulas_skips_hidden_col` を追加（非表示「列」のスキップは行・取り消し線と違いテストがなく、まさに集約対象の経路だった）。`<col/>` は自己終了タグのため `on_empty` 経由でハンドラーに届く点も含めて固定している。現行コードで通ることを確認してからリファクタリングに着手した
- レビュー指摘を受けてテスト2件を追加。いずれも既存のテスト空白を埋めるもので、リファクタリング前から無防備だった不変条件を固定する
  - `parse_cell_formulas_shared_formula_ref_does_not_leak_value`: `<f t="shared" si="N"/>`（共有数式参照）が後続の `<v>` テキストを飲み込まないこと。この不変条件は従来コード中のコメントだけが守っており、`si=` を含む fixture はリポジトリに1件も存在しなかった。`on_empty` を全要素転送に変える変異を入れると本テストだけが落ちること（既存4件は通ってしまうこと）を実測で確認済み
  - `shared_string_cell_in_hidden_row_skipped`: 非表示行のスキップを `</v>` 経路（`t="s"`）で固定。既存のスキップテストはすべて `t="inlineStr"` セルで `</t>` 側の分岐しか踏んでいなかった

## 2026-08-14 PDF: 行を跨いで分断された語の検索対応 + fuzzy オプション既定 ON

### 背景

「利用者情報」を含む PDF が「利用者情報」でヒットせず、「利用者」「情報」に分けると別々にヒットする事象を調査した。対象ファイルが持ち出し不可だったため、抽出結果を文字種にマスクして出力する使い捨ての診断ツールを作り、利用者側の環境で実行してもらった（ツールはコミットしていない）。その結果、pdf_oxide の `extract_text()` が**同一ベースライン上にある語を別行として出力**していることが判明した。根拠は同じライブラリの `extract_text_lines()` が両語を同一行（y=497.62、x=428.47〜577.99）にまとめており、該当スパン（y=497.62、x=504.31、幅31.68）と後続語がその1行に含まれていたこと。したがって本物の行折り返しではない。表セル分割でもないことは、`extract_text_with_options(extract_tables=false)` の出力が `extract_text()` と完全一致した（＝表として扱われていない）ことによる。両語の水平ギャップは未測定。

`pdf_fuzzy_whitespace`（旧「PDF: 文字間空白を無視」）を ON にしても救えなかったのは、`build_fuzzy_pdf_pattern` が挿入する `\s*` は改行にマッチするにもかかわらず、`search_pdf_text` が先に行単位へ切っていたため。`matcher.rs` の `A\nB\nC` テストは改行跨ぎを保証していたが、本番経路がこの入力を渡すことは構造上なかった。

`extract_text_with_options(extract_tables=false)` / `to_plain_text()` はいずれも `extract_text()` と完全一致し、抽出側の差し替えでは解消しないことも確認済み。`extract_text_lines()` への差し替えは単語間に空白が入るためリテラル一致にはならず、表レンダリングとアーティファクト除去を失うだけで得るものがないと判断し、検索側の修正を採用した。

### 機能追加・バグ修正

- `pdf.rs`: `pdf_fuzzy_whitespace=true` かつ非正規表現モードのとき、行単位ではなく `\x0C` 区切りのページ単位でマッチするよう変更。改行を跨ぐ語がヒットするようになった（実装詳細: `ARCHITECTURE.md`「注意事項・設計判断」）
- `matcher.rs`: `highlight_match_from()` と `HighlightedMatch`（`start` / `end` / `highlighted`）を追加。元テキストの char インデックスを返し、`from_char` 以降を検索することで同一テキスト内の複数マッチを順に取得できる。`highlight_match()` はこれを呼ぶ薄いラッパーに変更（既存の挙動は不変）
- `matcher.rs`: ハイライトのマッチ部分に表示上限 `MATCH_DISPLAY_MAX_CHARS`（120文字）を追加。超過時は中央を省略し両端を残す。`MATCH_CONTEXT_CHARS` はマッチの前後しか制限しないため、fuzzy の `\s*` が空行をまたいで数行先まで飲み込んだ場合に該当箇所列の表示が破綻していた。全パーサー共通の変更で、`full_value`（CSV 出力）は従来どおり省略しない
- `session.rs`: `FormState::default()` の `pdf_fuzzy_whitespace` を `false` → `true` に変更。`FormState` はコンテナレベルの `#[serde(default)]` を持つため、このフィールドを**持たない**既存セッション JSON は ON になる。逆に `pdf_fuzzy_whitespace: false` を明示的に保存した条件 JSON を読み込んだ場合は OFF のまま（セッションはダイアログ経由の手動読み込みのみで、起動時の自動ロードはない）
- `app.rs`: チェックボックスのラベルを「PDF: 文字間の空白・改行を無視」に変更。正規表現 ON 中は無効化（`distinguish_width` と同じ扱い）し、説明のツールチップを追加
- TDDで9テスト追加（改行跨ぎのマッチ・単一ページ時の行番号報告・ページ内複数マッチ・ハイライトの改行除去・`full_value` の行範囲限定・正規表現モードでの行アンカー維持・既定値 ON・マッチ部分の表示上限・`elide_middle` の `max == 0`）。あわせてレビュー指摘を受けた回帰テストを3件追加（fuzzy × 複数ページという既定 ON で最頻の未カバー分岐・表示上限ちょうど・上限+1。これらは駆動テストではなく既存挙動の固定）。実ファイル検証として `tests/gif_realworld.rs` に `#[ignore]` テストを追加（fuzzy OFF で 0 件・ON でヒットすることを両方assertし、テストが機能を弁別していることを担保）

### ドキュメント修正

- `ARCHITECTURE.md`: 「UI 構造」のチェックボックス記述を更新。「注意事項・設計判断」にページ単位マッチの仕組みと既定値変更の注意点を追記
- `docs/PARSERS.md`: .pdf 行に `pdf_fuzzy_whitespace`（既定 ON）の挙動を追記し、仕組みは `ARCHITECTURE.md` への参照に留めた
- `docs/userguide.md`: オプション表の名称・説明を更新。FAQ「PDF が検索できない / ヒットしない」に分断の症状（語を分けると別々にヒットする）を追記
- `docs/KNOWN_LIMITATIONS.md`: 「PDF の正規表現検索は行を跨いだマッチができない」「PDF は1ページでも抽出に失敗するとファイル全体がスキップされる」の2項目を追加
- `src/criteria.rs` / `src/matcher.rs`: `pdf_fuzzy_whitespace` と `build_fuzzy_pdf_pattern` の doc コメントを「空白・改行」に更新。`\s*` が改行にマッチしても、呼び出し側がページ単位でマッチしなければ改行跨ぎが成立しない点を明記

### 既知の制限

- `search_pdf_file` は1ページでも抽出に失敗するとファイル全体をスキップ扱いにする（`extract_text(page_idx)?` の伝播）。今回の変更の対象外
- 行番号（`location`）が出るのは `\x0C` を含まない単一ページ PDF のときのみ。複数ページ PDF では従来どおり `sheet_or_section` に `ページN` が入り `location` は空になる（fuzzy モードでもこの扱いは変えていない）

---

## 2026-08-08 odt `text:hidden-text`（隠しテキストフィールド）を検索対象に追加

### 背景

`docs/KNOWN_LIMITATIONS.md` の判断見直しで「見送り」としていた odt `text:hidden-text` について、ODF 1.2/1.3 の OASIS 公式仕様書（PDF 一次情報）を直接確認したところ、見送りの前提が事実と異なっていたことが判明した。従来の記述は「表示テキストが要素内容ではなく `text:string-value` 属性に入るフィールド型要素」としていたが、実際の仕様（§7.7.4）は逆で、`<text:hidden-text>` は `<text:span>` と同様に開始/終了タグに囲まれた文字データ内容を持つインライン要素であり（"has character data content"）、`text:string-value` は条件が偽のときの表示テキストを任意に上書きするだけの副次的な属性だった。さらに `text:is-hidden`（§19.815）は `text:hidden-paragraph` と全く同じキャッシュ属性として `text:hidden-text` にも定義されており、既存の隠し段落と同じ実装パターンをそのまま転用できることも確認できた。非推奨の記載は 1.2/1.3 いずれの仕様書にも存在しない。

### 機能追加

- odt の `<text:hidden-text>`（条件付き非表示テキストフィールド）を検索対象に追加。`exclude_hidden=true` かつ `text:is-hidden="true"` の間だけ、要素の文字データ内容の取り込みを `hidden_text_skip_depth`（Start/End 対称カウント）で止める。`text:hidden-paragraph` と異なり段落全体ではなくインラインの一部だけを隠す点が特徴。`text:condition`（条件式）は評価せず、属性が無ければ非表示と判断しない安全側デフォルトは hidden-paragraph と同じ。`text:string-value`（表示テキストの上書き属性）はインデックス対象外（要素の文字データ内容のみを検索対象とする）
- TDDで5テスト追加（`is-hidden="true"` での除外・`"false"`での非除外・`exclude_hidden=false`での常時ヒット・段落全体ではなくインラインの一部だけが隠れること・`is-hidden`属性欠落時の安全側デフォルト）

### ドキュメント修正

- `docs/KNOWN_LIMITATIONS.md`: 「odt の `text:hidden-text` は未対応」の節を削除。「実ファイルでの検証が未実施」リストに追加（ロードマップ表も同様に整理し、見送り行を削除）
- `docs/PARSERS.md`: .odt 行の対応コンテンツに `text:hidden-text` を追加。制限事項の「対象外」から odt を除外
- `ARCHITECTURE.md`: ODF「パーサー内部フロー」に `text:hidden-text` の実装詳細（一次情報による仕様訂正込み）を追記

---

## 2026-08-08 KNOWN_LIMITATIONS.md の判断見直し（タイムアウトスレッド上限・IME残留・セッションJSON記述・ドキュメント参照）

### 背景

`docs/KNOWN_LIMITATIONS.md` に記載された既存の判断・記述を棚卸しし、再検討の価値があるものに対応した。

### 機能追加・バグ修正

- **タイムアウトで放棄されるスレッドの同時生存数に上限を追加**: `search_file_with_timeout()` はタイムアウト時に検索スレッドを放棄（`join` しない）する設計だが、応答しないファイル I/O や外部クレート（`pdf_oxide`/`calamine`）の異常系が連続すると OS スレッドが際限なく増え続けるおそれがあった。`run_with_bounded_timeout()` を新設し、放棄可能スレッドの同時生存数をプロセス全体で共有する `AtomicUsize` カウンタで管理、上限（既定64、仮値）到達中は新規スレッドを生成せず呼び出し元スレッドで同期実行するフォールバックに切り替える（結果は失われない。放棄可能スレッドは上限本程度に収まる）。カウンタは spawn したスレッド内の `Drop` ガードで解放するため、タイムアウトで放棄された場合もスレッドの自然終了時に確実に減算される
- **詳細設定パネルのフィールドでサードパーティ IME の残留リスクを解消**: `filename_filter`・`exclude_filter`・`exclude_folder_pattern` の3フィールドを `text_field()` から `ime_text_field()` に切り替え、主要フィールド（検索フォルダ・検索パターン・除外パターン等）と同じ `gained_focus()` 時の自動リセットを適用した。副次効果として、IME 変換中の Tab キー抑制（`lock_focus`、2026-04-08 修正）もこの3フィールドに適用されるようになった（挙動統一として意図的に許容）

### ドキュメント修正

- `docs/KNOWN_LIMITATIONS.md`: odt `text:hidden-text` の「上記参照」が実際には別ファイル（ARCHITECTURE.md）・後方の見出しを指していたダングリング参照を修正。「実ファイルでの検証が未実施」リストに漏れていた「図形代替テキスト（xlsx/docx/pptx 共通）」を追加（本文・ロードマップ表の両方）。odt 隠し段落の技術的な仕組み説明を ARCHITECTURE.md への参照に置き換え（単一の真実源の原則）。解消済みの IME 残留リスクの節を削除。セッション JSON の節を「サニタイズ未実施」という言い切りから、検索実行時のガード（S-4/S-9/S-11/S-12。S-10 は `apply_session()` 実行時点限定で別経路）が入力元を問わず適用される、という仕組みベースの記述に修正。タイムアウトスレッド残留の節を上限つき設計に合わせて更新
- `docs/PARSERS.md`: KNOWN_LIMITATIONS.md と同じ「図形代替テキスト」の記載漏れを修正
- `docs/SECURITY.md`: S-4/S-9/S-11/S-12 がセッション JSON 由来の値にも適用される旨の注記を追加（S-10 は `apply_session()` 実行時点限定であることを明記し対象から除外）
- `ARCHITECTURE.md`: 「非同期処理の仕組み」節にタイムアウトスレッドの上限つきフォールバック設計を追記

---

## 2026-08-08 docx 表セル二重ヒットの修正、OOXML/ODF 低推奨項目を検索対象に追加

### 背景

OOXML/ODF の低推奨項目調査（内部の調査メモ §4、pptx 埋め込みオブジェクトを除く）を実装した。あわせて調査中に発見した、docx 本文/ヘッダー・フッターの表セルが検索結果に二重ヒットする既存バグ（本番影響あり）を修正した。

### バグ修正

- **docx の表セルが本文/ヘッダー・フッターで二重ヒットする問題を修正**: `extract_paragraphs()` が `<w:tbl>` 内の `<w:p>` も無条件に段落として拾っていたため、`extract_table_cells()` と合わせて同一セルのテキストが `Paragraph`/`HeaderFooter`（段落扱い）と `TableCell`（表セル扱い）の両方でヒットしていた。`extract_paragraphs()` に `<w:tbl>` の深度カウンタを追加し、テーブル内の段落を除外するよう修正（`ARCHITECTURE.md`「DOCX（docx.rs）」参照）。表を含む docx ファイルで表セルの検索結果件数が変わる（従来の2件から正しい1件になる）
- 上記修正にあわせて、脚注/文末脚注（`word/footnotes.xml`/`word/endnotes.xml`）にも `extract_table_cells()` を配線し、表セルが `TableCell` として正しい行/列ラベル付きでヒットするようにした（従来は段落扱いのみでラベルが粗かった）

### 機能追加

- xlsx で `xl/tables/tableN.xml` の**テーブル名**・`xl/slicers/slicerN.xml` の**スライサー名**を検索対象に追加。新規 `ItemType::TableName` / `ItemType::Slicer`
- xlsx/docx/pptx の3形式共通で**図形の代替テキスト**（`descr` 属性）を検索対象に追加。新規 `ItemType::AltText`。同一図形内で外側/内側の要素が両方 `descr` を持ちうる docx のみ `wp:docPr`（外側）に限定し、二重ヒットを回避（詳細: `ARCHITECTURE.md`「DOCX（docx.rs）」）
- pptx で `ppt/presentation.xml` の**セクション名**（`p:sectionLst/p:section`）を検索対象に追加。新規 `ItemType::SectionName`
- docx で `word/glossary/document.xml`（**文書パーツ/ビルディングブロック**）を検索対象に追加。新規 `ItemType::BuildingBlock`
- odt で**隠しセクション**（`text:section text:display="none"`）・**隠し段落**（`text:hidden-paragraph text:is-hidden="true"`）を `exclude_hidden` オプションに配線。`text:condition`（条件式）は評価せず、アプリ保存時にキャッシュされた `text:is-hidden` 属性のみを参照する

### 見送り（対象外）

- xlsx `pivotCache`: 実 fixture 5件全てに不在のため、実データなしに設計する根拠がなく見送り
- odt `text:hidden-text`: 表示テキストが要素内容ではなく `text:string-value` 属性に入る「フィールド」型要素で、`w:instrText`（HYPERLINK/XE 限定）と同種のノイズ懸念があるため対象外
- pptx 埋め込みオブジェクト: 中身が別 Office ドキュメントの場合の再帰パース要否で設計が大きく変わるため今回は対象外

### ドキュメント更新

- `docs/PARSERS.md`: xlsx/docx/pptx/odt 行に本バッチの項目を追記。制限事項に pivotCache/hidden-text 対象外・実ファイル未検証事項を追加
- `ARCHITECTURE.md`: `ItemType` variant 一覧・variant数（25→30）、パーサー内部フロー（XLSX/DOCX/PPTX/ODF）、`xml_util.rs` の `collect_attr_values` ヘルパーを追加
- `docs/KNOWN_LIMITATIONS.md`: xlsx `pivotCache`・odt `text:hidden-text` 対象外の理由、実ファイル未検証事項、`w:moveFrom` の仕様（移動元・移動先の両方でヒットする）を追記

---

## 2026-08-02 xlsx 名前付き範囲/入力規則、pptx コメント、docx フィールドコードを検索対象に追加

### 背景
OOXML の未対応パート調査で見つかった残り項目のうち、xlsx の `definedName`（名前付き範囲）・`dataValidation`（入力規則）、pptx のコメント（レガシー/モダン2形式）、docx のフィールドコード（HYPERLINK/XE）を実装した。

### 機能追加
- xlsx で `definedName`（名前付き範囲）・`dataValidation`（入力規則）を検索対象に追加。`include_formulas` オプション ON のときのみ有効（既存の数式・条件付き書式と同じゲート）。新規 `ItemType::NamedRange` / `ItemType::DataValidation`
- pptx でコメントを検索対象に追加。レガシー形式（`ppt/comments/*.xml`、`<p:text>`）・モダン/365スレッド形式（`ppt/commentThreads/*.xml`、`<txBody>` 内 `<a:t>`、返信含む）の両方に対応し、既存の `ItemType::Comment` を再利用（詳細: `ARCHITECTURE.md`「PPTX（pptx.rs）」）
  - パート名（`ppt/comments/`, `ppt/commentThreads/`）は MS-PPTX 仕様に基づく実装であり、実 Office ファイルでの検証は未実施（詳細: `docs/KNOWN_LIMITATIONS.md`）
- docx でフィールドコードを検索対象に追加。HYPERLINK/XE のみ対象（TOC/PAGEREF/SEQ/REF 等は実データ調査（fixture 29件・`w:instrText` 861件、HYPERLINK/XE は0件）でノイズと確認し対象外とした）。新規 `ItemType::FieldCode`

### ドキュメント更新
- `docs/PARSERS.md`: xlsx 行に名前付き範囲/入力規則、pptx 行にコメント、docx 行にフィールドコードを追記。制限事項に HYPERLINK/XE 限定・pptx コメント形式の注記を追加
- `ARCHITECTURE.md`: `ItemType` variant 一覧・variant数（22→25）、パーサー内部フロー（XLSX/DOCX/PPTX）、対応コンテンツ早見表（`.pptx コメント` を `✓` に更新）を追加
- `docs/KNOWN_LIMITATIONS.md`: pptx コメントのパート名が実 Office ファイルで未検証である旨を追加

---

## 2026-08-02 docProps/custom.xml・app.xml、docx グラフ・SmartArt を検索対象に追加

### 背景
内部の調査メモ（OOXML 対応範囲調査）で見つかった未対応パートのうち、xlsx/docx/pptx 共通の `docProps/custom.xml`（カスタムプロパティ）・`docProps/app.xml`（会社名・管理者）、および docx のグラフ・docx/pptx の SmartArt（`diagrams/data*.xml`）を実装した。

### 機能追加
- xlsx/docx/pptx の3形式で `docProps/custom.xml`（ユーザー定義プロパティ）・`docProps/app.xml`（会社名・管理者）を検索対象に追加
- docx で `word/document.xml.rels` 経由の埋め込みグラフを検索対象に追加（`ItemType::Chart`）
- docx/pptx で SmartArt（`diagrams/data*.xml`）を検索対象に追加。新規 `ItemType::Diagram`（"図表"）で表示
  - pptx は既存のチャート配線コードを拡張（チャート機能自体は本変更以前から対応済み）
  - SmartArt は実ファイル回帰テストで確認済み（Federal Data Strategy / 調達内容、詳細は内部の調査メモ）。docx グラフの rels 構造は合成フィクスチャのみで検証（詳細: `ARCHITECTURE.md`「DOCX（docx.rs）」）

### ドキュメント更新
- `docs/PARSERS.md`: xlsx/docx/pptx 行にカスタムプロパティ・会社名/管理者、docx 行にグラフ・SmartArt、pptx 行に SmartArt を追記
- `ARCHITECTURE.md`: `ItemType` variant 一覧・variant数（19→22）、パーサー内部フロー（XLSX/DOCX/PPTX）、対応コンテンツ早見表を更新（`.docx 図形` をテキストボックスのみの対応として `✓(TB)` に是正）

---

## 2026-08-02 normalize_zip_path で絶対パスTargetを正しく解決する

### 背景
OOXML 拡張パート対応のコードレビューで、`.rels` の `Target` 属性が `/` で始まる絶対パートURI（OPCスペックで許容されている形式）の場合に誤ったパスが生成される不具合が指摘された。

### バグ修正
- `zip_util.rs::normalize_zip_path()`: target が `"/"` で始まる場合、先頭の空セグメントが無視されるだけで base_dir（rels ファイルのディレクトリ）がそのまま残り、`"word/word/charts/chart1.xml"` のような誤ったパスが生成されていた。誤ったパスは `read_zip_entry` で見つからず、グラフ・コメント・SmartArt 等のパートがエラーなく黙って抽出されなくなっていた（S-1 のパストラバーサル対策には影響なし）
- target が `/` で始まる場合は base_dir を無視し、ZIP ルートからのパスとして扱うよう修正
- 実 fixture（xlsx/docx/pptx 37件）の `.rels` を全数調査したが、絶対パスTargetの実例はなかった。`TargetMode="External"` のTargetも全て `https://` のみで、`/` 始まりとの衝突リスクもない

---

## 2026-08-01 コメントの作成者（author）を検索・表示の対象外にする

### 背景
docx はコメントの `location` に `コメント(作成者)` と作成者名を埋め込んで表示していたが、xlsx は同じ作成者情報を取得しつつ表示せず破棄しており、ods/odt/odp はそもそも取得していなかった。3形式で挙動が不統一だった。

### 設計判断
作成者情報を配線ごと削除し、6形式で「コメント本文のみを対象とする」挙動に統一した。理由は `ARCHITECTURE.md`「注意事項・設計判断」参照。利用者向けの影響は `docs/KNOWN_LIMITATIONS.md`「コメントの作成者は検索・表示の対象外」参照。

### 変更内容（利用者から見える変更）
- **docx のコメント結果から作成者表示が消える**: `location` が `コメント(作成者名)` から固定文字列 `コメント` になる
- xlsx はもともと作成者を表示していなかったため見た目の変化はない

### リファクタリング
- `word/docx.rs::extract_comments()` の戻り値を `Vec<(author, text)>` → `Vec<String>` に変更
- `excel/xlsx_xml.rs::parse_comments_xml()` の戻り値を `Vec<(cell_ref, author, text)>` → `Vec<(cell_ref, text)>` に変更し、`<authors>` 解析の状態機械（`in_authors` / `author_map` / `current_author_idx` 等）を削除

---

## 2026-07-31 OOXML 対応範囲の不具合修正（拡張子レジストリの漏れ・非表示要素の適用漏れ）

### 背景
OOXML の対応範囲を調査した結果、拡張子レジストリの漏れと非表示要素（pptx 非表示スライド・docx 隠し文字）の適用漏れが見つかった。あわせて拡張子解決の二重管理を解消するリファクタを行った。

### バグ修正

**拡張子レジストリの漏れ**
- `.docm` / `.dotx` / `.dotm` / `.xltx` / `.xltm` / `.potx` / `.potm` / `.ppsm` を検索対象に追加
- `.xlsm` / `.pptm` は対応済みなのに `.docm` だけ未登録という非対称があり、これらのファイルは「バイナリファイル（テキスト検索対象外）」としてスキップされていた
- 新たに検索対象になった `.xltx` / `.xltm` / `.ppsm` / `.potx` / `.potm` は、ファイル名列から「Office で開く」際に OS 既定動詞へのフォールバックとなる制限がある（詳細: `docs/KNOWN_LIMITATIONS.md`）

**pptx の非表示スライドが `exclude_hidden` で除外されない**
- `pptx.rs` が `criteria.exclude_hidden` を一度も参照しておらず、ods/odp が対応済みの一方で pptx だけ効いていなかった。`<p:sld show="0">` を判定し、本文と対応するノートの両方を除外する

**docx の隠し文字（`w:vanish`）が `exclude_hidden` で除外されない**
- `WmlRunState` が `w:strike` のみ処理していたため、印刷・表示されない文字列が検索結果に混ざっていた

**発表者ノートが常に「スライド0」と表示される**
- `slide_number()` が `"notesSlideN"` から番号を取り出せておらず（`"notesSlide"` は `"slide"` で始まらないため trim が効かない）、**全 pptx の発表者ノートが検索結果の「シート/セクション」列と CSV 出力の両方で「スライド0」と表示されていた**
- 副次的に `notes_names.sort_by_key()` も全キーが 0 で実質無効だったため、この修正により**発表者ノートの検索結果の並び順も変わる**
- 上記のpptx非表示スライド対応の実装過程で発見。ノートとスライドの対応付けは rels 逆引きに変更した（詳細: `ARCHITECTURE.md`「PPTX（pptx.rs）」）

### 既定の挙動への影響
`exclude_hidden` のデフォルトは `false`（含める）のため、**既定設定での検索結果は変わらない**。「非表示シート・行・列を除く」チェックボックスを ON にした場合のみ、pptx の非表示スライドと docx の隠し文字が新たに除外される（このチェックボックスはラベルより対象範囲が広い。詳細: `docs/KNOWN_LIMITATIONS.md`）。

### リファクタリング

**拡張子の解決を `parser_registry` に一本化**
- `FileSearcher` trait に `format()` を追加し、`FileFormat::from_ext_with_dot()` を `parser_registry::format_of()` へ置換。拡張子の定義が `extensions()` 1箇所になり、片方だけ更新する事故が起きない構造にした
- `file_format.rs` は `FileFormat` enum の定義のみを持つ葉モジュールになった
- 構造ガードテスト3件（解決可能性・重複なし・小文字ドットなし）を追加

**run 単位の除外条件を `RunFilter` 構造体に集約**
- docx の3ハンドラ（段落・表セル・テキストボックス）が個別に持っていた `skip_strikethrough: bool` を廃止し、`WmlRunState::on_end()` の bool 引数も廃止。取り違えが型エラーにならない問題を解消

**取り消し線判定関数を `wml_is_on` にリネーム**
- 中身は ST_OnOff の汎用判定であり、`<w:strike>` 専用に見える旧関数名を実態に合わせた

### 検証
- `cargo test`（全件）/ `cargo lint` / `cargo fmt --check` で確認済み

---

## 2026-07-30 非表示シート・行・列のデフォルトを「含める」に変更（include_hidden → exclude_hidden）

### 背景
他の検索ツールとの差別化検討の中で、検索オプション「非表示シート・行・列を含む」がデフォルトOFF（非表示コンテンツを検索対象外）になっていることに気づいた。README の「見落としのない検索範囲」という謳い文句は非表示シートを含むと明記しているが、実際には詳細設定を開いてチェックを入れない限り検索されておらず、主張と実装が食い違っていた。

他の検索オプション（取り消し線スキップ・全角半角区別）は全て「デフォルトは広く検索・チェックで絞り込む」方向で統一されているのに、この項目だけ「デフォルトは狭く・チェックで広げる」逆方向だったことが原因。

### 変更内容
`SearchCriteria` / `FormState` の `include_hidden: bool`（デフォルト false = 除外）を `exclude_hidden: bool`（デフォルト false = 除外しない＝含める）に反転してリネーム。挙動は完全に反転し、非表示シート・行・列はデフォルトで検索対象に含まれるようになった。オプトアウトしたい場合はチェックを入れて除外する。

- `src/criteria.rs` / `src/session.rs`: フィールドリネーム（デフォルト値は据え置き `false`。意味が反転したことで実質的な既定動作が変わる）
- `src/app.rs`: チェックボックスラベルを「非表示シート・行・列を含む」→「非表示シート・行・列を除く」に変更
- `src/excel/xlsx.rs` / `src/excel/xlsx_xml.rs` / `src/odf/ods.rs` / `src/odf/odp.rs`: スキップ判定ロジックを反転（`!include_hidden` → `exclude_hidden`、二重否定を解消）
- 未公開のためセッションJSON互換性は考慮不要と判断（保存済みJSONへの配慮なし）

### 検証
- TDD: `tests/extraction_coverage.rs` の既存テスト `xlsx_hidden_sheet_is_searched_when_include_hidden` をデフォルト挙動を検証する `xlsx_hidden_sheet_is_searched_by_default` にリネーム・反転し、実装変更前のREDを確認後、実装を変更してGREEN化
- 既存の `include_hidden` 関連テスト（`extraction_coverage.rs` / `odf_integration.rs` / `office_integration.rs` / `gif_realworld.rs` / `app_logic.rs`）を新フィールド名・新デフォルトに追従して更新
- `cargo test`（全件）/ `cargo test --test gif_realworld -- --ignored` / `cargo lint` / `cargo fmt --check` で確認済み

---

## 2026-07-23 PDFテキスト抽出クレート差し替え（pdf-extract → pdf_oxide）

### 背景
他の検索ツールとの検索結果比較（`tests/fixtures/GIF` 実ファイル、キーワード「他」）で件数不一致を調査した結果、
`451_実装データモデル_行政` 配下の CID 埋め込み日本語フォントを使う PDF 7件（計13マッチ）が
`pdf-extract`（旧クレート）で全て「スキャンPDF（テキスト未検出）」に誤判定されていることが判明。
`pdftotext`（poppler）でも同ファイルの日本語抽出に失敗することを確認済みで、ToUnicode CMap 欠落系の
難しいケースであることを事前に把握した上でクレート選定を行った。

### 候補比較・選定
- `pdfium-render`（Chromium pdfium バインディング）: 静的リンクは可能だが構築コスト・AV誤検知リスクが高く見送り
- `mupdf-rs`: AGPL-3.0 のためライセンス方針と衝突し不採用
- `poppler-rs`: system Poppler への動的リンクが必要で単一exe配布方針と衝突。かつ実地検証で抽出失敗確認済み
- `lopdf`: CID(Identity-H)デコード未実装、自前実装が必要なため見送り
- `oxidize-pdf`（純Rust、依存132クレート）: 該当PDFで13/13マッチと結果は一致したが、全文比較で「や」の欠落や「※」→「B」への誤変換を確認し、抽出精度の信頼性を理由に不採用
- **`pdf_oxide`（純Rust、依存233クレート、MIT/Apache-2.0）を採用**: 同条件で13/13マッチかつ全文一致（欠落・誤変換なし）。CID日本語フォント対応を開発動機に掲げるクレートで、実地検証の結果とも整合

### 検証内容
- `crt-static` リリースビルド後、`dumpbin /dependents` で MSVC ランタイムDLL非依存を確認（Windows標準DLLのみ）
- `cargo deny check licenses` / `advisories` で新規依存233クレートによる問題なしを確認
- 新規テスト `埋め込みフォントの日本語pdfはスキャン誤判定されない`（`tests/gif_realworld.rs`、`--ignored`）を追加し、TDDで RED→GREEN を確認
- `cargo test`（全件）/ `cargo lint` / `cargo fmt --check` で確認済み

### トレードオフ
依存クレート数が pdf-extract 比で大幅増（233クレート）。バイナリサイズもテスト用最小構成で pdf-extract 比 +数MB。
検索ツールの核心機能である抽出精度を優先し許容。

利用箇所は `src/pdf.rs` の `search_pdf_file()` のみ。ページ単位抽出 → `\x0C` 連結という抽出結果の形は
既存の `search_pdf_text()`（純粋ロジック、既存ユニットテスト対象）と互換のため、そちらの変更は不要。

---

## 2026-07-10 依存クレート更新（calamine 0.36）

### calamine 0.35 → 0.36
- `cargo update -p calamine --dry-run` に出ない非互換更新（0.xマイナー番号アップ）のため GitHub Releases / Changelog.md を確認
- 破壊的変更はマージセルAPIの統合（旧API非推奨化）のみ。本プロジェクトは [src/excel/xls.rs](src/excel/xls.rs) で `open_workbook` / `Xls` / `Reader::sheet_names` / `Reader::worksheet_range` / `Data::String` のみ使用しておりマージセルAPI不使用のため影響なし
- calamine の MSRV は zip 7→8 系更新に伴い 1.83→1.88 に上昇したが、本プロジェクトの `rust-version = "1.95"` を下回るため問題なし
- 副次効果として、上流固定の quick-xml が 0.39.4→0.41.0、zip が 7系→8系になり、直接依存（quick-xml 0.41 / zip 8）との重複共存が解消（`ARCHITECTURE.md`「外部依存クレート一覧」参照）
- `cargo test`（lib 210件 + office_integration 14件）/ `cargo lint` で確認済み。`cargo deny check advisories` の残り2件（RUSTSEC-2026-0194/0195、quick-xml 0.39.4 系）は wayland-scanner 経由（eframe → egui-winit → smithay-client-toolkit、Linux/Wayland限定の別依存チェーン）であり calamine とは無関係・対象外

---

## 2026-07-02 ドキュメント統合（docs/CODEMAPS 廃止・単一の真実源への一本化）

AIファースト開発におけるドキュメント負債（同一事実の多重コピー、手打ちの行数/Token estimateによる偽の精度、
人間の検証ループから外れたAI専用文書）を解消するための再構成。

### docs/CODEMAPS/ 廃止
- `architecture.md` / `parsers.md` / `ui.md` / `dependencies.md` の4ファイルを削除
- 内容を `ARCHITECTURE.md` の新規セクション（モジュール依存関係／パーサー内部フロー／外部依存クレート一覧、UI構造の拡充）へ統合
- 生成日時・ファイル行数・Token estimate等の手打ち数値（`searcher.rs`が実際は697行に対しCODEMAPS記載は586行など、最大19%の乖離が発生していた）は削除
- 統合過程で発見したドキュメント間の実際の矛盾を修正: ファイル名列のクリック挙動が「単一クリック」（旧CODEMAPS/ARCHITECTURE.md）と「ダブルクリック」（旧CODEMAPS/ui.md）で食い違っていた。`src/app.rs` の `double_clicked()` 呼び出しを確認し、正しい「ダブルクリック」に統一

### 重複記述の一本化
- 開発者向けメモの落とし穴一覧・`docs/KNOWN_LIMITATIONS.md`・`docs/PARSERS.md`・`docs/PERFORMANCE.md` の中で `ARCHITECTURE.md` と同じ技術的説明を再掲していた箇所を `ARCHITECTURE.md`「該当見出し」への参照に置き換え
- `ARCHITECTURE.md` 自身の内部重複（タイムアウトスレッド漏れ・セッションJSON信頼ファイル扱いの二重記載）も解消
- ドキュメント更新方針のマトリクスから `docs/CODEMAPS/*` を除去し `ARCHITECTURE.md` の該当見出しへ差し替え

### ドキュメント更新手順の更新
- 「単一の真実源の原則」を手順3に明記。技術的事実の追記前にGrepで既存記述の有無を確認するルールを追加（CODEMAPS再発防止）

コード変更なし。`cargo test` / `cargo lint` への影響なし（ドキュメントのみ）。

---

## 2026-07-01 依存クレート更新（pdf-extract 0.12 / quick-xml 0.41）

### pdf-extract 0.10 → 0.12（lopdf 0.38.0 → 0.42.0）
- `cargo audit` が指摘した RUSTSEC-2026-0187（lopdf: 深いネストのPDFオブジェクトによるスタックオーバーフロー、severity 7.5）への対応
- 利用箇所は [src/pdf.rs](src/pdf.rs) の `extract_text_from_mem()` 一箇所のみ。シグネチャ変更なくコード修正不要
- `cargo build` / `cargo test`（全件）/ `cargo lint` / `cargo audit` で確認済み

### quick-xml 0.40 → 0.41
- Changelog確認済み、破壊的変更なし（`NsReader::resolver_mut()` 追加・属性大量時の速度改善など）。コード修正不要
- `calamine` が上流で固定する quick-xml 0.39.4 系は変わらず重複共存

---

## 2026-05-31 マジックナンバー定数抽出（リファクタリング）

散在する数値リテラルを名前付き定数へ集約し、既存の定数命名慣習（`MAX_ENTRY_BYTES` 等）に揃えた。

### `MATCH_CONTEXT_CHARS`（matcher.rs / 全パーサー）
- `highlight_match` の第4引数「マッチ前後の文脈文字数」をリテラル直書きしていた全 27 箇所を `pub const MATCH_CONTEXT_CHARS: usize = 40;` に集約（8ファイル）
- **振る舞い変更（ODF のみ）**: `odf/mod.rs` だけが文脈幅 `50` を渡していたため、検索結果プレビューの前後文脈が他パーサーより広かった。これを `40` に統一。ODF（odt/ods/odp）のプレビュー前後文脈が 50→40 文字に縮む。マッチ判定・ヒット件数・`full_value` には影響しない（プレビュー表示文字数のみ）

### `CUD_GREEN`（app.rs）
- ダークモードの CUD 推奨緑 `Color32::from_rgb(3, 175, 122)`（#03AF7A、検索ボタン・進捗バーで重複）を `const CUD_GREEN` に集約。ライトモードの個別値は非重複のためインライン据え置き

### 設定クランプ定数（app_logic.rs）
- `build_criteria` 内の `DEFAULT_MAX_FILE_SIZE_MB`(50) / `MAX_FILE_SIZE_LIMIT_MB`(10_240=10GiB) / `DEFAULT_SEARCH_TIMEOUT_SECS`(60) / `MAX_SEARCH_TIMEOUT_SECS`(86_400=1日) を命名

ODF 文脈幅以外は振る舞い不変。`cargo test` 全緑・`cargo lint` 警告0。

---

## 2026-05-31 依存クレート更新（calamine 0.35 / quick-xml 0.40）

### calamine 0.34 → 0.35
- API 据え置き（破壊的変更なし）。perf 改善・XLS/XLSX フォーミュラ展開／BIFF5 パニックのバグ修正を取り込み

### quick-xml 0.39 → 0.40
- `Attribute::decode_and_unescape_value()` が 0.40 で非推奨化されたため、`cargo lint`（`clippy -- -D warnings`）が落ちる
- 全 6 箇所を `decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())` へ移行
  - `excel/xlsx_xml.rs`（`parse_workbook_sheets` 1 / `parse_strike_xf_indices` 2）
  - `odf/mod.rs`（style name / strike-through-style 属性 各 1）
  - `zip_util.rs`（`parse_rels` の Id / Target 各 1）
- 意味論変化: 旧 unescape（実体参照解除のみ）→ 新 normalize（実体参照解除＋XML属性値正規化＝タブ/改行/CR→空白畳み込み）。対象は識別子類（シート名・Relationship Target・r:id・ODF href）のため実害なし。`zip_util.rs` に Relationship Target の実体参照解除を固定する特性テスト（`parse_rels_target_entity_ref_decoded`）を追加
- 直接依存の quick-xml 0.40.1 は `encoding` feature なし。一方 calamine 0.35 は上流で quick-xml 0.39.4（`encoding` 付き）を固定しているため、両バージョンが重複共存する（calamine が 0.40 に上げれば自動解消。既存プロジェクトも多数の重複を許容済みのため許容）

---

## 2026-05-08 ファイルレベル否定フィルター（file_not_contains）追加

### 新機能: ファイル除外パターン（searcher.rs / criteria.rs / session.rs / app_logic.rs / app.rs）
- `SearchCriteria` / `FormState` に `file_not_contains: String` フィールドを追加（セッション保存対象）
- 「ファイル除外パターン」UI 入力欄を「除外パターン」直下に追加
- `search_file` 内に第2パスを実装: 主検索ヒット後に `file_not_contains` パターンでファイル全体を再スキャンし、1件でもマッチすればそのファイルの結果を破棄
- セミコロン区切りで複数パターン指定可。`use_regex` / `case_sensitive` / `distinguish_width` フラグを `exclude_pattern` と共有
- 従来の `exclude_pattern`（行レベル除外）とは独立した機能であり、「ワードAを含むがワードBは含まないファイル」という絞り込みに使用する

### ユースケース
1. ワードAで通常検索 → ドリルダウン
2. 「ファイル除外パターン」にワードBを入力して再検索
3. ドリルダウンセット内からワードBを含まないファイルのみが表示される

---

## 2026-04-19/20 XmlParseHandler 全面移行

### XmlParseHandler トレイト拡張（xml_util.rs）
- `on_start` / `on_empty` の引数を `&[u8]`（要素名のみ）から `&BytesStart<'_>`（属性情報含む）に変更
- `on_end` の引数を `&BytesEnd<'_>` に変更
- `on_general_ref(&str)` デフォルト no-op メソッドを追加（XML 実体参照を処理する場合にオーバーライド）
- `run_xml_loop` が `Event::GeneralRef` を処理し、`zip_util::resolve_ref()` でデコードして `on_general_ref` に渡す
- `attr_str_bytes(value: &[u8]) -> String` ヘルパーを追加（`a.unescape_value()` が calamine の `encoding` feature 衝突で使用不可なため）

### 全パーサーの XML 解析を run_xml_loop に移行
- `word/docx.rs`: `extract_paragraphs` / `extract_table_cells` / `extract_textboxes` / `extract_comments` / `extract_tracked_deletions`（5 Handler）
- `powerpoint/pptx.rs`: `extract_paragraphs` / `extract_hf_placeholders` / `extract_non_hf_paragraphs`（3 Handler）
- `odf/ods.rs`: `parse_ods_xml`（OdsXmlHandler）
- `odf/odp.rs`: `parse_odp_xml` / `parse_odp_masters`（2 Handler）
- `odf/odt.rs`: `parse_odt_xml`（OdtXmlHandler）
- `excel/xlsx_xml.rs`: `collect_tag_texts` / `extract_hf_text` / `parse_comments_xml` / `parse_shared_strings` / `parse_sheet_cells` / `parse_cell_formulas` / `parse_conditional_formats` / `extract_drawing_texts`（8 Handler）
- 例外: `parse_workbook_sheets` / `parse_strike_xf_indices` は `trim_text(true)` 依存のため直接ループを維持

### DRY: attr_str ヘルパーを odf/mod.rs に集約 → xml_util.rs に昇格
- `odf/mod.rs` の `attr_str` / `xlsx_xml.rs` のローカル `attr_str` / `docx.rs` のインラインパターンを `xml_util::attr_str_bytes` に統一

---

## 2026-04-17/18 SOLID/DRY リファクタリング

### OCP/DIP 対応: `parser_registry.rs` 新規作成

**`src/parser_registry.rs` 新規作成**
- `FileSearcher` trait（`extensions() -> &[&'static str]`・`search() -> Result<Vec<MatchResult>, String>`）を定義
- `all_parsers()` 静的配列で全11パーサーを登録。`dispatch(ext, path, criteria, pattern)` が拡張子で振り分け
- 未知拡張子は `binary_or_text_fallback()`（先頭512バイト NULL 判定）に委譲（S-13 対応を移設）
- 設計: `searcher.rs` に未知拡張子判定のコードが重複していたため整理

**全11パーサーに `impl FileSearcher` を追加**
- `ExcelXlsxParser` / `ExcelXlsParser` / `DocxParser` / `DocParser` / `OdtParser` / `OdsParser` / `OdpParser` / `PptxParser` / `PptParser` / `PdfParser` / `TextParser`
- 既存の `search_*_file()` 関数に委譲する薄いラッパー（後方互換性維持）

**`searcher.rs::search_file()` をスリム化**
- 拡張子 match ブロック（33行）を `parser_registry::dispatch()` 呼び出し1行に置き換え
- 新形式追加時の変更箇所: `file_format.rs`（enum variant）+ `parser_registry.rs`（配列1行）のみ

### DRY 対応 Phase 1: `make_xml_reader()` + `TextBuffer`

**`xml_util.rs` に共通ユーティリティを追加**
- `make_xml_reader(xml)` — `Reader::from_str` + `trim_text(false)` の2行初期化を一元化
- `TextBuffer` — XML テキスト収集バッファ: `push` / `take`（trim + 返却 + クリア）/ `clear`
- 単体テスト6件追加

**移行ファイル**
- `word/docx.rs`: 5関数（`extract_paragraphs` 他）の Reader 初期化・5バッファを移行
- `powerpoint/pptx.rs`: 3関数の Reader 初期化・3バッファを移行
- `excel/xlsx_xml.rs`: `trim_text=false` の8箇所を `make_xml_reader` に移行、3バッファを `TextBuffer` に移行（`trim_text=true` の2箇所は変更なし）
- `odf/odt.rs` / `ods.rs` / `odp.rs`: 移行不要（異なるバッファ管理パターン、すでに `make_xml_reader` 使用済み）

### DRY 対応 Phase 2 基盤: `XmlParseHandler` trait

**`xml_util.rs` に trait と共通ループを追加**
- `XmlParseHandler` trait: `on_start` / `on_empty` / `on_text` / `on_end`（要素名のみの簡易版）
- `run_xml_loop(xml, handler)` — `make_xml_reader` ベースの統一 XML イベントループ
- `extract_paragraphs` への完全移行は属性対応版 trait 導入後（`WmlRunState` は属性情報が必要）

### ISP 対応: `SearchCriteria` フィールドグループコメント

**`criteria.rs` にコメント追加（ロジック変更なし）**
- 43フィールドを責任グループ別に分類: 共通/対象ファイル種別/ファイルフィルタ/更新日時/パフォーマンス/Office共通/Excel専用/PDF専用

---

## 2026-04-17（カバレッジ改善: テスト強化・パーサー修正・リファクタリング）

### バグ修正

- **ODP 非表示スライドが `include_hidden` フラグで制御されていなかった問題を修正** (`src/odf/odp.rs`): `draw:page` 要素の `presentation:visibility="hidden"` 属性を読み取り、`include_hidden=false` 時にスライドをスキップするよう対応。テスト追加によって初めて判明した未実装パス。

### テスト追加（行カバレッジ 71% → 73%）

- **xlsx ドキュメントプロパティ検索** (`tests/extraction_coverage.rs`): `docProps/core.xml` の dc:creator / dc:title フィールドが `ItemType::Property` としてヒットすることを確認
- **xlsx 数式・条件付き書式** (`tests/extraction_coverage.rs`): `include_formulas=true` でセル数式（`ItemType::Formula`）と条件付き書式ルール（`ItemType::ConditionalFormat`）がヒットし、`false` では無視されることを確認
- **xlsx コメント・S-5 パストラバーサル** (`tests/extraction_coverage.rs`): sheet rels 経由のコメント検索と `xl/` 外パスへの参照が拒否されることを確認
- **ODS 非表示シート・行** (`tests/odf_integration.rs`): `table:display="false"` / `table:visibility="collapse"` と `include_hidden` フラグの動作を確認
- **ODP 非表示スライド** (`tests/odf_integration.rs`): `presentation:visibility="hidden"` と `include_hidden` フラグの動作を確認

### リファクタリング

- **`background_thread_count()` 関数を切り出し** (`src/searcher.rs`): バックグラウンドモード時のスレッド数計算（CPU数/2、最小1）を `pub(crate)` 関数として抽出しユニットテスト4件を追加
- **`normalize_registry_path()` / `build_open_args()` 関数を切り出し** (`src/office_opener.rs`): レジストリパスの引用符除去とファイル種別別起動引数の構築ロジックを `pub(crate)` 関数として抽出しユニットテスト6件を追加。`normalize_registry_path` は `resolve_app_path` 内で実際に使用。

---

## 2026-04-16（バグ修正: ODT 脚注パーサーの ODF 仕様対応）

### バグ修正

- **ODT 脚注が実ファイルで検出されなかった問題を修正** (`src/odf/odt.rs`): パーサーが旧形式の `<text:footnote-body>` / `<text:endnote-body>` を待ち受けていたが、ODF 1.2/1.3 の正式な要素名は `<text:note-body>` であり実ファイルには存在しなかった。`<text:note text:note-class="footnote"|"endnote">` の属性を先読みして種別を判定し、`<text:note-body>` 開始・終了で外側コンテキストの退避/復元を行う方式に修正。テストフィクスチャも実際の ODF 形式に合わせて更新（`tests/odf_integration.rs` 含む）

---

## 2026-04-11（app_logic.rs 抽出リファクタリング）

### リファクタリング: 非UIロジックを app_logic.rs に切り出し

- `src/app_logic.rs` を新設し、`app.rs` から egui 非依存の純粋関数・変換関数を分離
- 移動した関数: `cancel_message` / `sort_key` / `shorten_path` / `excel_cell_address` / `parse_naive_date`
- `AppState::build_criteria` を `app_logic::build_criteria(form: &FormState, actual_pattern, actual_exclude, background_mode, restrict_to_files) -> SearchCriteria` として自由関数に昇格（egui 非依存化）
- `app_logic.rs` にユニットテスト26件を追加（全関数カバー）

---

## 2026-04-10（グループA・C クレート採用リファクタリング）

### リファクタリング: egui_table 仮想スクロール採用（グループC）

- `egui_extras::TableBuilder` + 手動ページネーション（約290行）を `egui_table 0.8`（rerun-io）の仮想スクロールテーブルに置き換え（正味 約170行削減）
- `ResultsTableDelegate` 構造体に `egui_table::TableDelegate` を実装し、表示範囲の行のみ描画
- `AppState::current_page` フィールドおよびページネーション関連ロジックを全廃
- `show_results_table_body()`（約163行）と `show_pagination_bar()`（約38行）を削除
- ソートクリックは `Cell<Option<usize>>` の Interior Mutability でキャプチャし、delegate ドロップ後に state へ反映するパターンを採用

### リファクタリング: egui_inbox + egui-notify 採用（グループA）

- `Arc<Mutex<Option<String>>>` 2本（`csv_error` / `csv_save_success`）を `egui_inbox::UiInbox<CsvResult>` に統合（約45行削減）
- CSV保存成功・保存エラー・条件保存結果を `egui_notify::Toasts` のトースト通知に移行
- モーダルダイアログ（`save_success_popup`）を廃止

---

## 2026-04-09（egui 0.34 アップグレード）

### バージョンアップ

| クレート | 旧 | 新 |
|---------|----|----|
| egui | 0.29 | 0.34 |
| eframe | 0.29 | 0.34 |
| egui_extras | 0.29 | 0.34 |

### 変更内容

- `eframe::App::update` → `App::ui` に完全移行（egui 0.34 新アーキテクチャ）
- パネル API を `Panel::top/bottom` + `show_inside` に移行
- `FontData` を `Arc<FontData>` に対応（`.into()` 追加）
- `Margin::symmetric` の引数を `f32` → 整数に変更（egui 0.31 破壊的変更）
- `Frame::none()` → `Frame::NONE` に変更（egui 0.34 定数化）
- `Context::style/set_style` → `global_style/set_global_style` に変更
- クリップボード API を `PlatformOutput::copied_text` → `Context::copy_text()` に移行
- 保存完了ダイアログを `egui::Window` → `egui::Modal` に置き換え
- eframe の features を `default-features = false, glow + persistence` に変更（wgpu 衝突回避）

---

## 2026-04-09（依存クレート更新: zip v8 アップグレード）

### バージョンアップ

| クレート | 旧 | 新 |
|---------|----|----|
| zip | 2.4.2 | 8.5.1 |

- 読み取りAPI（`ZipArchive::new` / `by_name` / `by_index`）は後方互換のため修正なし
- 全テスト（ignored 除く）通過

---

## 2026-04-09（依存クレート更新・バグ修正: XML エンティティ抽出）

**クレートバージョンアップ（フェーズ1・2）と quick-xml 0.39 API 移行**

### バージョンアップ

| クレート | 旧 | 新 |
|---------|----|----|
| quick-xml | 0.37 | 0.39 |
| calamine | 0.24 | 0.34 |
| chardetng | 0.1 | 1.0 |
| rfd | 0.15 | 0.17 |
| winreg | 0.52 | 0.56 |

- calamine: `features = ["dates"]` → `["chrono"]`（旧フィーチャー名が deprecated に）
- chardetng: `EncodingDetector::new(Iso2022JpDetection::Allow)` / `guess(None, Utf8Detection::Allow)` に変更（引数が bool → enum に）

### API 移行（quick-xml 0.39）

- `BytesText::unescape()` → `BytesText::decode()` に置換（全パーサーファイル）
- `Attribute::unescape_value()` → `decode_and_unescape_value(reader.decoder())` に置換（Reader ありの箇所）/ `str::from_utf8(&attr.value)` に置換（Reader なしの属性値が ASCII 定数の箇所）
- `Event::GeneralRef` 対応を全テキストバッファ蓄積ループに追加（15箇所）: `xlsx_xml.rs` / `docx.rs` / `pptx.rs`

### バグ修正

- **XML エンティティを含むテキストの欠落**: quick-xml 0.39 では `&amp;` 等が `Event::GeneralRef` として分離されるため、未対応パーサーで `&` 等の文字が検索結果から欠落していた
- **`collect_tag_texts` の設計修正**: イベントごとの即時 `push` → タグ End 時のまとめ `push` に変更。エンティティ参照がタグ内で分割された場合でも1エントリとして正しく収集されるようになった
- **`collect_tag_texts` の `Event::Empty` 分離**: 自己閉じタグで `inside` フラグが永続 true になるバグを修正
- **`parse_cell_formulas` の `continue` 除去**: `</c>` End イベントの `continue` を `if !formula_buf.is_empty()` 条件分岐に変更（保守性向上）

---

## 2026-04-08（バグ修正: IME予測変換中のTab操作）

**Google日本語入力等で予測変換候補をTabで選択するとフォーカスが移動してしまう問題を修正**

- **根本原因**: egui の `Focus::begin_pass()` は `begin_frame()` 内で `RawInput` を直接参照してTab→フォーカス移動を決定する。`ctx.input_mut` による `InputState` 書き換えは `RawInput` に届かず無効だった。
- **修正**: TextEdit ビルダーに `.lock_focus(ime_composing)` を追加。IME変換中は `EventFilter { tab: true }` が設定され、`begin_pass()` がTabをフォーカス移動として処理しなくなる（`src/app.rs`: `search_pattern` / `folder_path` / `exclude_pattern` / `result_filename_filter`）
- **削除**: ワークアラウンドとして追加していた Tab 抑制ブロック（`ctx.input_mut`）・診断ログ・`ime_tab_suppressed_prev_frame` / `ime_suppress_tab_next_frame` / `ime_protection_extended` / `ime_debug_log` フィールドを削除

---

## 2026-04-06（機能追加: xlsx 数式・条件付き書式検索）

**セル数式テキストと条件付き書式ルールを検索対象に追加（.xlsx/.xlsm のみ）**

- 検索オプションに「数式・条件付き書式を含める」チェックボックスを追加（デフォルト OFF）
- ON にすると xlsx/xlsm のセル `<f>` タグ（数式テキスト全体）が検索対象になる
- ON にすると xlsx/xlsm の `<conditionalFormatting>` 内 `<cfRule>` の `<formula>` も検索対象になる
- 種別列: セル数式 → `数式`、条件付き書式 → `条件付き書式` で区別
- 場所列: セル数式はセル参照（例: `A3`）、条件付き書式は適用範囲（例: `A1:A10`）
- `.xls` は対象外（calamine の制約）。変換後 `.xlsx` で検索可能
- 非表示行・列・取り消し線スタイルのスキップは既存セル検索と同じロジックを適用
- 実装: `xlsx_xml.rs` に `parse_cell_formulas` / `parse_conditional_formats` を新規追加（単一責任原則）

---

## 2026-04-03（UI改善: クリックUX再設計）

**フォルダ列クリックでエクスプローラーを開く**
- フォルダ列: シングルクリックでそのフォルダをエクスプローラーで開くように変更
- `Label::sense(Sense::click())` を明示追加（`selectable(false)` のみではクリック検知されないため）
- `open::that(dir.as_os_str())` で Windows Explorer を起動

**ファイル名列をダブルクリック方式に移行**
- シングルクリック → 行選択のみ（バッチファイル等の誤実行を防止）
- 左ダブルクリック → ファイルを開く（Office=読み取り専用 / 非Office=OS既定）
- 右ダブルクリック → 編集可能で開く（Office ファイルのみ）
- ホバーテキストをファイルパス表示から操作ガイドに変更

---

## 2026-04-02（リファクタリング: Significant 保守性改善 S-2/S-3/S-4/S-5/S-6）

### バグ修正・仕様修正

- **PPTX `<a:br>` 改行対応** (`src/powerpoint/pptx.rs`): `extract_paragraphs` の Start/Empty arm に `b"br" if in_para => { para_buf.push('\n'); }` を追加。DOCX の `<w:br>|<w:cr>` 対応との機能差異（S-2）を解消。テスト2件追加 (`tests/pptx_parser.rs`: `paragraphs_br_inserts_newline` / `paragraphs_br_skip_strikethrough_preserved`)

### リファクタリング

- **`ItemType` enum 導入** (`src/result.rs` 他11ファイル): `MatchResult::item_type: String` を `ItemType` enum に変更（S-3）。19 variant を定義し `as_str()` で日本語文字列を返す。コンパイル時の誤記検出が可能になった。影響: `app.rs` / `odf/context.rs` / `odf/odt.rs` / `odf/ods.rs` / `odf/odp.rs` / `pdf.rs` / `text.rs` / `excel/xls.rs` / `excel/xlsx.rs` / `word/docx.rs` / `powerpoint/pptx.rs`

- **ODF `push_if_match` 共通ヘルパー化** (`src/odf/mod.rs` 他3ファイル): `odt.rs` の `emit!`・`ods.rs` の `emit_cell!`・`odp.rs` の `emit!` の3マクロを `odf::mod::push_if_match()` に統合（S-4）。コンテキストウィンドウ幅は ODF 慣例の 50 で統一

- **`FileSearchError` enum 導入** (`src/searcher.rs`): `search_file` / `search_file_with_timeout` の戻り値を `Result<Vec<MatchResult>, String>` → `Result<Vec<MatchResult>, FileSearchError>` に変更（S-5）。`Binary(String)` / `Skipped(String)` の2 variant。`reason.starts_with("バイナリ")` 文字列依存ルーティングを型安全な `match` に置換。`From<String>` 実装でフォーマット別パーサーの `?` 演算子はそのまま動作

- **`ph_type_of` ヘルパー抽出** (`src/powerpoint/pptx.rs`): `<p:ph>` type 属性抽出コード4重複 → ファイルローカル関数 `ph_type_of(e: &BytesStart) -> Option<String>` に集約（S-6）

### 保守

- **未使用コード削除** (`src/result.rs`, `src/file_format.rs`): `ItemType::Revision` variant（使用箇所ゼロ）・`FileFormat::summary_label()` メソッド（使用箇所ゼロ）を YAGNI 原則に従い削除
- **`tests/search_controller.rs` テスト補完**: `reset_clears_not_target` / `reset_clears_progress` / `summary_deduplicates_matched_files` / `odf_formats_counted_correctly_in_summary` / `text_file_counted_in_text_hits` / `legacy_formats_not_counted_in_any_category` の6件追加（計19テスト）

---

## 2026-03-30（バグ修正: ODF パーサー品質改善 / リファクタリング: 取り消し線判定共通化）

### バグ修正・仕様修正

- **ODF インライン脚注の本文混入を修正** (`src/odf/odt.rs`): `<text:footnote>` / `<text:endnote>` は `<text:p>` 内のインライン要素として現れるため、脚注ボディ開始時に外側段落コンテキストを退避・終了後に復元する方式に変更。従来は脚注テキストが親段落のバッファに混入していた
- **ODS 非表示シート・行・列の除外実装** (`src/odf/ods.rs`): `criteria.include_hidden` フラグに基づき、`table:display="false"`（シート）・`table:visibility="collapse"/"filter"`（行・列）の除外を実装。列は `table:table-column` 要素を先読みしてレンジを収集
- **ODT 表セル `location` 形式を Word 形式に統一** (`src/odf/odt.rs`): `"B3"` (A1 形式) から `"行R列C"` 形式（例: `"行2列3"`）に変更。docx の `"表1[行2列3]"` と同系統の日本語形式
- **ODT 文末脚注の `location` 表記を修正** (`src/odf/odt.rs`): `"脚注 N"` → `"文末脚注 N"` に修正
- **ODP コメント内 `<text:s>` 展開の欠落を修正** (`src/odf/odp.rs`): コメントバッファへの空白展開処理が ODT/ODS にはあったが ODP のみ欠落していた

### テスト追加

- **ODT 脚注・文末脚注テスト** (`src/odf/odt.rs`): `odt_footnote_matched` / `odt_endnote_matched` を追加。`FOOTNOTE_XML` フィクスチャはインライン脚注構造（実際の LibreOffice 出力形式）を使用

### リファクタリング

- **取り消し線判定ヘルパーを `zip_util.rs` に集約** (`src/zip_util.rs`): `wml_is_strike()` (WordprocessingML: `<strike val="">` 子要素判定) と `dml_is_strike()` (DrawingML: `<rPr strike="">` 属性判定) を追加。`docx.rs`（3箇所）・`xlsx_xml.rs`（2箇所）・`pptx.rs`（3箇所）の重複コード計 67 行を各 1 行の呼び出しに置換

---

## 2026-03-29（機能追加: OpenDocument 形式対応）

### 機能追加

- **ODF パーサー新設** (`src/odf/`): `.odt` / `.ods` / `.odp` の検索に対応
  - `odt.rs`: 本文段落・表セル・テキストボックス・コメント・脚注・文末脚注を抽出
  - `ods.rs`: シートのセル（A1 記法）・コメントを抽出。`number-columns-repeated` に対応
  - `odp.rs`: スライド・ノート・コメント・マスタースライドを抽出（マスターは `styles.xml` から取得）
  - `mod.rs`: `col_to_label`（列番号 → A1 記法）・`collect_strike_styles`（取り消し線スタイル収集）の共通ユーティリティ
- **取り消し線スキップ対応** (`src/odf/`): `styles.xml` + `content.xml` 両方から `text:strike-through-style != "none"` のスタイル名セットを収集し、`text:span` 内テキストを除外
- **拡張子振り分け更新** (`src/searcher.rs`): `WORD_EXTS`・`EXCEL_EXTS`・`PPTX_EXTS` および `ALL_KNOWN_EXTS` に `.odt` / `.ods` / `.odp` を追加
- **UI ラベル更新** (`src/app.rs`): チェックボックスのラベルを `"Word (.docx .odt)"`・`"Excel (.xlsx .xlsm .xls .ods)"`・`"PowerPoint (.pptx .ppsx .pptm .odp)"` に変更

---

## 2026-03-25（改善: 正規表現モード フラグ自動制御）

### 機能追加

- **正規表現 ON/OFF 時に `case_sensitive`・`distinguish_width` を自動制御** (`src/app.rs`):
  - 正規表現 ON: 両フラグを「区別する」に自動セット（パターン破壊防止）
  - 正規表現 OFF: 両フラグをデフォルト（区別しない）に無条件リセット
- **`distinguish_width` チェックボックスを正規表現 ON 中にグレーアウト・操作不可** (`src/app.rs`): `add_enabled(!state.use_regex, ...)` で UI レベルのロックを実現
- **正規表現 ON 中にインラインメモを表示** (`src/app.rs`): チェックボックス直下に薄いグレーの補足テキスト（"ℹ 正規表現モード: 全角半角は常に区別されます..."）を表示。`weak_text_color()` でダーク/ライトモード自動対応
- **セッション復元時の `distinguish_width` 強制補正** (`src/app.rs`, `apply_session`): `use_regex=true` で保存されたセッションを復元する際に `distinguish_width` を `true` に補正。UI グレーアウトは値を保護しないため `apply_session` 側で担保
- **テスト追加** (`src/app.rs`, `tests/session_migration.rs`): `apply_session` の補正ロジックを単体テスト 2 件、セッション移行テスト 1 件で検証

---

## 2026-03-25（改善: ユニットテスト網羅性向上）

### 改善

- **ユニットテスト 36 件追加**: 各パーサーおよびユーティリティのホワイトボックステストを `#[cfg(test)]` モジュールとして各ソースファイルに追加。外部フィクスチャファイル不使用（XML 文字列リテラルで完結）。
  - `zip_util.rs`（12 件）: `make_rels_path`・`normalize_zip_path`（S-1 パストラバーサル防止を含む）・`parse_core_props`・`parse_rels`
  - `excel/xlsx_xml.rs`（10 件）: `col_str_to_num`・`parse_shared_strings`・`parse_strike_xf_indices`・`extract_chart_texts`
  - `word/docx.rs`（5 件）: `extract_tracked_deletions`・`extract_textboxes`・`extract_comments`
  - `excel/xls.rs`（4 件）: `col_num_to_letter` 境界値（単列・複列・三列・BA 境界）
  - `session.rs`（3 件）: ラウンドトリップ・ファイル不存在・不正 JSON
  - `powerpoint/pptx.rs`（2 件）: `slide_number`（通常・番号なし）

- **`parse_strike_xf_indices` テストの quick-xml 挙動修正**: `<font/>` 自己閉じ形式は `Event::Empty` を発火し `Event::End` を発火しないため `font_idx` インクリメントが行われない。テスト XML を `<font></font>` の明示的開閉形式に変更して意図どおりの検証を実現。

---

## 2026-03-24（リファクタリング: realtime_display 廃止）

### 削除

- **`realtime_display` フラグと `pending_results` バッファを廃止**: 一括表示モードは処理負荷削減を目的に導入したが実効性がなかったため削除。`SearchController::poll()` が `SearchMsg::Result` を受信したら直接 `results` に追加するよう簡略化。`AppState` の flush 分岐・UI チェックボックス・セッション保存キーをすべて除去。（`src/search_controller.rs`, `src/app.rs`, `src/session.rs`）

---

## 2026-03-24（改善: UI Progressive Disclosure レイアウト & UD カラー）

### 改善

- **入力パネルの Progressive Disclosure 再編**: 常時表示エリア（フォルダ・パターン・除外・対象種別）と折りたたみ「詳細設定」に分離。初見ユーザーへの情報量を削減しつつ、上級設定は展開すれば全利用可能。折りたたみ状態はセッション保存対象。（`src/app.rs`, `src/session.rs`）
- **「検索開始」ボタンを検索パターン行右端に移動**: プライマリアクションをメイン入力の直近に配置。テーマ対応の強調色（緑系）を付与。（`src/app.rs`）
- **「サブフォルダを検索する」を常時表示エリアに昇格**: 対象種別チェック群と同行に配置。（`src/app.rs`）
- **バックグラウンドモードのデフォルトを ON に変更**: 詳細設定内に移動したため、初期状態から CPU 優先度を保護するよう変更。（`src/app.rs`）
- **UD 対応カラーシステムへ統一**: ハードコードカラー（`Color32::from_gray(N)` / `from_rgb(...)` 計7箇所）を egui の意味的カラートークン（`weak_text_color()` / `strong_text_color()` / `warn_fg_color` / `hyperlink_color`）に置き換え。ダーク/ライト両テーマで正しく追従。（`src/app.rs`）
- **正規表現エラー表示のダークモード対応**: エラーフレームの背景色・文字色をテーマ別に分岐。（`src/app.rs`）
- **ステータスバーの警告色対応**: `⚠` で始まるメッセージを `warn_fg_color` で表示。（`src/app.rs`）
- **サマリーバーにアイコン追加**: `✔ ヒット N 件  📄 ファイル N 件` 形式で、色だけでなく記号でも識別可能に（UD 原則対応）。（`src/app.rs`）
- **初期ガイダンス文を更新**: 空状態で「Enter キーで検索できます」の案内を追加。（`src/app.rs`）

### テスト追加

- **`tests/session_migration.rs`**: 旧 JSON（`show_advanced` フィールドなし）の後方互換性テストを追加。

---

## 2026-03-24（リファクタリング: show_results_table 分割）

### 改善

- **`show_results_table` を4つのサブ関数に分割**: 367行に肥大化していた関数を責務ごとに分割。`show_filter_bar`（絞り込み入力・ドリルダウンボタン）/ `show_summary_bar`（統計サマリー）/ `show_pagination_bar`（ページネーションバー）/ `show_results_table_body`（TableBuilder 全体）を抽出。外側の `show_results_table` は計算・セル宣言・サブ関数呼び出し・後処理の骨格のみに。（`src/app.rs`）
- **`save_results_dialog` のフィルタロジック重複を解消**: 保存時にインライン実行していた `results.iter().filter(...).cloned()` を削除し、`cached_filtered_indices` から直接結果を構築するよう変更。フィルタロジックが `show_results_table` キャッシュ更新ブロックに完全一元化された。（`src/app.rs`）

---

## 2026-03-24（改善: UI応答速度改善）

### 機能追加

- **結果テーブルのページネーション**: 結果テーブルを 2,000 件単位のページに分割し、「◀ 前へ」「次へ ▶」ボタンでページ移動できるようにした。60,000 件規模でも UI 全体（スクロール・ボタンホバー）がスムーズに動作する。ページ変更時はスクロール位置を先頭にリセット。フィルタ/ソート変更・新規検索時はページ 1 に自動リセット。

### 改善

- **フィルタ/ソート結果のキャッシュ化**: 結果テーブルの絞り込み・ソート計算を dirty flag パターンでキャッシュ化した。キー（件数・フィルタ文字列・ソート列・昇順フラグ）が変化しないフレームでは再計算をスキップし、60,000件規模でも描画ループの負荷を大幅に削減。
- **スキップパネルの行仮想化**: エラー/対象外パネルを `ScrollArea+for` ループから `TableBuilder::rows()` による行仮想化に置き換えた。可視行のみ描画するため、対象外ファイルが大量でもスクロールがスムーズになる。
- **ソートのキー計算を Schwartzian transform に変更**: 毎フレーム発生していたソート時のキー計算（`to_lowercase()` / `parse()` 等）を事前キャッシュに置き換えた。60,000件ソート時のメモリアロケーションを O(n log n) 回から O(n) 回に削減（`src/app.rs`）。
- **ドリルダウン用ユニークパス計算をキャッシュ更新時のみ実行**: 毎フレーム発生していた `HashSet<PathBuf>` 構築を削除し、フィルタ変更時のみ計算するよう変更。描画ループで `cached_drilldown_files` を参照するだけに簡素化（`src/app.rs`）。
- **保存ボタンのラベル件数スキャンをキャッシュ済みインデックスの参照に変更**: 毎フレーム実行していた `results.iter().filter(...).count()` を削除し、すでにキャッシュ済みの `cached_filtered_indices.len()` を使用。描画ループのスキャン処理を完全に除去（`src/app.rs`）。

---

## 2026-03-23（改善: バックグラウンドモードのCPU使用率改善）

### 改善

- **バックグラウンドモード時のスレッド数自動制限**: `background_mode=true` かつスレッド数が「自動（0）」のとき、rayon スレッド数を論理コア数の半分（最小1）に制限するようにした。`SetThreadPriority(BELOW_NORMAL)` だけではCPU全コアを占有して他アプリに影響が出る問題を緩和。

### 変更内容

- `searcher.rs`: `ThreadPoolBuilder` 構築前に `num_threads` を算出。メインパス・フォールバックパスの両方で使用。
- `app.rs`: スレッド数スライダーの hover テキストにバックグラウンドモード時の挙動を追記。

---

## 2026-03-23（バグ修正: リテラル検索パターンのエスケープ処理）

### 修正

- **全角記号を含む検索パターンが正規表現エラーになるバグを修正**: `ignore_width`（全角半角を区別しない）モードで `（宛先` のように全角括弧を含むパターンを非正規表現モードで入力すると「無効な正規表現」エラーが表示される問題を修正。NFKC 正規化が `（` を `(` に変換した後に `regex::escape` が適用されていなかったことが原因。
- **PDF fuzzy whitespace × リテラル検索の二重エスケープを修正**: `pdf_fuzzy_whitespace=true` かつ非正規表現モードの場合に `build_fuzzy_pdf_pattern` がエスケープ済みパターンをさらにエスケープしていたバグを解消。

### 変更内容

- `build_pattern`（`matcher.rs`）に `use_regex: bool` 引数を追加。非正規表現モード時は正規化→エスケープ→コンパイルの正しい順序で処理する。
- `criteria.search_pattern` / `criteria.exclude_pattern` は常に生の入力値を格納する設計に統一。エスケープ処理を `app.rs` から `matcher.rs` 内部へ移動。
- `searcher.rs` が `criteria.use_regex` を `build_pattern` に伝搬するよう修正。

---

## 2026-03-22（全角正規化修正 & chardetng 導入バッチ）

### 修正

- **全角正規化の変換漏れを修正（`matcher.rs`）**: カタカナ ア行・全角 ASCII 記号・濁音/半濁音の変換漏れを解消。手動変換テーブル（約60行）を `unicode-normalization` 0.1 クレートの NFKC 正規化1行に置き換え。
  - 半角カタカナ→全角カタカナ方向で統一（テキスト・パターン双方を同じ NFKC で処理するため双方向マッチが成立）
  - 半角濁音2文字（ｶﾞ等）→全角1文字の 2:1 合成に対応: `NormalizedWithMap`（`char_map[正規化後charインデックス]=元テキストcharインデックス`）でハイライト位置を元テキストに逆引き
- **文字コード自動検出を chardetng に切り替え（`text.rs`）**: テキストファイルの文字コード自動検出を `chardetng` クレートに置き換え。EUC-JP 等の日本語エンコードの検出精度が向上。

### 変更内容

- `src/matcher.rs`: `normalize_pattern` / `normalize_text_with_map` を `unicode-normalization`（NFKC）ベースに書き換え。`NormalizedWithMap` 構造体を新設。
- `src/text.rs`: `decode_bytes` を `chardetng` ベースに切り替え。`BufReader` 経由の冗長な処理も削除。
- `Cargo.toml`: `unicode-normalization = "0.1"` / `chardetng = "0.1"` を追加。

---

## 2026-03-21（Phase 1 機能追加バッチ）

### 追加

- **フォルダ除外パターン**: 詳細設定に「フォルダ除外」入力欄を追加。グロブ構文（`*` など）・セミコロン区切り複数指定・大文字小文字同一視に対応。`backup;archive*;.git` のように指定すると該当サブフォルダとその配下を一括スキップ（`WalkDir::filter_entry` で子孫ごとプルーニング）。`exclude_folder_pattern` として JSON/セッション保存対象
- **日付範囲フィルタ**: 詳細設定に「更新日時」入力欄（下限・上限）を追加。`YYYY-MM-DD` 形式で入力し、OS メタデータの更新日時（mtime）で絞り込む。両端包含。空欄は制限なし。`SearchCriteria` は `Option<chrono::NaiveDate>`（`#[serde(skip)]`）、セッション保存は文字列形式で後方互換を保持
- **結果統計サマリー**: 検索完了後に絞り込みバー直下へ「ヒット N 件 (Excel N / Word N / PPT N / PDF N / テキスト N)  ファイル N 件」バーを表示。`SearchController::summary()` が HashSet でファイル重複除去・種別集計を担当
- **Excel セルアドレスコピー**: 結果テーブルの「場所」列で、Excel（xlsx/xlsm/xls）のセル行をクリックすると `シート名!セル番地`（例: `売上管理!B5`）をクリップボードにコピー。ホバーでコピー先アドレスをプレビュー表示。Excel の名前ボックスへのペーストで目的のセルへ即ジャンプ可能

---

## 2026-03-20（バックグラウンドモード & 設定値改善バッチ）

### 追加

- **バックグラウンドモード**: 詳細設定にチェックボックスを追加。ON 時に検索スレッドの CPU 優先度を `BELOW_NORMAL` に設定（外側スレッド + rayon ワーカー全台）。Teams・Chrome 等との併用時の操作感を改善。セッション保存なし（毎起動 OFF）
- **タイムアウトデフォルト値を 60 秒に変更**: NAS 環境での SMB ハングアップを考慮（`DEFAULT_SEARCH_TIMEOUT` 定数で一元管理）
- **スレッドスライダーにガイダンス追加**: ホバー時に「0 = CPUコア数に自動設定 / NASでは 2〜4 を推奨」を表示

---

## 2026-03-20（SearchController 抽出リファクタリング）

### 変更

- **`src/search_controller.rs` を新規作成**: 検索ライフサイクル管理を `AppState` から分離
  - egui に非依存の構造体として実装。`start()` / `cancel()` / `poll()` / `reset()` を公開
  - `AppState` から13フィールド（`is_searching` / `cancel_flag` / `receiver` / `progress_done` / `progress_total` / `results` / `pending_results` / `search_done` / `search_start_time` / `current_file` / `skipped_files` / `not_target_files` / `status_message`）を移管
  - `current_file` は生パスで保持（`shorten_path()` は UI 側 `show_progress_panel()` で呼ぶ）
  - `cancel()` は `cancel_flag` セットと `is_searching=false` のみ（`status_message` は AppState 側で設定）
- **`AppState` をスリム化**: 検索関連13フィールドを `pub search: SearchController` 1フィールドに集約
- **`AppState::poll_receiver()` を薄いラッパーに変更**: SearchMsg 処理は `search.poll()` に委譲。完了ステータス組み立て・CSV 通知回収のみを担当
- **`AppState::build_criteria()` を独立メソッドとして抽出**: UI フォーム → `SearchCriteria` のマッピングが一箇所に集約

### テスト

- **`tests/search_controller.rs` を新規作成**: 9テスト（egui 不要。バックグラウンドスレッドを実際に起動する統合テスト含む）

---

## 2026-03-20（監査対応バッチ）

### 変更

- **clippy 警告 12件修正** (`cargo clippy --fix`)
- **`build_highlight_job()` にコメント追加**: `\x01`/`\x02` マーカーが `【】` との衝突回避のための制御文字である旨を明記
- **README / userguide にセキュリティ注意書きを追記**: セッション JSON 共有時の `folder_path` 確認と非推奨パターン（ルートドライブ直指定・NTFS ジャンクション）を記載
- **ZIP bomb 二重防御を追加** (`zip_util.rs`): `entry.size()` ヘッダー値チェックに加え、実読み取り時も `take(MAX_ENTRY_BYTES)` で制限
- **`search_file` エラーパスを相対化** (`searcher.rs`): `strip_prefix` でルートからの相対パスに変換

---

## 2026-03-19（パーサー網羅性向上バッチ）

### 追加・変更

- **PPTX: H&Fプレースホルダーをラベル付きで検索対象に追加**
  - スライドマスター・レイアウトのフッター（`type="ftr"`）・ヘッダー（`type="hdr"`）形状テキストを `item_type="フッター"/"ヘッダー"` として識別
  - 従来は「スライドマスター テキスト」として埋もれていたH&Fテキストが明示的に区別可能に
  - 同テキストが「テキスト」ラベルで重複表示される問題も解消（分離抽出）
- **PPTX: `ppt/notesMasters/` および `ppt/handoutMasters/` を検索対象に追加**
  - ノートマスター・配布資料マスターのテキストが `sheet_or_section="ノートマスター"/"配布資料マスター"` で表示
- **Excel: `evenHeader/Footer`・`firstHeader/Footer` を検索対象に追加**
  - 従来は `oddHeader/Footer`（奇数ページ）のみだったH&F検索を偶数ページ・最初のページにも拡張
  - `item_type="ヘッダー(偶数ページ)"` / `"フッター(最初のページ)"` 等で識別可能
- **`app.rs` の deprecated API 修正**: `clamp_to_range` → `clamping(egui::SliderClamping::Always)` に更新

---

## 2026-03-17（改善バッチ）

### 追加・変更

- **対象外タブに理由列を追加**: バイナリ形式（拡張子）/ バイナリ形式（内容検出）/ 検索対象外の拡張子 を表示
- **`SearchMsg::NotTarget(String, String)` を追加**: `Skipped("対象外")` による文字列ルーティングを廃止し型安全に
- **BINARY_EXTS を精査・拡充**: `class`, `jar`, `war`, `ear`（Java）、`pyc`, `pyo`（Python）、`cab`, `msi`, `iso`, `bin`（システム）を追加。`svg` は削除（テキスト扱い）
- **並列検索スレッド数設定**: 詳細設定にスライダーを追加（0=自動〜CPU数）。`SearchCriteria.max_search_threads` に保存
- **検索中の repaint を 100ms 間隔に制限**: `request_repaint()` → `request_repaint_after(100ms)` による CPU使用率低減
- **保存完了ポップアップ**: 検索結果保存成功時にモーダルウィンドウで通知
- **「中断」→「キャンセル」に改称**
- **除外フィルタ・除外パターンをセミコロン区切りで複数指定可能に**: `backup*.txt;temp*.txt` のように複数指定可

---

## 2026-03-17

### セキュリティレビュー・ライセンス整備

- セキュリティレビュー実施（AV誤検知・ファイルロック・Temp展開・ZIP bomb・CSV injection・ReDoS・パストラバーサル）
  - 重大な脆弱性なし。既存の S-1〜S-7 対策が有効に機能していることを確認
  - `office_opener.rs` のプロセス起動・レジストリアクセスを S-8 としてドキュメント化
- `NOTICE` ファイル作成（OSS ライセンス表記義務への対応）
  - 依存クレート 18 件の著作権表記、NotoSansJP（SIL OFL 1.1）を記載
- ライセンス方針: MIT OR Apache-2.0 を採用予定（仮決定）

---

### リファクタリング: 冗長コード整理

- `criteria.rs`: `SearchCriteria` に `ignore_width()` メソッドを追加
  - `!criteria.distinguish_width` という二重否定が全検索関数に22箇所散在していた問題を解消
  - 全呼び出し元（searcher.rs / xlsx.rs / xls.rs / docx.rs / pptx.rs / text.rs / pdf.rs）を `criteria.ignore_width()` に統一
- `zip_util.rs`: `make_rels_path(entry_path: &str) -> String` を追加
  - xlsx.rs 2箇所・pptx.rs 1箇所のインライン `rsplitn(2, '/')` パターンを集約
- `xlsx.rs` / `pptx.rs`: `MatchResult` 構築に `add` クロージャを導入（docx.rs と統一）
  - xlsx.rs 7箇所、pptx.rs 6箇所の `fp.clone(), fname.clone()` 直接展開を解消
- `matcher.rs`: `prepare_pattern()` / `compile_regex()` 内部ヘルパーを追加
  - パターン長チェックと `RegexBuilder` 設定の重複を `build_pattern` / `build_fuzzy_pdf_pattern` 間で解消
- 全パーサー: `to_string_lossy().to_string()` → `to_string_lossy().into_owned()` に統一（10箇所）

---

### 機能追加: テキスト検索の未知拡張子対応

- `searcher.rs`: `BINARY_EXTS` 静的リスト（exe/dll/zip/png 等）を追加
- `searcher.rs`: `ALL_KNOWN_EXTS` 静的リスト（既知 Office フォーマット全種）を追加
- `searcher.rs`: `is_target_extension()` を2段階判定に拡張
  - 第1段階: 既知フォーマットとの一致（従来通り）
  - 第2段階: `target_text=true` かつ `BINARY_EXTS` / `ALL_KNOWN_EXTS` 非該当 → テキスト候補として収集
- `searcher.rs`: `search_file()` の `_` アームに NULLバイトチェックを実装
  - 先頭512バイトに `0u8` があれば `Err("バイナリファイル（テキスト検索対象外）")` を返してスキップ
  - NULLバイトなしであれば `search_text_file()` でテキスト検索
  - 結果: `.bat` `.java` `.ini` `Makefile` 等の未知拡張子ファイルが自動的にテキスト検索対象になる
- `app.rs`: 対象種別チェックボックスラベルを `"テキスト系 (.txt .csv .md .log … 未知拡張子も自動判定)"` に更新

### テスト整備: スキャンPDF判別のユニットテスト化

- `pdf.rs`: スキャン判別ロジックを `pub fn is_scan_pdf(text: &str) -> bool` に切り出し
  - `search_pdf_file()` 内の呼び出しを `is_scan_pdf(&text)` に置き換え
  - `#[cfg(test)] mod tests` に2ユニットテストを追加
    - `scan_pdf_detected_when_all_whitespace`: 空白のみ・空文字列で `true`
    - `scan_pdf_not_detected_when_has_content`: コンテンツありで `false`
- `tests/search_conditions.rs`: 未知拡張子対応の統合テスト3本を追加
  - `test_unknown_text_ext_bat_is_searched`: `.bat` がテキスト検索される
  - `test_binary_ext_exe_is_skipped`: `.exe` は BINARY_EXTS により対象外スキップ
  - `test_null_byte_file_is_skipped`: NULLバイト含む未知拡張子がバイナリスキップされる

---

## 2026-03-15

### 機能追加: 検索結果保存のフォルダ出力化

- `result.rs`: `save_csv()` を廃止し `save_results_to_folder()` に置き換え
  - `results.csv`（7列純粋 CSV）と `skipped.csv`（2列純粋 CSV、スキップ0件は非生成）をフォルダに分割出力
  - `flexible(true)` による混在セクション方式を廃止（AI 処理・プログラム処理の利便性向上）
- `session.rs`: 検索結果保存時に条件 JSON も同一フォルダに出力（`OfficeGrep_条件_YYYYMMDD_HHMM.json`）
- `app.rs`: `export_csv()` → `save_results_dialog()`。ファイル保存ダイアログ → フォルダ選択ダイアログに変更。完了メッセージにスキップ件数を表示
- `tests/csv_output.rs`: テストを新 API（`save_results_to_folder` + `TempDir`）に全面書き直し（9テスト）

### 機能追加: PDF 改善

- `pdf.rs`: スキャン PDF 判別を実装。テキスト抽出後に全文が空白のみであれば `Err("スキャンPDF（テキスト未検出）")` を返してスキップ一覧に表示
- `pdf.rs`: `pdf_fuzzy_whitespace` オプションで文字間空白を緩和した検索パターンを使用（`build_fuzzy_pdf_pattern()`）
- `criteria.rs` / `session.rs`: `pdf_fuzzy_whitespace: bool` フィールド追加

### 設計変更: ファイルサイズ上限デフォルト値

- `app.rs`: `max_file_size_mb_str` 初期値を `"0"`（無制限）→ `"50"` に変更
  - 内部の ZIP エントリ展開上限（`zip_util.rs` の 50 MB）と一致させ、ユーザー向け設定で制御できるように整合

### ドキュメント整理

- `ARCHITECTURE.md` と `CHANGELOG.md` を分離（設計情報 / 変更履歴）
- `docs/userguide.md` を更新:
  - 「CSV 出力」→「検索結果を保存」（フォルダ選択・3ファイル出力方式）
  - スキャン PDF・パスワード保護・古い日本語 PDF 文字化けの注意を追記
  - ファイルサイズ上限のデフォルト値（50 MB）を明記
  - `pdf_fuzzy_whitespace`（PDF: 文字間空白を無視）オプションを追記

---

## 2026-03-14

### 機能追加: UI レイアウト再設計（変更5）

- `app.rs`: TopBottomPanel（上部フォーム）→ SidePanel::left（左パネル）に変更
- CollapsingHeader 4セクション構造（検索条件・オプション・対象種別・詳細設定）
- 進捗バーを CentralPanel へ移動、⏹ 中断ボタンを進捗バー左端に配置
- ▶ ドリルダウンボタンを絞り込みバー左端に移動
- マッチハイライトを `build_highlight_job()` による LayoutJob 背景色方式に変更

### 機能追加: 自動テスト追加（変更4、計57テスト）

| テストファイル | 内容 | テスト数 |
|---|---|---|
| `tests/exclude_pattern.rs` | 除外パターン統合テスト（既存） | 5 |
| `tests/width_normalize.rs` | `distinguish_width` テキストファイル経由統合テスト | 5 |
| `tests/docx_parser.rs` | `extract_paragraphs`/`extract_table_cells` ユニットテスト（skip_strikethrough 含む） | 9 |
| `tests/pptx_parser.rs` | DrawingML `extract_paragraphs` ユニットテスト（sngStrike/dblStrike） | 8 |
| `tests/office_integration.rs` | メモリ上 ZIP で最小 OOXML を構築する統合テスト | 11 |

テスト用 OOXML ZIP 生成ヘルパー:
```rust
fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    // ZipWriter でメモリバッファに複数エントリを書き込み
    // → Vec<u8> を返す（search_*_file の引数として使用可能）
}
```

### 機能追加: 取り消し線テキストのスキップ（変更3）

- `criteria.rs` / `session.rs` / `app.rs`: `skip_strikethrough: bool` フィールド追加（UI チェックボックス）
- `word/docx.rs`: `extract_paragraphs` / `extract_table_cells` / `extract_textboxes` を run-level `<w:strike/>` パース対応に変更（`pub fn` に変更）
- `powerpoint/pptx.rs`: `extract_paragraphs` を DrawingML `<a:rPr strike="sngStrike/dblStrike">` 属性パース対応に変更（`pub fn` に変更）
- `excel/xlsx_xml.rs`:
  - `parse_shared_strings` — run-level `<strike/>` 追跡、`<si>` 開始時に `run_strike` リセット（キャリーオーバーバグ修正）
  - `parse_sheet_cells` — `strike_xf_indices: &HashSet<u32>` パラメータでセルスタイル取り消し線除外
  - `extract_drawing_texts` — `skip_strikethrough=true` のとき DrawingML run-level パースに切り替え
  - 新関数 `parse_strike_xf_indices(xml)` — `<fonts>/<font>/<strike/>` → `<cellXfs>/<xf>` の3段階参照チェーン
- `excel/xlsx.rs`: `xl/styles.xml` を読み込んで `strike_xf_indices` を構築、各パーサーに渡す

**バグ修正: `parse_shared_strings` の `run_strike` キャリーオーバー**
- 1つ目の `<si>` で `run_strike=true` のまま次の `<si>` に持ち越されるバグを修正
- `b"si" =>` ブランチに `run_strike = false` を追加

### 整理: 全角半角・SessionData 型整理（変更1・変更2）

- `ignore_width: bool` → `distinguish_width: bool`（意味を反転、初期値 `false`）
- `session.rs`: `max_file_size_mb_str: String` → `max_file_size_mb: u64`、`search_timeout_str: String` → `search_timeout_secs: u64`

---

## 2026-03-12

### バグ修正: コードレビュー対応

**xlsx.rs: H/F ループの重複登録バグ修正**
- `oddHeader`/`oddFooter` を各3回呼んで同一テキストを6件重複登録していたバグを修正
- ループを2ペア（ヘッダー/フッター各1回）に変更

**xlsx.rs: `comment_path` dead code 削除**
- rels アプローチ移行後も残存していた未使用計算ブロックを削除

**matcher.rs: `norm_chars` 未使用 Vec 削除**
- `Vec<char>` の不要なヒープアロケーション（毎マッチ呼び出しで発生）を除去

**text.rs: 不要な `BufReader` 除去**
- `decode_bytes()` が返す `String` に対して `BufReader` を経由していた冗長な処理を削除、`content.lines()` に直接変更

**zip_util.rs: `zip_names()` を統合**
- `docx.rs` / `pptx.rs` / `xlsx.rs` に重複していた `zip_names()` を `zip_util.rs` に統合

**xlsx_xml.rs: 属性キー比較を bytes 直接比較に変更**
- `std::str::from_utf8(...).to_string()` を経由していた比較を `attr.key.local_name().as_ref()` に変更

### 機能追加: 除外パターン + Office ファイルオープナー

**除外パターン機能**
- `SearchCriteria` / `SessionData` に `exclude_pattern: String` フィールド追加
- `searcher.rs`: 除外パターンから Regex をビルド、`results.retain()` でフィルタリング
- `app.rs`: 除外パターン入力欄を検索パターン直下に追加
- 統合テスト: `tests/exclude_pattern.rs`（5ケース）追加

**Office ファイルオープナー機能**
- `src/office_opener.rs` を新規作成。winreg でレジストリから Excel/PowerPoint のパスを解決してキャッシュ
- ファイル名列: 左クリック → 読み取り専用、右クリック → 編集可能で開く（Office ファイルのみ）
