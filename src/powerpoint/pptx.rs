use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use zip::ZipArchive;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::opc::{Kind, Package, Unreadable, kind};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{
    CollectShapeAttrValuesHandler, DmlParagraphHandler, DmlRunState, Partial, Tee, TextBuffer,
    Truncated, XmlParseHandler, XmlTruncated, attr_str, collect_attr_values, collect_tag_texts,
    concat_partial, extract_chart_texts, extract_diagram_texts, extract_dml_paragraphs, finish,
    run_xml_loop,
};
use crate::zip_util::{
    Archive, MAX_TOTAL_BYTES, PartFailures, ReadParts, Rels, read_package_doc_props,
};

/// pptx コメントパート（レガシー `ppt/comments/*.xml`・モダン `ppt/commentThreads/*.xml`
/// のいずれか）からコメント本文を抽出する。
/// レガシーは `<p:text>` 直下、モダンは `<txBody>` 内の `<a:p>` 単位の文字列
/// （`<replyLst>` 内の返信も同じ `txBody` 構造のため自動的に含まれる）。
/// どちらの形式かを事前判定する必要はなく、該当しないタグは空で返るため両対応で安全。
pub(crate) fn extract_pptx_comment_texts(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    concat_partial(
        collect_tag_texts(xml, "text"),
        extract_dml_paragraphs(xml, false),
    )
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

/// PPTX スライド／ノート XML からテキスト段落を抽出する
/// <a:p> 単位で <a:t> を run-level で連結して返す
/// skip_strikethrough=true のとき <a:rPr strike="sngStrike/dblStrike"> を持つ run を除外する
pub fn extract_paragraphs(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    extract_dml_paragraphs(xml, skip_strikethrough)
}

// ─── extract_hf_placeholders ──────────────────────────────────────────────

// 状態遷移:
// <p:sp>         → in_sp=true, hf_label=None, sp_buf.clear()
//   <p:ph>       → type="ftr" → hf_label=Footer
//                  type="hdr" → hf_label=Header
//                  それ以外   → hf_label=None
//   <a:r>/<a:t>  → DmlRunState が管理
//   <a:br>       → sp_buf に "\n" を追加
//   text          → run.in_t のとき DmlRunState に蓄積
//   </a:p>       → sp_buf に "\n" を追加（段落の区切り。前後の改行は take() が除く）
// </p:sp>        → hf_label が Some のとき results に push
struct HfPlaceholderHandler {
    skip_strikethrough: bool,
    results: Vec<(ItemType, String)>,
    in_sp: bool,
    hf_label: Option<ItemType>,
    run: DmlRunState,
    sp_buf: TextBuffer,
}

impl HfPlaceholderHandler {
    fn new(skip_strikethrough: bool) -> Self {
        Self {
            skip_strikethrough,
            results: Vec::new(),
            in_sp: false,
            hf_label: None,
            run: DmlRunState::default(),
            sp_buf: TextBuffer::default(),
        }
    }

    /// 開いている図形を閉じ、フッター・ヘッダーで空でなければ結果に加える
    fn end_shape(&mut self) {
        self.in_sp = false;
        if let Some(label) = self.hf_label.take()
            && let Some(s) = self.sp_buf.take()
        {
            self.results.push((label, s));
        }
    }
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
            "br" if self.in_sp => {
                self.sp_buf.push("\n");
            }
            _ => {
                self.run.on_start(e, self.in_sp);
            }
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "sp" => self.end_shape(),
            "p" if self.in_sp => self.sp_buf.push("\n"),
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
    let mut handler = HfPlaceholderHandler::new(skip_strikethrough);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

// ─── extract_non_hf_paragraphs ────────────────────────────────────────────

// 状態遷移:
// <p:sp>         → in_sp=true, is_hf=false
//   <p:ph>       → type="ftr"/"hdr" のとき is_hf=true（段落収集を抑制）
//   <a:p>（is_hf=false のとき）
//                → in_para=true, para_buf.clear()
//   <a:r>/<a:t>  → DmlRunState が管理
//   <a:br>       → in_para のとき para_buf に "\n" を追加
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

impl NonHfParagraphHandler {
    fn new(skip_strikethrough: bool) -> Self {
        Self {
            skip_strikethrough,
            results: Vec::new(),
            in_sp: false,
            is_hf: false,
            in_para: false,
            run: DmlRunState::default(),
            para_buf: TextBuffer::default(),
        }
    }

    /// 開いている段落を閉じ、空でなければ結果に加える
    fn end_paragraph(&mut self) {
        self.in_para = false;
        if let Some(s) = self.para_buf.take() {
            self.results.push(s);
        }
    }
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
            "br" if self.in_para => {
                self.para_buf.push("\n");
            }
            _ => {
                self.run.on_start(e, self.in_para);
            }
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "p" if self.in_para => self.end_paragraph(),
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
    let mut handler = NonHfParagraphHandler::new(skip_strikethrough);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

// ─── 1 回の解析 ───────────────────────────────────────────────────────────

/// スライドを 1 回解析して集めた結果。打ち切られた場合は、どれも部分結果と同じ原因を持つ
struct SlideParts {
    paragraphs: Partial<Vec<String>>,
    descrs: Partial<Vec<String>>,
    names: Partial<Vec<String>>,
}

/// スライドの XML を 1 回解析して、段落と図形の代替テキスト・名前を集める
fn parse_slide(xml: &str, skip_strikethrough: bool, exclude_hidden: bool) -> SlideParts {
    let shapes =
        |attr_name| CollectShapeAttrValuesHandler::new(&["cNvPr"], attr_name, exclude_hidden);
    let mut all = Tee(
        DmlParagraphHandler::new(skip_strikethrough),
        Tee(shapes("descr"), shapes("name")),
    );
    let r = run_xml_loop(xml, &mut all);
    let Tee(paragraphs, Tee(descrs, names)) = all;
    SlideParts {
        paragraphs: finish(r.clone(), paragraphs.into_results()),
        descrs: finish(r.clone(), descrs.into_results()),
        names: finish(r, names.into_results()),
    }
}

/// レイアウト・マスターを 1 回解析して集めた結果。打ち切られた場合は、どちらも部分結果と同じ原因を持つ
struct MasterParts {
    /// ヘッダー・フッターなどのプレースホルダー
    placeholders: Partial<Vec<(ItemType, String)>>,
    /// それ以外の段落
    paragraphs: Partial<Vec<String>>,
}

/// レイアウト・マスターを 1 回解析して、`extract_hf_placeholders` と
/// `extract_non_hf_paragraphs` の結果を集める
fn parse_master_part(xml: &str, skip_strikethrough: bool) -> MasterParts {
    let mut all = Tee(
        HfPlaceholderHandler::new(skip_strikethrough),
        NonHfParagraphHandler::new(skip_strikethrough),
    );
    let r = run_xml_loop(xml, &mut all);
    let Tee(placeholders, paragraphs) = all;
    MasterParts {
        placeholders: finish(r.clone(), placeholders.results),
        paragraphs: finish(r, paragraphs.results),
    }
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
    let mut reader = crate::xml_ns::FilteringReader::new(reader);
    loop {
        match reader.read_event() {
            Ok((Event::Start(e), false)) | Ok((Event::Empty(e), false)) => {
                // 最初に現れる、扱う名前空間の要素がルート。<p:sld> でなければ判定対象外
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
            Ok((Event::Eof, _)) => return Ok(false),
            Err(e) => {
                return Err(Truncated {
                    partial: false,
                    cause: XmlTruncated::malformed(reader.buffer_position(), &e),
                });
            }
            _ => {}
        }
    }
}

// ─── extract_slide_ids ────────────────────────────────────────────────────

/// `presentation.xml` の `p:sldIdLst` から、`p:sldId` の `r:id` を順に取り出す。
struct SlideIdHandler {
    /// 開いている要素のローカル名が `sldIdLst` かどうか（根からの順）
    open: Vec<bool>,
    ids: Vec<Option<String>>,
}

impl XmlParseHandler for SlideIdHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        let local = e.local_name();
        if local.as_ref() == "sldId" {
            // `p:sldId` には数値の `id` と `r:id` があるので、接頭辞の付いた方を読む
            let rid = e
                .attributes()
                .flatten()
                .find(|a| a.key.prefix().is_some() && a.key.local_name().as_ref() == "id")
                .map(|a| attr_str(&a.value));
            // `p14:sldId` は `r:id` を持たず、根の直下の `sldIdLst` にも無いので数えない
            if rid.is_some() || (self.open.len() == 2 && self.open[1]) {
                self.ids.push(rid);
            }
        }
        self.open.push(local.as_ref() == "sldIdLst");
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, _e: &BytesEnd<'_>) {
        self.open.pop();
    }
}

#[allow(clippy::type_complexity)] // extract_hf_placeholders と同じ理由
fn extract_slide_ids(xml: &str) -> Result<Vec<Option<String>>, Truncated<Vec<Option<String>>>> {
    let mut handler = SlideIdHandler {
        open: Vec::new(),
        ids: Vec::new(),
    };
    finish(run_xml_loop(xml, &mut handler), handler.ids)
}

/// 検索するスライド
struct Slide {
    entry: String,
    number: usize,
}

/// 検索するスライドを、番号の順で返す。番号は `p:sldIdLst` の中の順番（1 から）。
/// 一覧に無いスライドは、後にファイル名の番号で並べる。
fn list_slides(
    package: &Package,
    rels_path: &str,
    rels: &Rels,
    ids: &[Option<String>],
    failures: &mut PartFailures,
) -> Vec<Slide> {
    let mut slides = Vec::new();
    let mut seen = HashSet::new();
    let mut listed = HashSet::new();
    for (i, rid) in ids.iter().enumerate() {
        let number = i + 1;
        let rel = rid.as_deref().and_then(|id| {
            listed.insert(id);
            rels.relationship(id)
        });
        let reason = match rel.map(|rel| package.locate(rels_path, rel, Some("ppt/"))) {
            Some(Ok(entry)) => {
                if seen.insert(entry.to_string()) {
                    slides.push(Slide {
                        entry: entry.to_string(),
                        number,
                    });
                }
                continue;
            }
            None => "がありません".to_string(),
            Some(Err(Unreadable::External(_))) => "が外部を指しています".to_string(),
            Some(Err(Unreadable::Outside(_))) => "が ppt/ の外にあります".to_string(),
            Some(Err(Unreadable::Missing(path))) => format!(" {path} がありません"),
            Some(Err(Unreadable::TooLong)) => "のパスが長すぎます".to_string(),
        };
        failures.record(
            &format!("スライド{number}"),
            format!("スライド{number}の参照先{reason}"),
        );
    }

    // 重複は集める前に除く（長い名前のパートを指す参照の数だけ、記憶域を使わないため）
    let typed = rels
        .iter()
        .filter(|rel| rel.is(kind::SLIDE) && !listed.contains(rel.id.as_str()))
        .filter_map(|rel| {
            package.pick(
                rels_path,
                rel,
                Some("ppt/"),
                true,
                false,
                "スライド",
                failures,
            )
        });
    let mut rest: Vec<Slide> = typed
        .chain(named_parts(package, "ppt/slides/slide").cloned())
        .filter(|entry| seen.insert(entry.clone()))
        .map(|entry| Slide {
            number: slide_number(&entry),
            entry,
        })
        .collect();
    rest.sort_by_key(|s| s.number);
    slides.extend(rest);
    slides
}

/// `prefix` で始まる固定の名前のパートか
fn is_named_part(entry: &str, prefix: &str) -> bool {
    entry.starts_with(prefix) && entry.ends_with(".xml") && !entry.contains("/_rels/")
}

/// 固定の名前（`prefix` で始まる `.xml`）のパート
fn named_parts<'a>(package: &'a Package, prefix: &'a str) -> impl Iterator<Item = &'a String> {
    package
        .names()
        .iter()
        .filter(move |n| is_named_part(n, prefix))
}

/// マスター/レイアウトを検索する順にする。固定の名前でないパートを参照順に先に並べ、
/// 固定の名前のパートは、参照の有無にかかわらず ZIP の中の順で後に並べる
/// （固定の名前だけのファイルで、結果の順を参照の書き順に左右されないようにする）。
fn master_order(package: &Package, referenced: Vec<String>, prefix: &str) -> Vec<String> {
    referenced
        .into_iter()
        .filter(|entry| !is_named_part(entry, prefix))
        .chain(named_parts(package, prefix).cloned())
        .collect()
}

/// ノートを参照しているスライド
struct Referrer {
    number: usize,
    hidden: bool,
}

/// ノートに対応するスライドの番号。非表示のスライドのノートで、検索しないときは `None`。
///
/// 参照元のスライド、ノートの rels の参照先、ファイル名の番号が同じ `slideN.xml` の順で決める。
/// どれでも分からなければ、ファイル名の番号で検索する（除外しない）。
#[allow(clippy::too_many_arguments)]
fn note_slide_number(
    package: &Package,
    zf: &mut Archive,
    note: &str,
    referrers: &[Referrer],
    slide_numbers: &HashMap<&str, usize>,
    hidden_entries: &HashSet<&str>,
    failures: &mut PartFailures,
) -> Option<usize> {
    if !referrers.is_empty() {
        // 表示するスライドが 1 つでもあれば検索する
        return referrers.iter().find(|r| !r.hidden).map(|r| r.number);
    }

    let (rels_path, rels) = package.rels_of(zf, note, failures);
    let typed = rels.iter().find_map(|rel| {
        package.pick(
            &rels_path,
            rel,
            Some("ppt/"),
            rel.is(kind::SLIDE),
            false,
            "ノートのスライド",
            failures,
        )
    });
    let target = typed.or_else(|| {
        rels.iter()
            .find(|rel| !rel.external && rel.target.to_lowercase().contains("slides/slide"))
            .and_then(|rel| package.path_of(&rels_path, rel, "ノートのスライド", failures))
    });
    let entry = target.or_else(|| {
        let same_number = format!("ppt/slides/slide{}.xml", slide_number(note));
        package
            .find(&same_number)
            .filter(|entry| slide_numbers.contains_key(entry))
            .map(str::to_string)
    });
    let Some(entry) = entry else {
        return Some(slide_number(note));
    };
    if hidden_entries.contains(entry.as_str()) {
        return None;
    }
    Some(
        slide_numbers
            .get(entry.as_str())
            .copied()
            .unwrap_or_else(|| slide_number(&entry)),
    )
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
    search_pptx_with_limit(file_path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_pptx_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように引数で受ける。
fn search_pptx_with_limit(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_pptx_with_limits(file_path, criteria, pattern, limit, MAX_TOTAL_BYTES)
}

/// 展開の合計の上限も受ける版。
fn search_pptx_with_limits(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
    total_limit: u64,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut failures = PartFailures::default();
    let mut hits = HitList::new(file_path, limit);

    let file =
        std::fs::File::open(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
    let zip = ZipArchive::new(file).map_err(|e| format!("ZIP展開失敗: {}", e))?;
    let mut zf = Archive::with_total_limit(zip, total_limit);

    // パートの索引と `_rels/.rels`
    let package = Package::new(&mut zf, &mut failures);

    // --- ドキュメントプロパティ ---
    for (field, value) in read_package_doc_props(&package, &mut zf, &mut failures) {
        if let Some(h) = hits.highlight(&value, pattern, criteria.ignore_width()) {
            hits.push(
                "ドキュメントプロパティ",
                field,
                ItemType::Property,
                h,
                value,
            );
        }
    }

    // --- セクション名とスライドの一覧 ---
    let presentation = package.main_part("ppt/", "ppt/presentation.xml", &mut failures);
    let mut slide_ids = Vec::new();
    if let Some(pres_xml) = failures.read(&mut zf, &presentation) {
        for name in failures.absorb(
            &presentation,
            collect_attr_values(&pres_xml, &["section"], "name"),
        ) {
            if let Some(h) = hits.highlight(&name, pattern, criteria.ignore_width()) {
                hits.push(
                    "プレゼンテーション",
                    "セクション名".to_string(),
                    ItemType::SectionName,
                    h,
                    name,
                );
            }
        }
        slide_ids = failures.absorb(&presentation, extract_slide_ids(&pres_xml));
    }
    let (pres_rels_path, pres_rels) = package.rels_of(&mut zf, &presentation, &mut failures);
    let slides = list_slides(
        &package,
        &pres_rels_path,
        &pres_rels,
        &slide_ids,
        &mut failures,
    );

    // 非表示スライド（show="0"）。exclude_hidden=true のときノート除外にも使う
    let mut hidden_entries: HashSet<&str> = HashSet::new();
    // スライドから参照されるノート（見つけた順）と、その参照元
    let mut notes: Vec<String> = Vec::new();
    let mut referrers: HashMap<String, Vec<Referrer>> = HashMap::new();
    // スライドの rels が指すレイアウト（多くのスライドが同じものを指すので、重複は持たない）
    let mut slide_layouts: Vec<String> = Vec::new();
    let mut seen_slide_layouts: HashSet<String> = HashSet::new();

    // グラフ・図表・コメントのパートは、複数のスライドから参照されていても 1 回だけ読む（S-22）
    let mut read_parts = ReadParts::default();

    // ─── スライド本文を検索 ───
    for slide in &slides {
        let slide_name = slide.entry.as_str();
        let xml = failures.read(&mut zf, slide_name);
        let hidden = criteria.exclude_hidden
            && xml
                .as_deref()
                .is_some_and(|xml| failures.absorb(slide_name, is_slide_hidden(xml)));
        if hidden {
            hidden_entries.insert(slide_name);
        }
        let section = format!("スライド{}", slide.number);

        if let Some(xml) = xml.filter(|_| !hidden) {
            let parts = parse_slide(&xml, criteria.skip_strikethrough, criteria.exclude_hidden);
            for para in failures.absorb(slide_name, parts.paragraphs) {
                if let Some(h) = hits.highlight(&para, pattern, criteria.ignore_width()) {
                    hits.push(&section, String::new(), ItemType::Text, h, para);
                }
            }

            for descr in failures.absorb(slide_name, parts.descrs) {
                if let Some(h) = hits.highlight(&descr, pattern, criteria.ignore_width()) {
                    hits.push(
                        &section,
                        "図形(代替テキスト)".to_string(),
                        ItemType::AltText,
                        h,
                        descr,
                    );
                }
            }

            for name in failures.absorb(slide_name, parts.names) {
                if let Some(h) = hits.highlight(&name, pattern, criteria.ignore_width()) {
                    hits.push(&section, "図形".to_string(), ItemType::ShapeName, h, name);
                }
            }
        }

        // スライドの rels から、ノート・レイアウト・chart・SmartArt・コメントを辿る。
        // 非表示のスライドも、ノートとレイアウトの参照は読む
        let (slide_rels_path, rels) = package.rels_of(&mut zf, slide_name, &mut failures);
        let mut seen: HashSet<(&str, String)> = HashSet::new();
        for rel in rels.iter() {
            let target_lower = rel.target.to_lowercase();
            let is_xml = target_lower.ends_with(".xml");
            let mut pick = |role: &'static str, typed: bool, by_name: bool| {
                package
                    .pick(
                        &slide_rels_path,
                        rel,
                        Some("ppt/"),
                        typed,
                        by_name,
                        role,
                        &mut failures,
                    )
                    .filter(|entry| seen.insert((role, entry.clone())))
            };
            // ここで扱う種類の参照は、名前が一致しても別の役割では読まない
            let typed_here = [
                kind::NOTES_SLIDE,
                kind::SLIDE_LAYOUT,
                kind::CHART,
                kind::CHART_EX,
                kind::DIAGRAM_DATA,
                kind::COMMENTS,
                kind::MODERN_COMMENTS,
            ]
            .iter()
            .any(|k| rel.is(k));
            if let Some(note) = pick("ノート", rel.is(kind::NOTES_SLIDE), false) {
                let list = referrers.entry(note.clone()).or_insert_with(|| {
                    notes.push(note);
                    Vec::new()
                });
                list.push(Referrer {
                    number: slide.number,
                    hidden,
                });
            }
            slide_layouts.extend(
                pick("レイアウト", rel.is(kind::SLIDE_LAYOUT), false)
                    .filter(|layout| seen_slide_layouts.insert(layout.clone())),
            );
            if hidden {
                continue;
            }
            // Target は部分一致で見るので、`chart_logo.png` のような画像を拡張子で除く
            let chart = pick(
                "グラフ",
                rel.is(kind::CHART) || rel.is(kind::CHART_EX),
                !typed_here && is_xml && target_lower.contains("chart"),
            );
            let diagram = pick(
                "図表",
                rel.is(kind::DIAGRAM_DATA),
                !typed_here && target_lower.contains("diagrams/data"),
            );
            let comment = pick(
                "コメント",
                rel.is(kind::COMMENTS) || rel.is(kind::MODERN_COMMENTS),
                !typed_here && is_xml && target_lower.contains("comment"),
            );
            if let Some(chart_path) = chart
                && read_parts.is_first("グラフ", &chart_path, &mut failures)
                && let Some(chart_xml) = failures.read(&mut zf, &chart_path)
            {
                for text in failures.absorb(&chart_path, extract_chart_texts(&chart_xml)) {
                    if let Some(h) = hits.highlight(&text, pattern, criteria.ignore_width()) {
                        hits.push(&section, "グラフ".to_string(), ItemType::Chart, h, text);
                    }
                }
            }
            if let Some(diagram_path) = diagram
                && read_parts.is_first("図表", &diagram_path, &mut failures)
                && let Some(diagram_xml) = failures.read(&mut zf, &diagram_path)
            {
                for text in failures.absorb(&diagram_path, extract_diagram_texts(&diagram_xml)) {
                    if let Some(h) = hits.highlight(&text, pattern, criteria.ignore_width()) {
                        hits.push(&section, "図表".to_string(), ItemType::Diagram, h, text);
                    }
                }
            }
            if let Some(comment_path) = comment
                && read_parts.is_first("コメント", &comment_path, &mut failures)
                && let Some(comment_xml) = failures.read(&mut zf, &comment_path)
            {
                for text in failures.absorb(&comment_path, extract_pptx_comment_texts(&comment_xml))
                {
                    if let Some(h) = hits.highlight(&text, pattern, criteria.ignore_width()) {
                        hits.push(&section, "コメント".to_string(), ItemType::Comment, h, text);
                    }
                }
            }
        }
    }

    // ─── 発表者ノートを検索 ───
    // notesSlideM.xml の M は作成順の番号で、対応するスライド番号ではない
    let mut unreferenced: Vec<&String> = named_parts(&package, "ppt/notesSlides/notesSlide")
        .filter(|n| !referrers.contains_key(*n))
        .collect();
    unreferenced.sort_by_key(|n| slide_number(n));
    notes.extend(unreferenced.into_iter().cloned());

    let slide_numbers: HashMap<&str, usize> = slides
        .iter()
        .map(|s| (s.entry.as_str(), s.number))
        .collect();
    let mut numbered_notes: Vec<(usize, String)> = Vec::new();
    for note in notes {
        let number = note_slide_number(
            &package,
            &mut zf,
            &note,
            referrers.get(&note).map_or(&[], Vec::as_slice),
            &slide_numbers,
            &hidden_entries,
            &mut failures,
        );
        numbered_notes.extend(number.map(|n| (n, note)));
    }
    // 対応するスライドの番号順
    numbered_notes.sort_by_key(|(number, _)| *number);

    for (number, note) in &numbered_notes {
        let Some(xml) = failures.read(&mut zf, note) else {
            continue;
        };
        let section = format!("スライド{number}");
        for para in failures.absorb(note, extract_paragraphs(&xml, criteria.skip_strikethrough)) {
            if let Some(h) = hits.highlight(&para, pattern, criteria.ignore_width()) {
                hits.push(&section, String::new(), ItemType::Note, h, para);
            }
        }
    }

    // ─── マスター/レイアウト系パートを検索 ───
    // 4種とも「ヘッダー・フッタープレースホルダー」＋「それ以外の段落」という同じ構造で、
    // 差分は参照元の種類、固定の名前の接頭辞、セクション表示名だけ。
    // どれも、種類と固定の名前の両方で探し、同じパートは 1 回だけ検索する（順は master_order）
    let mut from_presentation = |kind: Kind, role: &str, prefix: &str| {
        let found = package.typed(
            &pres_rels_path,
            &pres_rels,
            kind,
            Some("ppt/"),
            role,
            &mut failures,
        );
        master_order(&package, found, prefix)
    };
    let mut slide_masters = from_presentation(
        kind::SLIDE_MASTER,
        "スライドマスター",
        "ppt/slideMasters/slideMaster",
    );
    let mut notes_masters = from_presentation(
        kind::NOTES_MASTER,
        "ノートマスター",
        "ppt/notesMasters/notesMaster",
    );
    let mut handout_masters = from_presentation(
        kind::HANDOUT_MASTER,
        "配布資料マスター",
        "ppt/handoutMasters/handoutMaster",
    );

    let mut seen_masters = HashSet::new();
    slide_masters.retain(|entry| seen_masters.insert(entry.clone()));
    // レイアウトは、スライドマスターとスライドの両方から参照される
    let mut layouts = Vec::new();
    let mut seen_layouts = HashSet::new();
    for master in &slide_masters {
        let (rels_path, rels) = package.rels_of(&mut zf, master, &mut failures);
        let found = package.typed(
            &rels_path,
            &rels,
            kind::SLIDE_LAYOUT,
            Some("ppt/"),
            "レイアウト",
            &mut failures,
        );
        layouts.extend(
            found
                .into_iter()
                .filter(|entry| seen_layouts.insert(entry.clone())),
        );
    }
    layouts.extend(
        slide_layouts
            .into_iter()
            .filter(|entry| seen_layouts.insert(entry.clone())),
    );
    let mut layouts = master_order(&package, layouts, "ppt/slideLayouts/slideLayout");
    layouts.retain(|entry| seen_masters.insert(entry.clone()));
    notes_masters.retain(|entry| seen_masters.insert(entry.clone()));
    handout_masters.retain(|entry| seen_masters.insert(entry.clone()));

    let skip_st = criteria.skip_strikethrough;
    for (section, part_names) in [
        ("スライドマスター", slide_masters),
        ("レイアウト", layouts),
        ("ノートマスター", notes_masters),
        ("配布資料マスター", handout_masters),
    ] {
        for part_name in &part_names {
            let Some(xml) = failures.read(&mut zf, part_name) else {
                continue;
            };
            let MasterParts {
                placeholders,
                paragraphs,
            } = parse_master_part(&xml, skip_st);
            for (label, text) in failures.absorb(part_name, placeholders) {
                if let Some(h) = hits.highlight(&text, pattern, criteria.ignore_width()) {
                    hits.push(section, String::new(), label, h, text);
                }
            }
            for para in failures.absorb(part_name, paragraphs) {
                if let Some(h) = hits.highlight(&para, pattern, criteria.ignore_width()) {
                    hits.push(section, String::new(), ItemType::Text, h, para);
                }
            }
        }
    }

    Ok(hits.into_results(failures.into_warnings()))
}

pub(crate) struct PptxParser;

impl crate::parser_registry::FileSearcher for PptxParser {
    fn extensions(&self) -> &[&'static str] {
        &["pptx", "ppsx", "pptm", "ppsm", "potx", "potm"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::PowerPoint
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

    /// 数えるのは、`r:id` のある `sldId` と、根の直下の `sldIdLst` にある `sldId` だけ
    #[test]
    fn slide_ids_count_entries_with_a_relationship_or_directly_in_the_list() {
        let xml = r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<p:sldMasterIdLst><p:sldMasterId id="1"/><p:sldId id="2"/></p:sldMasterIdLst>
<p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257"/></p:sldIdLst>
<p:custShowLst><p:custShow><p:sldId id="258" r:id="rId2"/></p:custShow></p:custShowLst>
<p:extLst><p:ext><p14:sectionLst><p14:section name="s"><p14:sldIdLst><p14:sldId id="256"/></p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst>
</p:presentation>"#;
        let ids = extract_slide_ids(xml).unwrap();
        let ids: Vec<_> = ids.iter().map(Option::as_deref).collect();
        assert_eq!(ids, [Some("rId1"), None, Some("rId2")]);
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

    fn master_xml(ph: &str) -> String {
        use crate::xml_util::dml_test_xml::CUT;
        format!(
            r#"<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:sp>{ph}<p:txBody>{CUT}"#
        )
    }

    #[test]
    fn master_paragraphs_keep_unclosed_paragraph_on_truncation() {
        use crate::xml_util::dml_test_xml::CUT_EXPECTED;
        let t = extract_non_hf_paragraphs(&master_xml(""), false).unwrap_err();
        assert_eq!(t.partial, CUT_EXPECTED);
        let t = extract_non_hf_paragraphs(&master_xml(r#"<p:ph type="ftr"/>"#), false);
        assert!(
            t.unwrap_err().partial.is_empty(),
            "フッターは段落として返さない"
        );
    }

    #[test]
    fn footer_placeholder_keeps_unclosed_shape_on_truncation() {
        let t = extract_hf_placeholders(&master_xml(r#"<p:ph type="ftr"/>"#), false).unwrap_err();
        assert_eq!(
            t.partial,
            [(ItemType::Footer, "done\nABCDpart".to_string())]
        );
        let t = extract_hf_placeholders(&master_xml(""), false).unwrap_err();
        assert!(t.partial.is_empty());
    }

    fn master_shape(ph: &str, body: &str) -> String {
        format!(
            r#"<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:sp>{ph}<p:txBody>{body}</p:txBody></p:sp></p:sldMaster>"#
        )
    }

    const BREAK_PARAGRAPH: &str =
        "<a:p><a:r><a:t>上段</a:t></a:r><a:br/><a:r><a:t>下段</a:t></a:r></a:p>";

    #[test]
    fn master_paragraphs_separate_text_around_a_line_break() {
        let xml = master_shape("", BREAK_PARAGRAPH);
        assert_eq!(
            extract_non_hf_paragraphs(&xml, false).unwrap(),
            ["上段\n下段"]
        );
    }

    #[test]
    fn footer_placeholder_separates_text_around_a_line_break() {
        let xml = master_shape(r#"<p:ph type="ftr"/>"#, BREAK_PARAGRAPH);
        assert_eq!(
            extract_hf_placeholders(&xml, false).unwrap(),
            [(ItemType::Footer, "上段\n下段".to_string())]
        );
    }

    #[test]
    fn footer_placeholder_separates_paragraphs_in_one_result() {
        let xml = master_shape(
            r#"<p:ph type="ftr"/>"#,
            "<a:p><a:r><a:t>一</a:t></a:r></a:p><a:p><a:r><a:t>二</a:t></a:r></a:p>",
        );
        assert_eq!(
            extract_hf_placeholders(&xml, false).unwrap(),
            [(ItemType::Footer, "一\n二".to_string())]
        );
    }

    #[test]
    fn line_breaks_and_empty_paragraphs_alone_give_no_result() {
        let body = "<a:p><a:br/></a:p><a:p/><a:br/>";
        let xml = master_shape("", body);
        assert!(extract_non_hf_paragraphs(&xml, false).unwrap().is_empty());
        let xml = master_shape(r#"<p:ph type="ftr"/>"#, body);
        assert!(extract_hf_placeholders(&xml, false).unwrap().is_empty());
    }

    fn modern_comment_xml(body: &str) -> String {
        format!(
            r#"<p188:cmLst xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p188:cm><p188:txBody>{body}"#
        )
    }

    #[test]
    fn modern_comment_texts_join_runs_by_paragraph() {
        use crate::xml_util::dml_test_xml::{EXPECTED, PARAGRAPHS};
        let xml = modern_comment_xml(PARAGRAPHS) + "</p188:txBody></p188:cm></p188:cmLst>";
        assert_eq!(extract_pptx_comment_texts(&xml).unwrap(), EXPECTED);
    }

    #[test]
    fn modern_comment_texts_keep_unclosed_paragraph_on_truncation() {
        use crate::xml_util::dml_test_xml::{CUT, CUT_EXPECTED};
        let t = extract_pptx_comment_texts(&modern_comment_xml(CUT)).unwrap_err();
        assert_eq!(t.partial, CUT_EXPECTED);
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

    /// グラフ・図表・コメントの同じパートを指す、スライド 2 枚
    fn slides_sharing_parts(slide1: String) -> Vec<(&'static str, String)> {
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/comments" Target="../comments/comment1.xml"/><Relationship Id="rId2" Type="x/chart" Target="../charts/chart1.xml"/><Relationship Id="rId3" Type="x/diagramData" Target="../diagrams/data1.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/></Relationships>"#.to_string();
        vec![
            (SLIDE, slide1),
            ("ppt/slides/slide2.xml", slide(false)),
            (SLIDE_RELS, rels.clone()),
            ("ppt/slides/_rels/slide2.xml.rels", rels),
            ("ppt/comments/comment1.xml", comments(false)),
            (
                "ppt/charts/chart1.xml",
                r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:p><a:r><a:t>zzchart</a:t></a:r></a:p></c:chartSpace>"#.to_string(),
            ),
            (
                "ppt/diagrams/data1.xml",
                r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><dgm:ptLst><dgm:pt modelId="1"><dgm:t><a:p><a:r><a:t>zzdiagram</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst></dgm:dataModel>"#.to_string(),
            ),
            ("ppt/slideLayouts/slideLayout1.xml", master("sldLayout", false)),
        ]
    }

    /// グラフ・図表・コメントのヒットの（スライド, 文字列）
    fn related(results: &[MatchResult]) -> Vec<(&str, &str)> {
        results
            .iter()
            .filter(|r| {
                [ItemType::Chart, ItemType::Diagram, ItemType::Comment].contains(&r.item_type)
            })
            .map(|r| (r.sheet_or_section.as_str(), r.full_value.as_str()))
            .collect()
    }

    #[test]
    fn parts_shared_by_two_slides_are_read_once_with_warnings() {
        let (results, warnings) = run(&slides_sharing_parts(slide(false)), &Default::default());
        assert_eq!(
            related(&results),
            [
                ("スライド1", "zzcomment"),
                ("スライド1", "zzchart"),
                ("スライド1", "zzdiagram"),
            ]
        );
        assert_eq!(count(&results, ItemType::Text, "zzslide"), 2);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        // レイアウトは多くのスライドが同じものを指すのが普通なので、通知しない
        assert_eq!(warnings[0].matches("として参照されている").count(), 3);
        for role in ["コメント", "グラフ", "図表"] {
            assert!(
                warnings[0].contains(&format!("{role}として参照されている")),
                "{role}: {warnings:?}"
            );
        }
    }

    /// 名前の大文字小文字だけが違うスライドの rels は、どちらも同じパートに当たる
    #[test]
    fn rels_reached_from_two_case_variants_of_a_slide_are_read_once() {
        let cut = SLIDE_RELS_BODY.replace("</Relationships>", "");
        let parts = |rels: &str| {
            vec![
                ("ppt/slides/slideA1.xml", slide(false)),
                ("ppt/slides/slidea1.xml", slide(false)),
                ("ppt/slides/_rels/SLIDEA1.xml.rels", rels.to_string()),
                ("ppt/comments/comment1.xml", comments(false)),
            ]
        };
        // 2 回読むと、2 枚目のスライドの参照から「2 回目以降は読みませんでした」と通知される
        let (results, warnings) = run(&parts(SLIDE_RELS_BODY), &Default::default());
        assert_eq!(count(&results, ItemType::Text, "zzslide"), 2);
        assert_eq!(count(&results, ItemType::Comment, "zzcomment"), 1);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("名前の大文字小文字などだけが違うパートがあります"));
        assert!(!warnings[0].contains("2 回目以降"), "{warnings:?}");
        // 途中で壊れた rels でも、読めた分は使う
        let (results, _) = run(&parts(&cut), &Default::default());
        assert_eq!(count(&results, ItemType::Comment, "zzcomment"), 1);
    }

    #[test]
    fn parts_of_a_skipped_hidden_slide_are_not_counted_as_read() {
        let hidden = slide(false).replacen("<p:sld ", r#"<p:sld show="0" "#, 1);
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let (results, warnings) = run(&slides_sharing_parts(hidden), &exclude);
        assert_eq!(
            related(&results),
            [
                ("スライド2", "zzcomment"),
                ("スライド2", "zzchart"),
                ("スライド2", "zzdiagram"),
            ]
        );
        assert!(warnings.is_empty(), "{warnings:?}");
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
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/chart" Target="../charts/chart1.xml"/>"#;
        let chart = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:p><a:r><a:t>zzchart</a:t></a:r></a:p></c:chartSpace>"#;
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
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/slide" Target="../slides/slide1.xml"/>"#;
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

/// 1 ファイルのヒットの合計の上限（`hits.rs`）で、結果が途中で止まること。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    #[test]
    fn hits_over_the_limit_are_omitted_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pptx");
        crate::hits::testing::write_zip(
            &path,
            &[
                (
                    "ppt/presentation.xml",
                    r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#,
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    r#"<Relationships><Relationship Id="rId1" Type="x/slide" Target="slides/slide1.xml"/></Relationships>"#,
                ),
                (
                    "ppt/slides/slide1.xml",
                    r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>hit-one</a:t></a:r></a:p><a:p><a:r><a:t>hit-two</a:t></a:r></a:p><a:p><a:r><a:t>hit-three</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#,
                ),
            ],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        assert_cut_after(2, |limit| {
            search_pptx_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
        });
    }
}

/// 展開の合計の上限（S-23）を超えたスライドは読まず、読めた分を検索する。
#[cfg(test)]
mod total_limit_tests {
    use super::*;

    #[test]
    fn a_slide_over_the_total_limit_is_warned_and_the_read_slides_are_searched() {
        let presentation = r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Type="x/slide" Target="slides/slide1.xml"/><Relationship Id="rId2" Type="x/slide" Target="slides/slide2.xml"/></Relationships>"#;
        let slide = |text: &str| {
            format!(
                r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
            )
        };
        let (slide1, slide2) = (slide("hit-one"), slide("hit-two"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pptx");
        crate::hits::testing::write_zip(
            &path,
            &[
                ("ppt/presentation.xml", presentation),
                ("ppt/_rels/presentation.xml.rels", rels),
                ("ppt/slides/slide1.xml", &slide1),
                ("ppt/slides/slide2.xml", &slide2),
            ],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        let (results, warnings) = search_pptx_with_limits(
            &path,
            &SearchCriteria::default(),
            &pattern,
            MAX_HIT_BYTES,
            (presentation.len() + rels.len() + slide1.len()) as u64,
        )
        .unwrap();
        let values: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
        assert_eq!(values, ["hit-one"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("ppt/slides/slide2.xml を読むと、展開後の合計が"),
            "{warnings:?}"
        );
    }
}

/// 1 回の解析（`parse_slide`・`parse_master_part`）の結果が、種類ごとに解析した結果と
/// 一致すること
#[cfg(test)]
mod single_pass_tests {
    use super::*;
    use crate::xml_util::{collect_shape_attr_values, split_result};

    /// 取り消し線、非表示の図形、フッターとヘッダーのプレースホルダー、改行を含むスライド
    const SLIDE: &str = concat!(
        r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" "#,
        r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
        r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><p:cSld><p:spTree>"#,
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="本文" descr="説明"/></p:nvSpPr><p:txBody>"#,
        r#"<a:p><a:r><a:t>A&amp;B</a:t></a:r><a:r><a:rPr strike="sngStrike"/><a:t>消</a:t></a:r>"#,
        r#"<a:br/><a:fld><a:t><![CDATA[<d>]]></a:t></a:fld></a:p></p:txBody></p:sp>"#,
        r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="非表示" descr="隠れた説明" hidden="1"/>"#,
        r#"<p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>下</a:t></a:r>"#,
        r#"<a:r><a:rPr strike="dblStrike"/><a:t>消</a:t></a:r></a:p></p:txBody></p:sp>"#,
        r#"<p:sp><p:nvSpPr><p:nvPr><p:ph type="hdr"/></p:nvPr></p:nvSpPr><p:txBody>"#,
        r#"<a:p><a:r><a:t>上</a:t></a:r></a:p></p:txBody></p:sp>"#,
        r#"<mc:AlternateContent><mc:Fallback><p:cNvPr id="4" name="予備" descr="予備の説明"/>"#,
        r#"</mc:Fallback></mc:AlternateContent></p:spTree></p:cSld></p:sld>"#,
    );

    fn assert_same(xml: &str, skip_strikethrough: bool, exclude_hidden: bool) {
        let parts = parse_slide(xml, skip_strikethrough, exclude_hidden);
        assert_eq!(
            split_result(parts.paragraphs),
            split_result(extract_paragraphs(xml, skip_strikethrough)),
            "{xml}"
        );
        for (got, attr_name) in [(parts.descrs, "descr"), (parts.names, "name")] {
            assert_eq!(
                split_result(got),
                split_result(collect_shape_attr_values(
                    xml,
                    &["cNvPr"],
                    attr_name,
                    exclude_hidden
                )),
                "{xml}"
            );
        }
        let master = parse_master_part(xml, skip_strikethrough);
        assert_eq!(
            split_result(master.placeholders),
            split_result(extract_hf_placeholders(xml, skip_strikethrough)),
            "{xml}"
        );
        assert_eq!(
            split_result(master.paragraphs),
            split_result(extract_non_hf_paragraphs(xml, skip_strikethrough)),
            "{xml}"
        );
    }

    #[test]
    fn single_pass_matches_separate_parses_at_every_cut() {
        for cut in (0..=SLIDE.len()).filter(|&i| SLIDE.is_char_boundary(i)) {
            for (skip_strikethrough, exclude_hidden) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                assert_same(&SLIDE[..cut], skip_strikethrough, exclude_hidden);
            }
        }
    }

    /// 比較の相手が空同士にならないこと
    #[test]
    fn single_pass_collects_every_kind() {
        let parts = parse_slide(SLIDE, false, false);
        assert_eq!(parts.paragraphs.unwrap(), ["A&B消\n<d>", "下消", "上"]);
        assert_eq!(parts.descrs.unwrap(), ["説明", "隠れた説明"]);
        assert_eq!(parts.names.unwrap(), ["本文", "非表示"]);
        let master = parse_master_part(SLIDE, false);
        assert_eq!(master.placeholders.unwrap().len(), 2);
        assert_eq!(master.paragraphs.unwrap(), ["A&B消\n<d>"]);
    }
}
