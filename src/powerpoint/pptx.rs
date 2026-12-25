use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::path::Path;
use zip::ZipArchive;

use crate::criteria::SearchCriteria;
use crate::matcher::{MATCH_CONTEXT_CHARS, highlight_match};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{
    DmlRunState, TextBuffer, Truncated, XmlParseHandler, XmlTruncated, collect_attr_values,
    collect_shape_attr_values, collect_tag_texts, concat_partial, extract_chart_texts,
    extract_diagram_texts, finish, map_partial, run_xml_loop,
};
use crate::zip_util::{
    PartFailures, make_rels_path, normalize_zip_path, parse_rels, read_doc_props, zip_names,
};

/// pptx コメントパート（レガシー `ppt/comments/*.xml`・モダン `ppt/commentThreads/*.xml`
/// のいずれか）からコメント本文を抽出する。
/// レガシーは `<p:text>` 直下、モダンは `<txBody>` 内の `<a:t>`
/// （`<replyLst>` 内の返信も同じ `txBody` 構造のため自動的に含まれる）。
/// どちらの形式かを事前判定する必要はなく、該当しないタグは空で返るため両対応で安全。
pub(crate) fn extract_pptx_comment_texts(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let texts = concat_partial(collect_tag_texts(xml, "text"), collect_tag_texts(xml, "t"));
    map_partial(texts, |v| v.into_iter().filter(|s| !s.is_empty()).collect())
}

/// `<p:ph>` 要素の `type` 属性値を取り出す。
/// 属性がない場合は `None` を返す。
fn ph_type_of(e: &quick_xml::events::BytesStart) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "type")
        .map(|a| a.value.into_owned())
}

// ─── extract_paragraphs ───────────────────────────────────────────────────

// 状態遷移:
// <a:p>          → in_para=true, para_buf.clear()
//   <a:br>       → para_buf に "\n" を追加
//   <a:r>/<a:t>  → DmlRunState が管理（in_t, run_strike）
//   text          → run.in_t のとき DmlRunState に蓄積
// </a:p>         → para_buf を paragraphs に push して in_para=false
struct ParagraphHandler {
    skip_strikethrough: bool,
    paragraphs: Vec<String>,
    in_para: bool,
    run: DmlRunState,
    para_buf: TextBuffer,
}

impl XmlParseHandler for ParagraphHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "p" => {
                self.in_para = true;
                self.para_buf.clear();
            }
            "br" if self.in_para => {
                self.para_buf.push("\n");
            }
            _ => {
                self.run.on_start(e, self.in_para);
            }
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        // Start と同一の処理（元コードは Start | Empty を統一処理）
        self.on_start(e);
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "p" if self.in_para => {
                if let Some(para) = self.para_buf.take() {
                    self.paragraphs.push(para);
                }
                self.in_para = false;
            }
            _ => {
                if let Some(t) = self.run.on_end(e, self.skip_strikethrough) {
                    self.para_buf.push(&t);
                }
            }
        }
    }
}

/// PPTX スライド／ノート XML からテキスト段落を抽出する
/// <a:p> 単位で <a:t> を run-level で連結して返す
/// skip_strikethrough=true のとき <a:rPr strike="sngStrike/dblStrike"> を持つ run を除外する
pub fn extract_paragraphs(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = ParagraphHandler {
        skip_strikethrough,
        paragraphs: Vec::new(),
        in_para: false,
        run: DmlRunState::default(),
        para_buf: TextBuffer::default(),
    };
    finish(run_xml_loop(xml, &mut handler), handler.paragraphs)
}

// ─── extract_hf_placeholders ──────────────────────────────────────────────

// 状態遷移:
// <p:sp>         → in_sp=true, hf_label=None, sp_buf.clear()
//   <p:ph>       → type="ftr" → hf_label=Footer
//                  type="hdr" → hf_label=Header
//                  それ以外   → hf_label=None
//   <a:r>/<a:t>  → DmlRunState が管理
//   text          → run.in_t のとき DmlRunState に蓄積
// </p:sp>        → hf_label が Some のとき results に push
struct HfPlaceholderHandler {
    skip_strikethrough: bool,
    results: Vec<(ItemType, String)>,
    in_sp: bool,
    hf_label: Option<ItemType>,
    run: DmlRunState,
    sp_buf: TextBuffer,
}

impl XmlParseHandler for HfPlaceholderHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "sp" => {
                self.in_sp = true;
                self.hf_label = None;
                self.sp_buf.clear();
            }
            "ph" if self.in_sp => {
                self.hf_label = match ph_type_of(e).as_deref() {
                    Some("ftr") => Some(ItemType::Footer),
                    Some("hdr") => Some(ItemType::Header),
                    _ => None,
                };
            }
            _ => {
                self.run.on_start(e, self.in_sp);
            }
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        // <p:ph/> 自己終了タグの処理（in_sp フラグが立っている場合のみ）
        // on_start に委譲しない: <p:sp/> が来ると in_sp=true のまま End がなくなる
        if e.local_name().as_ref() == "ph" && self.in_sp {
            self.hf_label = match ph_type_of(e).as_deref() {
                Some("ftr") => Some(ItemType::Footer),
                Some("hdr") => Some(ItemType::Header),
                _ => None,
            };
        } else {
            self.run.on_start(e, self.in_sp);
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "sp" => {
                self.in_sp = false;
                if let Some(label) = self.hf_label.take()
                    && let Some(s) = self.sp_buf.take()
                {
                    self.results.push((label, s));
                }
            }
            _ => {
                if let Some(t) = self.run.on_end(e, self.skip_strikethrough) {
                    self.sp_buf.push(&t);
                }
            }
        }
    }
}

/// スライドマスター・レイアウトXMLからH&Fプレースホルダーのテキストを抽出する
/// 戻り値: Vec<(ItemType, text)> — ItemType は Footer または Header
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
pub fn extract_hf_placeholders(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<(ItemType, String)>, Truncated<Vec<(ItemType, String)>>> {
    let mut handler = HfPlaceholderHandler {
        skip_strikethrough,
        results: Vec::new(),
        in_sp: false,
        hf_label: None,
        run: DmlRunState::default(),
        sp_buf: TextBuffer::default(),
    };
    finish(run_xml_loop(xml, &mut handler), handler.results)
}

// ─── extract_non_hf_paragraphs ────────────────────────────────────────────

// 状態遷移:
// <p:sp>         → in_sp=true, is_hf=false
//   <p:ph>       → type="ftr"/"hdr" のとき is_hf=true（段落収集を抑制）
//   <a:p>（is_hf=false のとき）
//                → in_para=true, para_buf.clear()
//   <a:r>/<a:t>  → DmlRunState が管理
//   text          → run.in_t のとき DmlRunState に蓄積
//   </a:p>       → in_para=false, para_buf を results に push
// </p:sp>        → in_sp=false
struct NonHfParagraphHandler {
    skip_strikethrough: bool,
    results: Vec<String>,
    in_sp: bool,
    is_hf: bool,
    in_para: bool,
    run: DmlRunState,
    para_buf: TextBuffer,
}

impl XmlParseHandler for NonHfParagraphHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "sp" => {
                self.in_sp = true;
                self.is_hf = false;
            }
            "ph" if self.in_sp => {
                if matches!(ph_type_of(e).as_deref(), Some("ftr") | Some("hdr")) {
                    self.is_hf = true;
                }
            }
            "p" if self.in_sp && !self.is_hf => {
                self.in_para = true;
                self.para_buf.clear();
            }
            _ => {
                self.run.on_start(e, self.in_para);
            }
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        // <p:ph/> 自己終了タグの処理
        // on_start に委譲しない: <p:sp/> が来ると in_sp=true のまま End がなくなる
        if e.local_name().as_ref() == "ph" && self.in_sp {
            if matches!(ph_type_of(e).as_deref(), Some("ftr") | Some("hdr")) {
                self.is_hf = true;
            }
        } else {
            self.run.on_start(e, self.in_para);
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "p" if self.in_para => {
                self.in_para = false;
                if let Some(s) = self.para_buf.take() {
                    self.results.push(s);
                }
            }
            "sp" => {
                self.in_sp = false;
            }
            _ => {
                if let Some(t) = self.run.on_end(e, self.skip_strikethrough) {
                    self.para_buf.push(&t);
                }
            }
        }
    }
}

/// スライドマスター・レイアウトXMLからH&Fプレースホルダー形状を除いた段落テキストを抽出する
pub fn extract_non_hf_paragraphs(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = NonHfParagraphHandler {
        skip_strikethrough,
        results: Vec::new(),
        in_sp: false,
        is_hf: false,
        in_para: false,
        run: DmlRunState::default(),
        para_buf: TextBuffer::default(),
    };
    finish(run_xml_loop(xml, &mut handler), handler.results)
}

/// スライド・ノートファイル名からスライド番号を取得する
/// （slide3.xml → 3, notesSlide3.xml → 3）
///
/// "notesSlide" は "slide" で始まらないため、先に "notesSlide" を、
/// 続けて "slide" を trim する（順序が重要。逆にすると notesSlide は剥がれない）。
fn slide_number(entry_name: &str) -> usize {
    // "ppt/slides/slide3.xml" → "slide3.xml" → "slide3" → "3"
    // "ppt/notesSlides/notesSlide3.xml" → "notesSlide3.xml" → "notesSlide3" → "3"
    let stem = entry_name
        .rsplit('/')
        .next()
        .unwrap_or(entry_name)
        .trim_end_matches(".xml");
    stem.trim_start_matches("notesSlide")
        .trim_start_matches("slide")
        .parse::<usize>()
        .unwrap_or(0)
}

/// スライド XML のルート要素 `<p:sld>` が非表示指定かを判定する。
///
/// ECMA-376 では `p:sld/@show` の既定値は true（表示）であり、
/// `show="0"` / `show="false"` のときだけ非表示になる。
/// `<w:strike>`（要素があれば既定 ON）とは逆向きのセマンティクスなので注意。
///
/// 最初に現れる要素で判定してその場で返す（以降が切れていても `Ok`）。要素が見つからない
/// まま `Err` で終わったら `Err`（`partial` は `false`＝非表示とは判定しない）。
/// `Eof` は、要素を 1 つも読まずに深さ 0 で終わる形（空・宣言だけ）にしかならず `Ok(false)`。
fn is_slide_hidden(xml: &str) -> Result<bool, Truncated<bool>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                // 最初に現れる要素がルート。<p:sld> でなければ判定対象外
                if e.local_name().as_ref() != "sld" {
                    return Ok(false);
                }
                return Ok(e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "show")
                    .map(|a| matches!(a.value.as_ref(), "0" | "false"))
                    .unwrap_or(false));
            }
            Ok(Event::Eof) => return Ok(false),
            Err(e) => {
                return Err(Truncated {
                    partial: false,
                    cause: XmlTruncated::Malformed {
                        pos: reader.buffer_position(),
                        message: e.to_string(),
                    },
                });
            }
            _ => {}
        }
    }
}

/// .pptx / .ppsx / .pptm / .ppsm / .potx / .potm ファイルを検索する
pub fn search_pptx_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_pptx_file_with_warnings(file_path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_pptx_file`] と同じ検索に加え、読めなかったパートの警告を返す
/// （[`PartFailures`]。`ARCHITECTURE.md` DP-PARSER-16）。
pub fn search_pptx_file_with_warnings(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut failures = PartFailures::default();
    let mut results = Vec::new();

    let file =
        std::fs::File::open(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
    let mut zf = ZipArchive::new(file).map_err(|e| format!("ZIP展開失敗: {}", e))?;

    let file_path_str = file_path.to_string_lossy().into_owned();
    let file_name = file_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let add = |results: &mut Vec<MatchResult>,
               sheet: &str,
               loc: String,
               item_type: ItemType,
               h: String,
               val: String| {
        results.push(MatchResult {
            file_path: file_path_str.clone(),
            file_name: file_name.clone(),
            sheet_or_section: sheet.to_string(),
            location: loc,
            item_type,
            highlighted: h,
            full_value: val,
            matched_terms: Vec::new(),
        });
    };

    // --- ドキュメントプロパティ ---
    for (field, value) in read_doc_props(&mut zf, &mut failures) {
        if let Some(h) = highlight_match(
            &value,
            pattern,
            criteria.ignore_width(),
            MATCH_CONTEXT_CHARS,
        ) {
            add(
                &mut results,
                "ドキュメントプロパティ",
                field,
                ItemType::Property,
                h,
                value,
            );
        }
    }

    // --- セクション名 ---
    if let Some(pres_xml) = failures.read(&mut zf, "ppt/presentation.xml") {
        for name in failures.absorb(
            "ppt/presentation.xml",
            collect_attr_values(&pres_xml, &["section"], "name"),
        ) {
            if let Some(h) =
                highlight_match(&name, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
            {
                add(
                    &mut results,
                    "プレゼンテーション",
                    "セクション名".to_string(),
                    ItemType::SectionName,
                    h,
                    name,
                );
            }
        }
    }

    // ZIP 内エントリ一覧を取得してスライド・ノートのパスを収集
    let names = zip_names(&zf);

    // スライドファイルを番号順にソート
    let mut slide_names: Vec<&str> = names
        .iter()
        .filter(|n| {
            n.starts_with("ppt/slides/slide") && n.ends_with(".xml") && !n.contains("/_rels/")
        })
        .map(|s| s.as_str())
        .collect();
    slide_names.sort_by_key(|n| slide_number(n));

    // ノートファイルをスライド番号順にソート
    let mut notes_names: Vec<&str> = names
        .iter()
        .filter(|n| {
            n.starts_with("ppt/notesSlides/notesSlide")
                && n.ends_with(".xml")
                && !n.contains("/_rels/")
        })
        .map(|s| s.as_str())
        .collect();
    notes_names.sort_by_key(|n| slide_number(n));

    // 非表示スライド（show="0"）の番号。exclude_hidden=true のときノート除外にも使う
    let mut hidden_slides: std::collections::HashSet<usize> = std::collections::HashSet::new();

    // ─── スライド本文を検索 ───
    for slide_name in &slide_names {
        let slide_num = slide_number(slide_name);
        let xml = match failures.read(&mut zf, slide_name) {
            Some(x) => x,
            None => continue,
        };
        if criteria.exclude_hidden && failures.absorb(slide_name, is_slide_hidden(&xml)) {
            hidden_slides.insert(slide_num);
            continue;
        }
        let section = format!("スライド{}", slide_num);

        for para in failures.absorb(
            slide_name,
            extract_paragraphs(&xml, criteria.skip_strikethrough),
        ) {
            if let Some(h) =
                highlight_match(&para, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
            {
                add(
                    &mut results,
                    &section,
                    String::new(),
                    ItemType::Text,
                    h,
                    para,
                );
            }
        }

        for descr in failures.absorb(
            slide_name,
            collect_shape_attr_values(&xml, &["cNvPr"], "descr", criteria.exclude_hidden),
        ) {
            if let Some(h) = highlight_match(
                &descr,
                pattern,
                criteria.ignore_width(),
                MATCH_CONTEXT_CHARS,
            ) {
                add(
                    &mut results,
                    &section,
                    "図形(代替テキスト)".to_string(),
                    ItemType::AltText,
                    h,
                    descr,
                );
            }
        }

        for name in failures.absorb(
            slide_name,
            collect_shape_attr_values(&xml, &["cNvPr"], "name", criteria.exclude_hidden),
        ) {
            if let Some(h) =
                highlight_match(&name, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
            {
                add(
                    &mut results,
                    &section,
                    "図形".to_string(),
                    ItemType::ShapeName,
                    h,
                    name,
                );
            }
        }

        // スライドの rels から chart / SmartArt を辿る
        // slide_name 例: "ppt/slides/slide1.xml"
        // → rels: "ppt/slides/_rels/slide1.xml.rels"
        let slide_rels_path = make_rels_path(slide_name);
        if let Some(rels_xml) = failures.read(&mut zf, &slide_rels_path) {
            let rels = failures.absorb(&slide_rels_path, parse_rels(&rels_xml));
            for target in rels.values() {
                let target_lower = target.to_lowercase();
                // Target は部分一致で見るので、`chart_logo.png` のような画像を拡張子で除く
                if target_lower.ends_with(".xml") && target_lower.contains("chart") {
                    let chart_path = normalize_zip_path(&slide_rels_path, target);
                    if !chart_path.starts_with("ppt/") {
                        continue;
                    }
                    if let Some(chart_xml) = failures.read(&mut zf, &chart_path) {
                        for text in failures.absorb(&chart_path, extract_chart_texts(&chart_xml)) {
                            if let Some(h) = highlight_match(
                                &text,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    &section,
                                    "グラフ".to_string(),
                                    ItemType::Chart,
                                    h,
                                    text,
                                );
                            }
                        }
                    }
                }
                if target_lower.contains("diagrams/data") {
                    let diagram_path = normalize_zip_path(&slide_rels_path, target);
                    if !diagram_path.starts_with("ppt/") {
                        continue;
                    }
                    if let Some(diagram_xml) = failures.read(&mut zf, &diagram_path) {
                        for text in
                            failures.absorb(&diagram_path, extract_diagram_texts(&diagram_xml))
                        {
                            if let Some(h) = highlight_match(
                                &text,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    &section,
                                    "図表".to_string(),
                                    ItemType::Diagram,
                                    h,
                                    text,
                                );
                            }
                        }
                    }
                }
                if target_lower.ends_with(".xml") && target_lower.contains("comment") {
                    let comment_path = normalize_zip_path(&slide_rels_path, target);
                    if !comment_path.starts_with("ppt/") {
                        continue;
                    }
                    if let Some(comment_xml) = failures.read(&mut zf, &comment_path) {
                        for text in
                            failures.absorb(&comment_path, extract_pptx_comment_texts(&comment_xml))
                        {
                            if let Some(h) = highlight_match(
                                &text,
                                pattern,
                                criteria.ignore_width(),
                                MATCH_CONTEXT_CHARS,
                            ) {
                                add(
                                    &mut results,
                                    &section,
                                    "コメント".to_string(),
                                    ItemType::Comment,
                                    h,
                                    text,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // ─── 発表者ノートを検索 ───
    for notes_name in &notes_names {
        // notesSlideM.xml の M は「M番目に作成されたノートパート」の番号であり、
        // 対応するスライド番号ではない（OOXML ではパート名は不透明）。
        // 例: notesSlide1.xml が slide11.xml に対応することがある。
        // 真の対応関係は notesSlide の rels（relationships/slide の Target）が持つため、
        // rels を読んで逆引きする。rels が読めない／slide への参照がない場合のみ、
        // ファイル名由来の番号にフォールバックする
        // （このフォールバックは rels 逆引きを追加する前の slide_number() ベースの
        //   挙動をそのまま踏襲するための後方互換目的であり、除外判定にもこの番号を
        //   そのまま使う。rels が壊れている・欠けている稀なケースでは、この番号が
        //   実際のスライドと一致せず誤除外／除外漏れが起こり得ることを許容している）。
        let notes_rels_path = make_rels_path(notes_name);
        let slide_num = failures
            .read(&mut zf, &notes_rels_path)
            .map(|rels_xml| failures.absorb(&notes_rels_path, parse_rels(&rels_xml)))
            .and_then(|rels| {
                rels.values()
                    .find(|target| target.to_lowercase().contains("slides/slide"))
                    .map(|target| normalize_zip_path(&notes_rels_path, target))
            })
            .map(|slide_path| slide_number(&slide_path))
            .unwrap_or_else(|| slide_number(notes_name));

        if hidden_slides.contains(&slide_num) {
            continue;
        }
        let xml = match failures.read(&mut zf, notes_name) {
            Some(x) => x,
            None => continue,
        };
        let section = format!("スライド{}", slide_num);

        for para in failures.absorb(
            notes_name,
            extract_paragraphs(&xml, criteria.skip_strikethrough),
        ) {
            if let Some(h) =
                highlight_match(&para, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
            {
                add(
                    &mut results,
                    &section,
                    String::new(),
                    ItemType::Note,
                    h,
                    para,
                );
            }
        }
    }

    // ─── マスター/レイアウト系パートを検索 ───
    // 4種とも「ヘッダー・フッタープレースホルダー」＋「それ以外の段落」という同じ構造で、
    // 差分は ZIP エントリのパス接頭辞とセクション表示名だけなので表で回す。
    // `_rels/` 除外は接頭辞判定だけでも弾けるが（`ppt/slideMasters/_rels/...` は
    // `ppt/slideMasters/slideMaster` で始まらない）、意図を残すため条件は落とさない。
    const MASTER_PARTS: &[(&str, &str)] = &[
        ("ppt/slideMasters/slideMaster", "スライドマスター"),
        ("ppt/slideLayouts/slideLayout", "レイアウト"),
        ("ppt/notesMasters/notesMaster", "ノートマスター"),
        ("ppt/handoutMasters/handoutMaster", "配布資料マスター"),
    ];
    let skip_st = criteria.skip_strikethrough;
    for (prefix, section) in MASTER_PARTS {
        let part_names: Vec<String> = names
            .iter()
            .filter(|n| n.starts_with(prefix) && n.ends_with(".xml") && !n.contains("/_rels/"))
            .cloned()
            .collect();

        for part_name in &part_names {
            let Some(xml) = failures.read(&mut zf, part_name) else {
                continue;
            };
            for (label, text) in failures.absorb(part_name, extract_hf_placeholders(&xml, skip_st))
            {
                if let Some(h) =
                    highlight_match(&text, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
                {
                    add(&mut results, section, String::new(), label, h, text);
                }
            }
            for para in failures.absorb(part_name, extract_non_hf_paragraphs(&xml, skip_st)) {
                if let Some(h) =
                    highlight_match(&para, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
                {
                    add(
                        &mut results,
                        section,
                        String::new(),
                        ItemType::Text,
                        h,
                        para,
                    );
                }
            }
        }
    }

    Ok((results, failures.into_warnings()))
}

pub(crate) struct PptxParser;

impl crate::parser_registry::FileSearcher for PptxParser {
    fn extensions(&self) -> &[&'static str] {
        &["pptx", "ppsx", "pptm", "ppsm", "potx", "potm"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::PowerPoint
    }
    fn search(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<Vec<crate::result::MatchResult>, String> {
        search_pptx_file(path, criteria, pattern)
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_pptx_file_with_warnings(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 段落の外に並んだ `<a:t></a:t>` で、直前の文字列がバッファに積まれないこと。
    /// この分は結果に出ないので、バッファを直接見る
    #[test]
    fn stray_end_tags_do_not_fill_slide_paragraph_buffer() {
        let mut handler = ParagraphHandler {
            skip_strikethrough: false,
            paragraphs: Vec::new(),
            in_para: false,
            run: DmlRunState::default(),
            para_buf: TextBuffer::default(),
        };
        let xml = "<sld><p><r><t>X</t></r></p><t></t><t></t></sld>";
        run_xml_loop(xml, &mut handler).unwrap();
        assert_eq!(handler.paragraphs, vec!["X".to_string()]);
        assert_eq!(handler.para_buf.take(), None);
    }

    #[test]
    fn slide_number_normal() {
        assert_eq!(slide_number("ppt/slides/slide1.xml"), 1);
        assert_eq!(slide_number("ppt/slides/slide12.xml"), 12);
    }

    #[test]
    fn slide_number_no_number_returns_zero() {
        // 番号なしの場合は 0 を返す
        assert_eq!(slide_number("ppt/slides/slideXYZ.xml"), 0);
    }

    #[test]
    fn slide_number_notes_slide() {
        // ノートファイル名 "notesSlideN.xml" も対応するスライド番号を返す
        // （"notesSlide" は "slide" で始まらないため trim_start_matches("slide") だけでは 0 になってしまう）
        assert_eq!(slide_number("ppt/notesSlides/notesSlide3.xml"), 3);
    }

    // ─── is_slide_hidden ────────────────────────────────

    fn sld(attr: &str) -> String {
        format!(
            r#"<?xml version="1.0"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"{attr}>
  <p:cSld/>
</p:sld>"#
        )
    }

    #[test]
    fn slide_without_show_attr_is_visible() {
        // ECMA-376 では show の既定値は true（表示）
        assert!(!is_slide_hidden(&sld("")).unwrap());
    }

    #[test]
    fn slide_show_0_is_hidden() {
        assert!(is_slide_hidden(&sld(r#" show="0""#)).unwrap());
    }

    #[test]
    fn slide_show_false_is_hidden() {
        assert!(is_slide_hidden(&sld(r#" show="false""#)).unwrap());
    }

    #[test]
    fn slide_show_1_is_visible() {
        assert!(!is_slide_hidden(&sld(r#" show="1""#)).unwrap());
    }

    // ─── extract_pptx_comment_texts ──────────────────────────
    #[test]
    fn extract_pptx_comment_texts_legacy_format() {
        let xml = r#"<p:cmLst xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
          <p:cm authorId="0" dt="2026-08-02T00:00:00.000">
            <p:pos x="100" y="200"/>
            <p:text>レガシーコメント本文</p:text>
          </p:cm>
        </p:cmLst>"#;
        let texts = extract_pptx_comment_texts(xml).unwrap();
        assert_eq!(texts, vec!["レガシーコメント本文".to_string()]);
    }

    #[test]
    fn extract_pptx_comment_texts_modern_format_includes_replies() {
        let xml = r#"<p188:cmLst xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main"
                                 xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
          <p188:cm id="1" authorId="0" created="2026-08-02T00:00:00.000Z">
            <p188:txBody><a:p><a:r><a:t>モダンコメント本文</a:t></a:r></a:p></p188:txBody>
            <p188:replyLst>
              <p188:cm id="2" authorId="1" created="2026-08-02T01:00:00.000Z">
                <p188:txBody><a:p><a:r><a:t>返信本文</a:t></a:r></a:p></p188:txBody>
              </p188:cm>
            </p188:replyLst>
          </p188:cm>
        </p188:cmLst>"#;
        let texts = extract_pptx_comment_texts(xml).unwrap();
        assert_eq!(
            texts,
            vec!["モダンコメント本文".to_string(), "返信本文".to_string()]
        );
    }

    #[test]
    fn extract_pptx_comment_texts_skips_empty() {
        let xml = r#"<p:cmLst xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
          <p:cm authorId="0" dt="2026-08-02T00:00:00.000"><p:text></p:text></p:cm>
        </p:cmLst>"#;
        let texts = extract_pptx_comment_texts(xml).unwrap();
        assert!(texts.is_empty());
    }
}

/// 打ち切り検知: 途中で切れた XML パートが、ヒットを残したまま警告になること。
#[cfg(test)]
mod truncation_tests {
    use super::*;
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
    const SLIDE: &str = "ppt/slides/slide1.xml";
    const SLIDE_RELS: &str = "ppt/slides/_rels/slide1.xml.rels";
    const SLIDE_RELS_BODY: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/comments" Target="../comments/comment1.xml"/></Relationships>"#;

    /// `root` 要素で包んだパート。`cut` なら閉じタグ（`closers` の個数）を落とす
    fn part(root: &str, inner: &str, closers: &str, cut: bool) -> String {
        if cut {
            format!("<p:{root} {NS}>{inner}")
        } else {
            format!("<p:{root} {NS}>{inner}{closers}</p:{root}>")
        }
    }

    fn slide(cut: bool) -> String {
        part(
            "sld",
            r#"<p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="2" name="zzshape" descr="zzalt"/></p:nvSpPr><p:txBody><a:p><a:r><a:t>zzslide</a:t></a:r></a:p></p:txBody></p:sp>"#,
            "</p:spTree></p:cSld>",
            cut,
        )
    }

    fn notes(cut: bool) -> String {
        part(
            "notes",
            r#"<p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>zznote</a:t></a:r></a:p></p:txBody></p:sp>"#,
            "</p:spTree></p:cSld>",
            cut,
        )
    }

    fn comments(cut: bool) -> String {
        part(
            "cmLst",
            r#"<p:cm authorId="0"><p:text>zzcomment</p:text></p:cm>"#,
            "",
            cut,
        )
    }

    /// フッタープレースホルダー 1 つと、それ以外の図形 1 つ
    fn master(root: &str, cut: bool) -> String {
        part(
            root,
            r#"<p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>zzfooter</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:txBody><a:p><a:r><a:t>zzmaster</a:t></a:r></a:p></p:txBody></p:sp>"#,
            "</p:spTree></p:cSld>",
            cut,
        )
    }

    fn run(parts: &[(&str, String)], criteria: &SearchCriteria) -> (Vec<MatchResult>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pptx");
        let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, body) in parts {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        search_pptx_file_with_warnings(&path, criteria, &Regex::new("zz").unwrap()).unwrap()
    }

    fn has(results: &[MatchResult], item_type: ItemType, text: &str) -> bool {
        results
            .iter()
            .any(|r| r.item_type == item_type && r.full_value == text)
    }

    /// スライド以外のパート（`cut` の値で整形式／切れた形を作る）と、そこから出るはずのヒット
    #[allow(clippy::type_complexity)]
    fn side_parts(cut: bool) -> Vec<(&'static str, String, Vec<(ItemType, &'static str)>)> {
        vec![
            (
                "ppt/notesSlides/notesSlide1.xml",
                notes(cut),
                vec![(ItemType::Note, "zznote")],
            ),
            (
                "ppt/comments/comment1.xml",
                comments(cut),
                vec![(ItemType::Comment, "zzcomment")],
            ),
            (
                "ppt/slideMasters/slideMaster1.xml",
                master("sldMaster", cut),
                vec![(ItemType::Footer, "zzfooter"), (ItemType::Text, "zzmaster")],
            ),
            (
                "ppt/slideLayouts/slideLayout1.xml",
                master("sldLayout", cut),
                vec![(ItemType::Footer, "zzfooter"), (ItemType::Text, "zzmaster")],
            ),
            (
                "ppt/notesMasters/notesMaster1.xml",
                master("notesMaster", cut),
                vec![(ItemType::Footer, "zzfooter"), (ItemType::Text, "zzmaster")],
            ),
            (
                "ppt/handoutMasters/handoutMaster1.xml",
                master("handoutMaster", cut),
                vec![(ItemType::Footer, "zzfooter"), (ItemType::Text, "zzmaster")],
            ),
        ]
    }

    fn slide_hits() -> Vec<(ItemType, &'static str)> {
        vec![
            (ItemType::Text, "zzslide"),
            (ItemType::AltText, "zzalt"),
            (ItemType::ShapeName, "zzshape"),
        ]
    }

    fn base_parts(slide_xml: String) -> Vec<(&'static str, String)> {
        vec![
            (SLIDE, slide_xml),
            (SLIDE_RELS, SLIDE_RELS_BODY.to_string()),
        ]
    }

    /// `mc:Choice` と `mc:Fallback` に同じ図形を置いた（合成の形。実ファイルでの確認はしていない）スライドと、非表示の図形 1 つ
    fn shapes_slide() -> String {
        part(
            "sld",
            concat!(
                r#"<p:cSld><p:spTree>"#,
                r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">"#,
                r#"<mc:Choice><p:sp><p:nvSpPr><p:cNvPr id="2" name="zzdup" descr="zzdupalt"/></p:nvSpPr></p:sp></mc:Choice>"#,
                r#"<mc:Fallback><p:sp><p:nvSpPr><p:cNvPr id="3" name="zzdup" descr="zzdupalt"/></p:nvSpPr></p:sp></mc:Fallback>"#,
                r#"</mc:AlternateContent>"#,
                r#"<p:sp><p:nvSpPr><p:cNvPr id="4" name="zzhid" descr="zzhidalt" hidden="1"/></p:nvSpPr></p:sp>"#,
            ),
            "</p:spTree></p:cSld>",
            false,
        )
    }

    fn count(results: &[MatchResult], item_type: ItemType, text: &str) -> usize {
        results
            .iter()
            .filter(|r| r.item_type == item_type && r.full_value == text)
            .count()
    }

    #[test]
    fn shape_name_and_alt_text_in_fallback_are_not_duplicated() {
        let (results, _) = run(&base_parts(shapes_slide()), &SearchCriteria::default());
        assert_eq!(count(&results, ItemType::ShapeName, "zzdup"), 1);
        assert_eq!(count(&results, ItemType::AltText, "zzdupalt"), 1);
    }

    #[test]
    fn hidden_shape_is_excluded_only_when_exclude_hidden_is_set() {
        let on = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let (results, _) = run(&base_parts(shapes_slide()), &on);
        assert_eq!(count(&results, ItemType::ShapeName, "zzhid"), 0);
        assert_eq!(count(&results, ItemType::AltText, "zzhidalt"), 0);
        let (results, _) = run(&base_parts(shapes_slide()), &SearchCriteria::default());
        assert_eq!(count(&results, ItemType::ShapeName, "zzhid"), 1);
        assert_eq!(count(&results, ItemType::AltText, "zzhidalt"), 1);
    }

    #[test]
    fn well_formed_pptx_has_every_hit_and_no_warnings() {
        let mut parts = base_parts(slide(false));
        let mut want = slide_hits();
        for (name, xml, hits) in side_parts(false) {
            parts.push((name, xml));
            want.extend(hits);
        }
        let (results, warnings) = run(&parts, &SearchCriteria::default());
        for (t, text) in want {
            assert!(has(&results, t.clone(), text), "{t:?} {text} が無い");
        }
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn truncated_slide_keeps_every_hit_and_warns_with_the_slide_path() {
        let (results, warnings) = run(&base_parts(slide(true)), &SearchCriteria::default());
        for (t, text) in slide_hits() {
            assert!(has(&results, t.clone(), text), "{t:?} {text} が無い");
        }
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("XML が途中で壊れています") && warnings[0].contains(SLIDE),
            "{warnings:?}"
        );
    }

    #[test]
    fn each_truncated_side_part_warns_with_its_own_path_and_keeps_its_hits() {
        for (name, xml, hits) in side_parts(true) {
            // スライドは整形式。切れているのはこのパートだけ
            let mut parts = base_parts(slide(false));
            parts.push((name, xml));
            let (results, warnings) = run(&parts, &SearchCriteria::default());
            for (t, text) in hits {
                assert!(
                    has(&results, t.clone(), text),
                    "{name}: {t:?} {text} が無い"
                );
            }
            assert_eq!(warnings.len(), 1, "{name}: {warnings:?}");
            assert!(
                warnings[0].contains("XML が途中で壊れています") && warnings[0].contains(name),
                "{name}: {warnings:?}"
            );
            // 警告は 1 件にまとまる。切れていない整形式のスライドのパスが混ざらないこと（別パート名で記録する誤りの検知）
            assert!(!warnings[0].contains(SLIDE), "{name}: {warnings:?}");
            // 切れたパートは 1 つだけ。空のパート名などで余分に記録していないこと
            assert_eq!(
                warnings[0].matches("XML が途中で壊れています").count(),
                1,
                "{name}: {warnings:?}"
            );
        }
    }

    #[test]
    fn exclude_hidden_with_a_slide_cut_inside_the_root_tag_warns_and_is_not_treated_as_hidden() {
        // ルートの開始タグの途中で切れていて、`show="0"` まで読めない。非表示とは判定しない
        let cut = format!(r#"<p:sld {NS} show="0"#);
        let criteria = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let (_, warnings) = run(&base_parts(cut), &criteria);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].matches("XML が途中で壊れています").count(),
            1,
            "{warnings:?}"
        );
        assert!(
            warnings[0].contains("XML が途中で壊れています") && warnings[0].contains(SLIDE),
            "{warnings:?}"
        );
    }

    #[test]
    fn exclude_hidden_still_skips_a_well_formed_hidden_slide_without_warnings() {
        let hidden = format!(
            r#"<p:sld {NS} show="0"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>zzslide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
        );
        let criteria = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let (results, warnings) = run(&base_parts(hidden), &criteria);
        assert!(!has(&results, ItemType::Text, "zzslide"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // ─── is_slide_hidden（Result 化）────────────────────────

    #[test]
    fn is_slide_hidden_found_returns_ok_even_if_the_rest_is_cut() {
        // ルートが見つかったらその場で返す。以降が切れていても Ok
        let xml = format!(r#"<p:sld {NS} show="0"><p:cSld>"#);
        assert!(is_slide_hidden(&xml).unwrap());
        let xml = format!(r#"<p:sld {NS}><p:cSld>"#);
        assert!(!is_slide_hidden(&xml).unwrap());
    }

    #[test]
    fn is_slide_hidden_not_found_but_well_formed_is_ok_false() {
        assert!(!is_slide_hidden("").unwrap());
        assert!(!is_slide_hidden(r#"<?xml version="1.0"?>"#).unwrap());
        assert!(!is_slide_hidden("<root show=\"0\"/>").unwrap());
    }

    #[test]
    fn is_slide_hidden_cut_before_the_root_is_found_is_err_with_false_partial() {
        let xml = format!(r#"<?xml version="1.0"?><p:sld {NS} show="0"#);
        let t = is_slide_hidden(&xml).unwrap_err();
        assert!(!t.partial);
        assert!(
            matches!(t.cause, XmlTruncated::Malformed { .. }),
            "{:?}",
            t.cause
        );
    }

    #[test]
    fn truncated_modern_comment_keeps_the_text_found_by_the_second_collector() {
        // モダン形式のコメント本文は `a:t`（`extract_pptx_comment_texts` の 2 つ目の収集）にだけ現れる
        let xml = r#"<p188:cmLst xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p188:cm id="1" authorId="0"><p188:txBody><a:p><a:r><a:t>zzmoderncomment</a:t></a:r></a:p></p188:txBody></p188:cm>"#;
        let mut parts = base_parts(slide(false));
        parts.push(("ppt/comments/comment1.xml", xml.to_string()));
        let (results, warnings) = run(&parts, &SearchCriteria::default());
        assert!(has(&results, ItemType::Comment, "zzmoderncomment"));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("XML が途中で壊れています")
                && warnings[0].contains("ppt/comments/comment1.xml"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_slide_rels_warn_with_the_rels_path_and_keep_the_partial_targets() {
        let rels = r#"<Relationships xmlns="x"><Relationship Id="rId1" Type="x/chart" Target="../charts/chart1.xml"/>"#;
        let chart = r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><a:t>zzchart</a:t></c:chartSpace>"#;
        let (results, warnings) = run(
            &[
                (SLIDE, slide(false)),
                (SLIDE_RELS, rels.to_string()),
                ("ppt/charts/chart1.xml", chart.to_string()),
            ],
            &SearchCriteria::default(),
        );
        assert!(
            results.iter().any(|r| r.full_value == "zzchart"),
            "切れる前の参照は辿る: {:?}",
            results.iter().map(|r| &r.full_value).collect::<Vec<_>>()
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains(SLIDE_RELS) && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_notes_rels_warn_with_the_rels_path() {
        let rels = r#"<Relationships xmlns="x"><Relationship Id="rId1" Type="x/slide" Target="../slides/slide1.xml"/>"#;
        let (_results, warnings) = run(
            &[
                (SLIDE, slide(false)),
                ("ppt/notesSlides/notesSlide1.xml", notes(false)),
                (
                    "ppt/notesSlides/_rels/notesSlide1.xml.rels",
                    rels.to_string(),
                ),
            ],
            &SearchCriteria::default(),
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("ppt/notesSlides/_rels/notesSlide1.xml.rels")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }
}
