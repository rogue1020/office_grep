//! GIF v2.3 実ファイルスモークテスト
//! `tests/fixtures/GIF/` 配下の実Officeファイルを使い、
//! パーサーがエラーなく動作することを確認する。
//!
//! 実行方法:
//!   cargo test --test integration -- --ignored gif_realworld::

use std::path::{Path, PathBuf};

use office_grep::criteria::SearchCriteria;
use office_grep::excel::xlsx::search_xlsx_file;
use office_grep::matcher::build_pattern;
use office_grep::pdf::search_pdf_file;
use office_grep::powerpoint::pptx::search_pptx_file;
use office_grep::result::ItemType;
use office_grep::word::docx::search_docx_file;

const GIF_DIR: &str = "tests/fixtures/GIF";

fn gif_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(GIF_DIR)
}

/// `dir` 以下を再帰走査して拡張子が `ext` のファイルを収集する。
/// ディレクトリが存在しない場合は空 Vec を返す。
fn collect_files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(collect_files(&path, ext));
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            files.push(path);
        }
    }
    files
}

fn base_criteria() -> SearchCriteria {
    SearchCriteria {
        // exclude_hidden はデフォルト false（＝非表示シート・行・列も検索対象）
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        search_timeout_secs: 30,
        ..Default::default()
    }
}

fn base_pattern() -> regex::Regex {
    build_pattern("の", false, true, false).unwrap()
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_docx() {
    let pattern = base_pattern();
    let criteria = base_criteria();
    let files = collect_files(&gif_dir(), "docx");
    assert!(!files.is_empty(), "{} に docx が見つからない", GIF_DIR);
    for path in &files {
        let result = search_docx_file(path, &criteria, &pattern);
        assert!(result.is_ok(), "解析に失敗: {}", path.display());
    }
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_xlsx() {
    let pattern = base_pattern();
    let criteria = base_criteria();
    let files = collect_files(&gif_dir(), "xlsx");
    assert!(!files.is_empty(), "{} に xlsx が見つからない", GIF_DIR);
    for path in &files {
        let result = search_xlsx_file(path, &criteria, &pattern);
        assert!(result.is_ok(), "解析に失敗: {}", path.display());
    }
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_pptx() {
    let pattern = base_pattern();
    let criteria = base_criteria();
    let files = collect_files(&gif_dir(), "pptx");
    assert!(!files.is_empty(), "{} に pptx が見つからない", GIF_DIR);
    for path in &files {
        let result = search_pptx_file(path, &criteria, &pattern);
        assert!(result.is_ok(), "解析に失敗: {}", path.display());
    }
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_japanese_pdf_with_embedded_fonts_is_not_misdetected_as_scanned() {
    let criteria = base_criteria();
    let pattern = build_pattern("他", false, true, false).unwrap();
    let path = gif_dir()
        .join("451_実装データモデル_行政")
        .join("451-2-1_証明・通知データモデル_クラス図.pdf");
    match search_pdf_file(&path, &criteria, &pattern) {
        Ok(matches) => assert!(
            !matches.is_empty(),
            "「他」がヒットしなかった: {}",
            path.display()
        ),
        Err(e) => panic!(
            "スキャンPDFと誤判定された（実際はテキストベースPDF）: {} — {}",
            path.display(),
            e
        ),
    }
}

/// 実PDFで、抽出時に別行へ分断された語がページ単位マッチで拾えることを確認する。
///
/// 合成フィクスチャだけでは「実ファイルでも同じ分断が起きるか」を保証できないため、
/// pdf_oxide が実際に別行として出力する箇所を対象にする。
/// このファイルの extract_text() は "ad:宛先" と "ad:申請日" を別行に分割する。
///
/// 注意: 検索語は pdf_oxide 0.3.77 時点の行分割結果から導出している。
/// クレート更新で行分割が変わると `found_off.is_empty()` 側が先に落ちる。
/// その場合は `PdfDocument::extract_text(page)` の出力を行ごとに出力して
/// 隣接する2行を確認し、検索語を取り直すこと（pdf_oxide を dev-dependencies に
/// 一時追加する必要がある）。
#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_real_pdf_fuzzy_matches_a_word_split_across_lines() {
    let path = gif_dir()
        .join("451_実装データモデル_行政")
        .join("451-1-1_申請（個人）データモデル_クラス図.pdf");
    // 抽出結果で改行を挟む2語をつなげた検索語
    let needle = "宛先ad:申請日";

    // fuzzy OFF: 行単位マッチのため見つからない（＝このテストが機能を弁別している証拠）
    let off = SearchCriteria {
        search_pattern: needle.to_string(),
        ..base_criteria()
    };
    let pattern = build_pattern(needle, false, false, true).unwrap();
    let found_off = search_pdf_file(&path, &off, &pattern).unwrap();
    assert!(
        found_off.is_empty(),
        "fuzzy OFF でヒットしてしまった（テストが弁別していない）: {found_off:?}"
    );

    // fuzzy ON: 改行を跨いでヒットする
    // DP-PDF-5 対応により search_pdf_file/search_pdf_text は pattern 引数をそのまま使うので、
    // fuzzy 変換（文字間 \s* 挿入）は呼び出し側でここで行う
    // （実際の呼び出し経路である searcher.rs::compile_patterns と同じ構築方法）。
    let on = SearchCriteria {
        pdf_fuzzy_whitespace: true,
        ..off
    };
    let fuzzy_pattern =
        office_grep::matcher::build_fuzzy_pdf_pattern(needle, false, false, true).unwrap();
    let found_on = search_pdf_file(&path, &on, &fuzzy_pattern).unwrap();
    assert!(
        !found_on.is_empty(),
        "fuzzy ON で行を跨ぐ語がヒットしなかった: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_pdf() {
    let pattern = base_pattern();
    let criteria = base_criteria();
    let files = collect_files(&gif_dir(), "pdf");
    assert!(!files.is_empty(), "{} に pdf が見つからない", GIF_DIR);
    for path in &files {
        let result = search_pdf_file(path, &criteria, &pattern);
        match &result {
            Ok(_) => {}
            Err(e) if e.contains("スキャンPDF") => {} // スキャンPDFは合格扱い
            Err(e) => panic!("解析に失敗: {} — {}", path.display(), e),
        }
    }
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_pptx_smartart_is_searchable() {
    // 引き継ぎ資料 (2026-08-01) で「Federal Data Strategy」が
    // ppt/diagrams/drawing3.xml のみに存在し 0 件ヒットだったことを実証済みのファイル。
    // SmartArt 対応後は ItemType::Diagram としてヒットするはず。
    let criteria = base_criteria();
    let pattern = build_pattern("Federal Data Strategy", false, true, false).unwrap();
    let path = gif_dir().join("410_全体説明").join("411_GIF説明資料.pptx");
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.iter().any(|r| r.item_type == ItemType::Diagram),
        "SmartArt (ppt/diagrams/data*.xml) 経由のヒットが1件も無い: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_docx_smartart_is_searchable() {
    // word/diagrams/data1.xml に「調達内容」を含むが、
    // SmartArt 未対応時代は word/diagrams/ が一度も開かれていなかったファイル。
    let criteria = base_criteria();
    let pattern = build_pattern("調達内容", false, true, false).unwrap();
    let path = gif_dir()
        .join("451_実装データモデル_行政")
        .join("docx")
        .join("451-8_実装データモデル_調達.docx");
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.iter().any(|r| r.item_type == ItemType::Diagram),
        "SmartArt (word/diagrams/data*.xml) 経由のヒットが1件も無い: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_smoke_docx_pagerefs_are_not_indexed_as_field_code() {
    // fixture の word/document.xml には PAGEREF フィールドコードが45件存在する
    // （29ファイル全体の集計では661件、HYPERLINK/XE は0件）。
    // HYPERLINK/XE 以外は対象外のはずなので、"PAGEREF" で検索しても
    // ItemType::FieldCode のヒットが出てはならない。
    let criteria = base_criteria();
    let pattern = build_pattern("PAGEREF", false, true, false).unwrap();
    let path = gif_dir()
        .join("430_コアデータモデル")
        .join("docx")
        .join("430_コアデータモデル全体概要.docx");
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.iter().all(|r| r.item_type != ItemType::FieldCode),
        "PAGEREF フィールドコードが FieldCode としてヒットしてしまっている（ノイズ除外が壊れている）: {}",
        path.display()
    );
}

// ─── 図形名（ShapeName）・代替テキスト（AltText）実ファイル検証 ───

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_pptx_shape_name_flowchart_is_searchable() {
    // ppt/slides/slideN.xml の <p:cNvPr name="..."> には
    // "フローチャート: 判断 44" のような既定名が複数存在する
    // （prst="flowChartDecision" 等の図形。名前に種類が含まれる）。
    let criteria = base_criteria();
    let pattern = build_pattern("フローチャート", false, true, false).unwrap();
    let path = gif_dir().join("410_全体説明").join("411_GIF説明資料.pptx");
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    let shape_name_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::ShapeName)
        .collect();
    assert!(
        !shape_name_hits.is_empty(),
        "「フローチャート」を含む図形名が1件もヒットしなかった: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_pptx_alt_text_is_searchable() {
    // p:cNvPr descr="...自動的に生成された説明" が複数スライドに存在する
    // （Office の画像自動代替テキスト機能による生成）。
    // 既存の代替テキスト検索（AltText）が実ファイルで機能するかの初検証。
    let criteria = base_criteria();
    let pattern = build_pattern("自動的に生成された説明", false, true, false).unwrap();
    let path = gif_dir().join("410_全体説明").join("411_GIF説明資料.pptx");
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    let alt_text_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::AltText)
        .collect();
    assert!(
        !alt_text_hits.is_empty(),
        "「自動的に生成された説明」を含む代替テキストが1件もヒットしなかった: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_docx_alt_text_is_searchable() {
    // wp:docPr descr="...自動的に生成された説明" が存在する
    // （画像の自動代替テキスト）。docx の AltText 実ファイル検証。
    let criteria = base_criteria();
    let pattern = build_pattern("自動的に生成された説明", false, true, false).unwrap();
    let path = gif_dir()
        .join("453_実装データモデル_金融")
        .join("docx")
        .join("453-1_実装データモデル_金融.docx");
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    let alt_text_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::AltText)
        .collect();
    assert!(
        !alt_text_hits.is_empty(),
        "「自動的に生成された説明」を含む代替テキストが1件もヒットしなかった: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_xlsx_shape_name_is_searchable() {
    // xl/drawings/drawingN.xml の <xdr:cNvPr name="図 9"> 等、
    // 既定名に "図" を含む図形が複数存在する。
    let criteria = base_criteria();
    let pattern = build_pattern("図", false, true, false).unwrap();
    let path = gif_dir()
        .join("430_コアデータモデル")
        .join("438_コアデータモデル_DMD.xlsx");
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let shape_name_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::ShapeName)
        .collect();
    assert!(
        !shape_name_hits.is_empty(),
        "「図」を含む図形名が1件もヒットしなかった: {}",
        path.display()
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_xlsx_japanese_builtin_date_format_is_searched_as_a_date() {
    // 日本語版 Excel が numFmt を書かずに numFmtId="31"（yyyy"年"m"月"d"日"）で参照する
    // B1 のセル（格納値 43552 = 2019/3/28）
    let criteria = base_criteria();
    let path = gif_dir()
        .join("451_実装データモデル_行政")
        .join("451-8-1_別表各種調達標準の比較.xlsx");
    let pattern = build_pattern("2019年3月28日", false, false, false).unwrap();
    let hits: Vec<_> = search_xlsx_file(&path, &criteria, &pattern)
        .unwrap()
        .into_iter()
        .filter(|r| r.location == "B1")
        .collect();
    assert!(!hits.is_empty(), "B1 の日付が年月日でヒットしなかった");
    assert!(hits.iter().all(|r| r.full_value == "2019年3月28日"));

    let serial = build_pattern("43552", false, false, false).unwrap();
    let serial_hits = search_xlsx_file(&path, &criteria, &serial).unwrap();
    assert!(
        serial_hits.iter().all(|r| r.location != "B1"),
        "日付のセルがシリアル値でヒットした"
    );
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_xlsx_header_hides_formatting_codes_and_names_its_section() {
    // Excel が書いた `&L&28GIFコアデータモデル　&A`（左区画・フォントサイズ 28・シート名）
    let criteria = base_criteria();
    let pattern = build_pattern("GIFコアデータモデル", false, false, false).unwrap();
    let path = gif_dir()
        .join("430_コアデータモデル")
        .join("438_コアデータモデル_DMD.xlsx");
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let hf: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::HeaderFooter)
        .collect();
    assert!(!hf.is_empty(), "ヘッダーが1件もヒットしなかった");
    for r in hf {
        assert_eq!(r.location, "ヘッダー(左)");
        assert!(
            r.full_value.starts_with("GIFコアデータモデル　&[シート名]"),
            "書式コードが残っている: {:?}",
            r.full_value
        );
    }
}

#[test]
#[ignore = "requires GIF-2.3 test data"]
fn gif_docx_shape_name_is_searchable() {
    // word/document.xml の <wp:docPr id="5" name="図 5"> 等、
    // 既定名に "図" を含む図形が複数存在する。
    // docx は属性の持ち主が docPr（xlsx/pptx の cNvPr とは経路が異なる）。
    let criteria = base_criteria();
    let pattern = build_pattern("図", false, true, false).unwrap();
    let path = gif_dir()
        .join("453_実装データモデル_金融")
        .join("docx")
        .join("453-1_実装データモデル_金融.docx");
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    let shape_name_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::ShapeName)
        .collect();
    assert!(
        !shape_name_hits.is_empty(),
        "「図」を含む図形名が1件もヒットしなかった: {}",
        path.display()
    );
}
