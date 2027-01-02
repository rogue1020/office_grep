# OfficeGrep — パーサー別対応範囲

| フォーマット | パーサー | 対応コンテンツ |
|------------|---------|--------------|
| .xlsx / .xlsm / .xltx / .xltm | `excel/xlsx.rs` + `excel/xlsx_xml.rs` (quick-xml) | セル・シート名・H&F（ヘッダー/フッター、奇数/偶数/最初のページ）・コメント・図形/テキストボックス・非表示行列対応・取り消し線スキップ・数式テキスト（オプション）・条件付き書式ルール（オプション）・名前付き範囲/入力規則（オプション）・カスタムプロパティ・会社名/管理者・テーブル名・スライサー名・図形の代替テキスト・図形名 |
| .xls | `excel/xls.rs` (calamine) | 文字列セル・数値セル（格納値）・日付セル（日付の書き方。`ARCHITECTURE.md` DP-PARSER-14）・シート名のみ（図形/コメント/H&F 非対応） |
| .ods | `odf/ods.rs` (quick-xml) | セル（A1 記法）・シート名・コメント・図形/テキストボックス・取り消し線スキップ・非表示シート/行/列対応 |
| .docx / .docm / .dotx / .dotm | `word/docx.rs` (quick-xml) | 本文段落・表セル・テキストボックス・H&F・コメント・脚注/文末脚注・取り消し線スキップ・隠し文字（`w:vanish`）スキップ・カスタムプロパティ・会社名/管理者・グラフ・SmartArt(図表)・フィールドコード(HYPERLINK/XEのみ)・図形の代替テキスト・図形名・`word/glossary/`（文書パーツ） |
| .doc | `word/doc.rs` | **スタブ**（COM 未実装、常に `Err` を返しスキップ一覧に「未対応形式」と表示） |
| .odt | `odf/odt.rs` (quick-xml) | 本文段落・表セル・テキストボックス・コメント・脚注/文末脚注・取り消し線スキップ・隠しセクション（`text:section display="none"`）/隠し段落（`text:hidden-paragraph`）/隠しテキストフィールド（`text:hidden-text`）スキップ |
| .pptx / .ppsx / .pptm / .ppsm / .potx / .potm | `powerpoint/pptx.rs` (quick-xml) | スライド本文・発表者ノート・H&F（マスター/レイアウト）・ノートマスター・配布資料マスター・非表示スライド（`show="0"`）スキップ・カスタムプロパティ・会社名/管理者・SmartArt(図表)・コメント(レガシー/モダン2形式)・図形の代替テキスト・図形名・セクション名 |
| .ppt | `powerpoint/ppt.rs` | **スタブ**（COM 未実装、常に `Err` を返しスキップ一覧に「未対応形式」と表示） |
| .odp | `odf/odp.rs` (quick-xml) | スライド本文・ノート・コメント・マスタースライド（styles.xml）・取り消し線スキップ・非表示スライド対応（ページのスタイルの指定。`ARCHITECTURE.md` DP-XML-15） |
| .pdf | `pdf.rs` (pdf_oxide) | テキストベース PDF のみ。スキャン PDF はスキップ一覧に通知。一部ページの抽出失敗は読み飛ばして残りを検索（DP-PDF-4）。`pdf_fuzzy_whitespace`（既定 ON）有効時はページ単位でマッチし、抽出時に空白・改行で分断された語もヒットする。表領域の再出力（`extract_tables`）は無効化しているため、この経路での二重ヒットは起きない（いずれも仕組み・トレードオフ: `ARCHITECTURE.md` DP-PDF-1 / DP-PDF-2） |
| .txt / .md / .log / .csv | `text.rs` (chardetng + encoding_rs) | 行単位、UTF-8/UTF-16/Shift-JIS/EUC-JP 自動判定（UTF-16 の BOM がなく、UTF-8 として正しくないか ESC を含むファイルは chardetng で推定） |
| 未知拡張子 | `searcher.rs` → `text.rs` | 先頭 512バイト NULL チェック通過後にテキストとして検索（UTF-16 BOM 付きはチェックせず通す）。`BINARY_EXTS` 該当・NULL ありは対象外スキップ。表に載せる基準: `ARCHITECTURE.md` DP-PARSER-12 |

## 使用クレートと役割

| クレート | ライセンス | 役割 |
|---------|-----------|------|
| `quick-xml` | MIT | OOXML / ODF の SAX スタイル XML 解析。.xlsx / .docx / .pptx / .ods / .odt / .odp のすべての XML パーシングに使用 |
| `calamine` | MIT | `.xls`（Excel 97-2003 BIFF 形式）の読み込み。BIFF バイナリフォーマットの解析を委託。セル値・シート名の取り出しのみ使用 |
| `zip` | MIT | OOXML ファイル（.xlsx / .docx / .pptx）の ZIP アーカイブ展開。ZIP bomb 対策（展開サイズ上限）を `zip_util.rs` で実装 |
| `pdf_oxide` | MIT OR Apache-2.0 | PDF からのテキスト抽出。テキストレイヤーを持つ PDF のみ対応 |
| `chardetng` | Apache-2.0 OR MIT | テキストファイルのエンコーディング自動判定（Shift-JIS / EUC-JP 等） |
| `encoding_rs` | Apache-2.0 OR MIT AND BSD-3-Clause | 判定されたエンコーディングでのデコード |
| `regex` | Apache-2.0 OR MIT | 検索パターンのコンパイルと照合。`matcher.rs` でラップ |
| `rayon` | Apache-2.0 OR MIT | ファイル単位の並列検索処理（スレッドプール管理） |

## 制限事項

- `.doc` / `.ppt` は COM 自動化未実装。意図的な対象外（理由: `docs/KNOWN_LIMITATIONS.md`）。
- `.xls` は H&F・コメント・図形非対応（calamine が BIFF メタデータを公開していないため）。
- `.xls` は、セル数（空セルを含むブック全体の合計。数式の範囲は値とは別に数える）が 4,000 万を超えるとスキップする（`docs/KNOWN_LIMITATIONS.md`）。
- odt・ods・odp の取り消し線スキップは、文字の範囲と段落のスタイル、ods のセル（行・列の既定を含む）のスタイルが対象（仕組みと限界: `ARCHITECTURE.md` DP-XML-15）。
- docx・pptx・xlsx・ODF の XML が途中で壊れていたパートは、読めたところまでを検索し、警告にする。重要なパートが壊れたファイルは、ファイルごとスキップする（理由: `docs/KNOWN_LIMITATIONS.md`、仕組み: `ARCHITECTURE.md` DP-XML-9）。
- docx・pptx・xlsx のパートは、名前が通常と違っていても `_rels` の種類から探して検索する。pptx のスライド番号は、スライドの並び順（`p:sldIdLst`）の番号（探し方と限界: `ARCHITECTURE.md` DP-PARSER-18）。
- docx に本文のパート（`word/document.xml`）が無いときは、ヘッダー・コメントなど他のパートを検索し、警告にする（`ARCHITECTURE.md` DP-PARSER-16）。
- xlsx / docx / pptx の図形名・図形の代替テキストは、`mc:Fallback` の中を読まない（`mc:Choice` と同じ図形の二重ヒットを避ける）。「非表示…を除く」が ON のときは、`hidden` が付いた図形も除く。非表示にしたグループの中の図形と docx の変更履歴で削除された図形は対象外（仕組みと限界: `ARCHITECTURE.md` DP-XML-11）。
- docx の本文などの段落と表のセルは、`mc:Fallback` の内容が `mc:Choice` とすべて同じときだけ捨て、違うときは両方を検索する（仕組みと限界: `ARCHITECTURE.md` DP-XML-18）。
- 本文・属性の数値文字参照（`&#12354;`）は文字に戻して検索する。未定義の実体参照と、制御文字を指す参照は書かれたままの形で残す。CDATA の中身も検索する（`ARCHITECTURE.md` DP-XML-10）。
- docx・pptx・xlsx で、あるはずのない位置の要素（セルの中のセル、段落の中の段落など）は中身も検索せず、扱わない種類の要素の直下に書かれた文字も検索しない（仕組みと限界: `ARCHITECTURE.md` DP-XML-14）。
- xlsx で名前が空のシートは、場所の欄に `シート1` のように workbook.xml での順番を表示する。この代わりの名前は、シート名の検索の対象にしない（`ARCHITECTURE.md` DP-XLSX-9）。
- PDF はテキストベースのみ（スキャン PDF の扱いは上表参照）。一部ページの抽出に失敗した場合は読み飛ばして残りを検索し、読み飛ばしたページ番号をスキップ一覧に出す。壊れ方によっては空のページとして扱われ通知されない（`docs/KNOWN_LIMITATIONS.md`、仕組み: `ARCHITECTURE.md` DP-PDF-4）。
- xlsx の図形、グラフのタイトル、SmartArt、pptx のコメントは、段落ごとに照合する。取り消し線スキップは、グラフ、SmartArt、pptx のコメントには効かない（仕組みと限界: `ARCHITECTURE.md` DP-XML-16）。
- xlsx の H&F は書式コードを除き、左・中央・右の区画ごとに照合する（仕組みと未検証の限界: `ARCHITECTURE.md` DP-XLSX-5）。
- xlsx の数式・条件付き書式・名前付き範囲・入力規則検索は `include_formulas` オプションが ON のときのみ有効。`.xls` は非対応（calamine の制約）。条件付き書式・入力規則の場所列は `sqref` 形式（例: `A1:A10`）で表示され、1,000 文字を超えると中ほどが `…` になる（`docs/SECURITY.md` S-21）。
- docx のフィールドコード検索は HYPERLINK/XE のみ対象（TOC/PAGEREF/SEQ/REF 等と、`w:fldSimple` の形で書かれたものは対象外）。詳細: `ARCHITECTURE.md`「DOCX（docx.rs）」。
- pptx のコメント検索（レガシー/モダン2形式）は実 Office ファイルでのパート名検証が未実施（理由: `docs/KNOWN_LIMITATIONS.md`）。
- `.xlsb`（Excel バイナリブック）は中身が BIFF12 バイナリのため非対応（理由: `docs/KNOWN_LIMITATIONS.md`）。
- xlsx のスライサー名・odt の隠しセクション/隠し段落/隠しテキストフィールド・図形代替テキスト（xlsx/docx/pptx 共通）は実 Office/LibreOffice ファイルでの検証が未実施（理由・詳細: `docs/KNOWN_LIMITATIONS.md`）。xlsx のテーブル名・pptx のセクション名・docx の `word/glossary/` は実ファイル検証済み（詳細: `docs/KNOWN_LIMITATIONS.md`）。
- xlsx の `pivotCache` は対象外（理由: `docs/KNOWN_LIMITATIONS.md`）。
- xlsx のインライン文字列（`t="inlineStr"`）は書式付きの複数 run を1セル1エントリに連結して返す（sharedStrings が `</si>` で連結するのと同じ粒度）。run 単位の取り消し線（`<rPr><strike/>`）も `skip_strikethrough` の対象。実ファイルでの inlineStr 出現頻度は未検証。
- xlsx のふりがな（`<rPh>`）は検索対象外（sharedStrings / inlineStr 共通）。対象外にしたのは、連結すると表示テキストが壊れ、本文と読みをまたぐ誤マッチ（`"経費ケイヒ"` に対する `"費ケ"`）が起きるためだ（判断根拠: `ARCHITECTURE.md` DP-XLSX-4）。読み（例: 「経費」に対する「ケイヒ」）では検索できないが、本文では検索できる。実 Excel ファイルでの `<rPh>` 出力形式の検証は未実施。
