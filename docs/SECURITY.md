# OfficeGrep — セキュリティ制約

新しい制約を追加した場合は S-N を採番してここに記録する。

| コード | 場所 | 内容 |
|--------|------|------|
| S-1 | `zip_util.rs: normalize_zip_path()` | `..` トラバーサル防止（pop() 前に空チェック） |
| S-2 | `zip_util.rs: read_zip_entry_result()`（上限注入版 `..._with_limit()`） | ZIP bomb 対策: 展開サイズ 50MB 上限（ヘッダー宣言値と実読み取り量の二重防御。詳細: `ARCHITECTURE.md` DP-PARSER-11）。上限を超えたパートは読まず、スキップ一覧に理由を載せる（`PartFailures`。`ARCHITECTURE.md` DP-PARSER-16） |
| S-3 | `result.rs: sanitize_csv()` | CSV フォーミュラインジェクション対策（先頭が `=+-@`・全角の `＝＋－＠`・タブ・CR・LF の値にシングルクォートを付ける）。結果 CSV の文字列列（ファイルパス・ファイル名・シート/セクション・場所・ヒットした語・該当箇所・完全な値）とスキップ一覧 CSV の両列に適用。スキップ一覧のパスはフルパスにした後の値を消毒する。ファイル名は第三者が自由に付けられるためパス系の列も対象 |
| S-4 | `matcher.rs: build_pattern()` / `build_combined_pattern()` | ReDoS 対策: パターン長 1000文字（パターン 1 本ごと。バイト数ではなく文字数で数える）・コンパイル後の正規表現サイズ 10MB 上限（regex の `size_limit`。最悪の照合時間はこの大きさにも依存する（regex のドキュメントでは O(m * n)）ので、時間の歯止めも兼ねる。`file_not_contains` は結合後の 1 本にも適用） |
| S-5 | `opc.rs: Package::locate()`（`xlsx.rs` / `docx.rs` / `pptx.rs` の rels 解決） | 各形式の期待ディレクトリ（`xl/` / `word/` / `ppt/`）外へのパスを拒否（rels 経由の任意パス読み取り防止）。種類でパートと分かる参照を拒否したときは、スキップ一覧に理由を載せる。文書のプロパティだけはフォルダを問わない（`ARCHITECTURE.md` DP-PARSER-18） |
| S-6 | `searcher.rs: files.retain()` | ファイルサイズ上限（OS メタデータで判定し、本体は読まない。上限超過の未知拡張子ファイルに限り、対象外の理由を決めるため先頭 512 バイトだけ読む: `ARCHITECTURE.md` DP-PARSER-12） |
| S-7 | `searcher.rs: check_filter_lengths()` | ファイル名フィルタ・除外ファイル・フォルダ除外（S-12）・ファイル除外パターンは、欄ごとに 200文字まで（バイト数ではなく文字数で数える）。グロブと正規表現のコンパイル、フォルダの列挙より前に調べ、超えたら検索しない。無効パターンはエラー通知して続行 |
| S-8 | `office_opener.rs` | AV誤検知リスク: `process::Command` で excel.exe/POWERPNT.EXE を直接起動（シェル経由でない）+ HKLM レジストリ読み取り専用アクセス。ファイルのパスは絶対パスにして渡す（`/dir/a.xlsx` のように `/` で始まる引数が、起動スイッチとして解釈されないようにするため）。`windows` クレートはコメントアウトで回避済み |
| S-9 | `app.rs: start_search()` / `folder_check.rs: leads_to_network()` / `shell_open.rs: checked_path()` | UNC パス拒否: `\\server\share` および `//server/share` 形式を検索開始前に拒否。先頭 2 文字が `\` か `/` であれば、`\/server/share` のような区切りの混在も拒否する。NT 名前空間の接頭辞 `\??\` で始まるパス（`\??\UNC\server\share` など）も、UNC かどうかを解析せずに拒否する（SMB 認証によるNTLMハッシュ漏洩防止）。ファイル・フォルダを開くときも、ドライブ文字で始まらないパスは断る |
| S-10 | `app.rs: apply_session()` | JSON ロード後に `max_search_threads` を CPU 数上限でクランプ（過大値による rayon プール枯渇防止） |
| S-11 | `app_logic.rs: build_criteria()` | `max_file_size_mb` / `search_timeout_secs` のパース失敗時フォールバックを安全なデフォルト値（50MB / 60秒）に設定し、上限（10240MB / 86400秒）でクランプ（フェイルオープン防止） |
| S-12 | `searcher.rs: check_filter_lengths()` | `exclude_folder_pattern` を S-7 の長さ上限チェック（200文字）に追加 |
| S-13 | `searcher.rs: search_file()` | 未知拡張子のバイナリ判定を `fs::read`（全体読み込み）から先頭 512 バイトのみの `File::read` に変更（メモリ枯渇防止） |
| S-14 | `searcher.rs: walk_folder()` / `has_link_below()` / `folder_check.rs: leads_to_network()` / `result.rs: reject_link_targets()` | シンボリックリンク・ジャンクションを経由した S-9 の迂回と、検索フォルダの外の読み書きを防ぐ。検索ルート配下のリンクは追跡せず、対象外として通知する。末尾が `.` か空白の名前と予約名は開かない。検索ルート自体か途中がリンクのときは、行き先がローカルだと確かめられた場合だけ検索する。ドリルダウンの前にも、リンクに差し替わっていないかを調べ、確認できないファイルは読まない。結果の保存では、付随ファイルがリンクか、リンクかどうかを確認できないなら、何も書かない。調べてから開くまでの間の差し替えは防げない。シンボリックリンクは、開発者モードの PC では管理者権限なしで作れる（`ARCHITECTURE.md` DP-PARSER-13・DP-PARSER-17） |
| S-15 | `results_view.rs: open_file()` / `app_logic.rs: is_executable_file()` / `shell_open.rs: open_path()` | 実行系ファイル（`.bat` `.cmd` `.ps1` `.vbs` `.js` `.exe` `.lnk` など）は、結果のダブルクリック・Enter・詳細ペインの「ファイルを開く」で OS の関連付けに渡さず、親フォルダを開く（他人から受け取ったフォルダの検索結果から意図せず実行される事故の防止）。末尾の `.` と空白は Windows が無視するため取り除いて判定する。外部のホストに接続しうる再生リスト（`.m3u` `.asx` など）、外部データを取り込む種類（`.odc` `.dqy` など）、アプリや更新プログラムを導入する種類（`.msix` `.msu` など）と、拡張子が CLSID の形の名前（`報告書.{645FF040-…}` のように、波括弧の中が 16 進数と `-` だけのもの。Windows が CLSID をファイルの種類として扱う場合に備えた予防で、実際の動作は未確認）も同じ扱いにする。拡張子の一覧は `app_logic.rs` の `EXECUTABLE_EXTENSIONS`（網羅的ではない。関連付け次第で実行されうる種類が増えたら追記する）。`README` やフォルダ `docs` を開くときに、隣の `README.bat` / `docs.bat` が代わりに起動しないよう、パスの文字列ではなく PIDL を渡して開く（`shell_open.rs`。`ARCHITECTURE.md` DP-UI-14） |
| S-16 | `odf/mod.rs: push_spaces()` | ODF の空白要素 `<text:s text:c="N"/>` から展開する空白は、1 要素あたり 100 個まで（数十バイトの要素に巨大な個数を指定してメモリを使い切る攻撃への対策。`ARCHITECTURE.md` DP-XML-12） |
| S-17 | `xlsx.rs: MAX_SHARED_HIT_BYTES` | xlsx の共有文字列を参照するセルのヒットは、文字列の合計が 1 ファイル 256MB まで。超えた分は結果から省き、スキップ一覧に理由を載せる（長い共有文字列 1 つを多数のセルから参照してメモリを使い切る攻撃への対策。`ARCHITECTURE.md` DP-XLSX-8） |
| S-18 | `xml_util.rs: MAX_XML_DEPTH` | OOXML・ODF の XML の要素の入れ子は 10,000 段まで。超えたら読むのをやめ、スキップ一覧に理由を載せる（パーサーは入れ子ごとに状態を退避するので、深い入れ子でメモリを使い切る攻撃への対策。`ARCHITECTURE.md` DP-XML-13） |
| S-19 | `session.rs: load_session()` / `to_session_json()`、`searcher.rs: check_pattern_limits()` | 第三者が作ったセッション JSON で固まったり、メモリを使い切ったりする攻撃への対策。ファイルは 1 MiB まで（読み込むバイト数で止める）、文字列の欄は 100,000 文字まで。検索パターン・除外パターン・ファイル除外パターンは 1,000 語までで、正規表現を作る前に調べる（画面からの入力にも適用。ファイル除外パターンは S-7 の 200 文字のほうが先に効く）。読み込みエラーと詳細条件のエラーに出す入力値は 200 文字で切る。サイズ上限かタイムアウトが 0（無制限）のファイルは読み込むが、状態欄で知らせる。`ARCHITECTURE.md` DP-SESSION-5 |
| S-20 | `zip_util.rs: MAX_REASON_CHARS`、`xml_util.rs: MAX_SYNTAX_ERROR_CHARS`、`searcher.rs: MAX_LISTED_REASON_CHARS` | 読めなかったパートの理由は 1 件 500 文字、XML の構文エラーの文言は 200 文字、スキップ一覧・対象外一覧に載せる理由は 3,000 文字まで。超えたら中ほどを `…` に置き換える（パート名・シート名・要素名を長くしたファイルで、理由の文字列がメモリを使い切る攻撃への対策。`ARCHITECTURE.md` DP-PARSER-16） |
| S-21 | `zip_util.rs: MAX_NAME_CHARS`、`xlsx_xml.rs: MAX_CELL_ADDRESS_LEN` / `MAX_SQREF_CHARS` | xlsx・ods・odt の結果の「シート/セクション」と「場所」の列に出すシート名・表名・コメントの番地は 255 文字、xlsx の条件付き書式と入力規則の範囲は 1,000 文字まで。超えたら中ほどを `…` に置き換える。xlsx のセルの番地は 20 文字までで、超えたら番地が無いセルとして扱う（長い名前や番地がヒットの数だけ複製され、メモリを使い切る攻撃への対策。1 ファイルのヒットの合計は抑えない。`ARCHITECTURE.md` DP-PARSER-19） |

**注:** S-4/S-7/S-9/S-11/S-12 と S-19 の語数の上限は検索実行時に `SearchCriteria` を構築する経路（`build_criteria()` / `start_search()`）で適用され、値の入力元（フォーム直接入力かセッション JSON 読み込みか）を区別しない。S-10（`max_search_threads` のクランプ）はこれらと異なり `apply_session()`（セッション JSON 読み込み時点）でのみ適用される。S-19 のファイルの大きさと欄の長さは、読み込む時点と保存する時点で調べる。詳細: `docs/KNOWN_LIMITATIONS.md`「セッション JSON 読み込み時の値は検索実行時のガード・読み込み時点のクランプに依存する」。
