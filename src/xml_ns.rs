//! 名前空間で要素と属性を選り分ける（`ARCHITECTURE.md` DP-XML-14）。
//!
//! パーサーは要素と属性をローカル名だけで見分け、開始で状態を立てて終了で戻す。別の名前空間の
//! 同名のものや、セルの中のセルのようなスキーマにない位置の要素を混ぜると、画面に見えている内容を
//! 検索から漏らせる。そこで、扱わない名前空間のものと、親子関係のおかしい要素は、ハンドラーに
//! 渡す前にここで落とす。宣言のない接頭辞と、名前空間のないものは通す。

use std::borrow::Cow;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{NamespaceError, NamespaceResolver, Prefix, PrefixDeclaration, QName};

/// 要素として扱う名前空間は、次の 5 つの一覧に分ける。一覧にないものが宣言されている要素は、
/// 開始と終了、直下の文字を読み飛ばす。完全一致で比べる（前方一致にすると、似た URI を使われる）。
/// Word・Excel・PowerPoint・ODF の名前空間は、パートの根が同じ形式のときだけ扱う。
/// **新しい要素を読むときは、その名前空間がここにあるかを確かめる。**
const WORD_NAMESPACES: &[&str] = &[
    // WordprocessingML（Transitional / Strict）、図形内テキスト、図形の位置指定
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
    "http://schemas.microsoft.com/office/word/2010/wordprocessingShape",
    "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup",
    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
    "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
];

/// SpreadsheetML と、その拡張（`x14`・`xm`）、スレッド形式のコメント
const EXCEL_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    "http://purl.oclc.org/ooxml/spreadsheetml/main",
    "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main",
    "http://schemas.microsoft.com/office/excel/2006/main",
    "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments",
];

/// PresentationML と `p14`
const POWERPOINT_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/presentationml/2006/main",
    "http://purl.oclc.org/ooxml/presentationml/main",
    "http://schemas.microsoft.com/office/powerpoint/2010/main",
];

/// どの形式のパートでも扱う名前空間
const COMMON_NAMESPACES: &[&str] = &[
    // 数式（`m:r`・`m:t`・`m:ctrlPr`）
    "http://schemas.openxmlformats.org/officeDocument/2006/math",
    "http://purl.oclc.org/ooxml/officeDocument/math",
    // DrawingML 本体、図形、グラフ、拡張グラフ、SmartArt、VML
    "http://schemas.openxmlformats.org/drawingml/2006/main",
    "http://purl.oclc.org/ooxml/drawingml/main",
    "http://schemas.openxmlformats.org/drawingml/2006/picture",
    "http://purl.oclc.org/ooxml/drawingml/picture",
    "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing",
    "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing",
    "http://schemas.microsoft.com/office/excel/2010/spreadsheetDrawing",
    "http://schemas.openxmlformats.org/drawingml/2006/chart",
    "http://purl.oclc.org/ooxml/drawingml/chart",
    "http://schemas.microsoft.com/office/drawing/2014/chartex",
    "http://schemas.openxmlformats.org/drawingml/2006/diagram",
    "http://purl.oclc.org/ooxml/drawingml/diagram",
    "urn:schemas-microsoft-com:vml",
    // MCE（`mc:Fallback`）
    "http://schemas.openxmlformats.org/markup-compatibility/2006",
];

/// rels、content types、docProps、秘密度ラベル。本文のパートでは読まない
const PACKAGE_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/package/2006/relationships",
    "http://schemas.openxmlformats.org/package/2006/content-types",
    "http://schemas.openxmlformats.org/package/2006/metadata/core-properties",
    "http://purl.org/dc/elements/1.1/",
    "http://purl.org/dc/terms/",
    "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties",
    "http://purl.oclc.org/ooxml/officeDocument/extendedProperties",
    "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties",
    "http://purl.oclc.org/ooxml/officeDocument/customProperties",
    "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes",
    "http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes",
    "http://schemas.microsoft.com/office/2020/mipLabelMetadata",
];

/// ODF の要素
const ODF_NAMESPACES: &[&str] = &[
    "urn:oasis:names:tc:opendocument:xmlns:office:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:text:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:table:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:style:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0",
];

/// 属性 `val` を接頭辞付きで読む名前空間（`w:val`）
const WML_ATTRIBUTE_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
];

/// 属性 `id` を接頭辞付きで読む名前空間（`r:id`）
const RELATIONSHIP_ATTRIBUTE_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    "http://purl.oclc.org/ooxml/officeDocument/relationships",
];

/// ODF の属性（`table:name`・`text:c`・`style:name`・`presentation:visibility` など）
const ODF_ATTRIBUTE_NAMESPACES: &[&str] = &[
    "urn:oasis:names:tc:opendocument:xmlns:text:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:table:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:style:1.0",
    "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0",
];

/// SmartArt。`dgm:t` は `a:p` を持つので、本文の `t` と区別する
const DIAGRAM_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/drawingml/2006/diagram",
    "http://purl.oclc.org/ooxml/drawingml/diagram",
];

/// `is_read_attribute` の最も長い名前（`number-columns-repeated`）の長さ。
const MAX_READ_ATTRIBUTE_LEN: usize = 23;

/// パーサーが読む属性のローカル名。扱わない名前空間の属性は、この名前と重なるときだけ落とす。
/// 重ならない属性（`xml:space`・`w14:paraId` など、ほとんどの段落や文字に付く）は結果に影響せず、
/// 落とすと要素を毎回作り直すことになり、検索が大幅に遅くなる。
/// **新しい属性を読むときは、その名前をここに足す。**
fn is_read_attribute(local_name: &str) -> bool {
    matches!(
        local_name,
        "Id" | "PartName"
            | "Target"
            | "TargetMode"
            | "Type"
            | "applyFont"
            | "c"
            | "date1904"
            | "descr"
            | "display"
            | "fontId"
            | "formatCode"
            | "hidden"
            | "id"
            | "is-hidden"
            | "localSheetId"
            | "max"
            | "min"
            | "name"
            | "note-class"
            | "numFmtId"
            | "number-columns-repeated"
            | "number-rows-repeated"
            | "r"
            | "ref"
            | "s"
            | "show"
            | "sqref"
            | "state"
            | "strike"
            | "strike-through-style"
            | "style-name"
            | "t"
            | "type"
            | "val"
            | "visibility"
    )
}

/// 属性の値の参照を解決する。参照がなければ複製しない
fn resolved(value: &str) -> Cow<'_, str> {
    if value.contains('&') {
        Cow::Owned(crate::xml_util::attr_str(value))
    } else {
        Cow::Borrowed(value)
    }
}

/// `bytes` に `needle` があるか。属性の部分は短いことが多く、途中で打ち切らない単純な走査のほうが速い。
fn has_byte(bytes: &[u8], needle: u8) -> bool {
    bytes.iter().fold(false, |found, &b| found | (b == needle))
}

/// `bytes` に `needle`（空でない）があるか。
fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes
        .iter()
        .enumerate()
        .any(|(i, &b)| b == needle[0] && bytes[i..].starts_with(needle))
}

/// 文書の形式。パートの根の名前空間で決まる。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Word,
    Excel,
    PowerPoint,
    Odf,
    /// rels・docProps など、本文でないパート
    Package,
}

/// 要素の名前空間の区分
#[derive(Clone, Copy, PartialEq, Eq)]
enum ElementClass {
    /// 一覧にない
    Foreign,
    /// 宣言の取り消し（名前空間がないのと同じ）
    Undeclared,
    Common,
    Only(Format),
}

/// 接頭辞付きの属性の名前空間の区分
#[derive(Clone, Copy, PartialEq, Eq)]
enum AttributeClass {
    Foreign,
    Undeclared,
    Wordprocessing,
    Relationships,
    Odf,
}

/// 宣言 1 つ分の、扱う名前空間かの判定結果。
struct Binding {
    /// `None` は既定の名前空間（`xmlns="…"`）
    prefix: Option<String>,
    element: ElementClass,
    attribute: AttributeClass,
    /// SmartArt の名前空間か
    diagram: bool,
}

impl Binding {
    /// `uri` は文字参照を解決した値
    fn new(prefix: Option<&str>, uri: &str) -> Self {
        let listed = |list: &[&str]| list.contains(&uri);
        // `xmlns:p=""` は束縛の取り消しで、宣言がないのと同じ
        let (element, attribute) = if uri.is_empty() {
            (ElementClass::Undeclared, AttributeClass::Undeclared)
        } else {
            let element = if listed(COMMON_NAMESPACES) {
                ElementClass::Common
            } else if listed(WORD_NAMESPACES) {
                ElementClass::Only(Format::Word)
            } else if listed(EXCEL_NAMESPACES) {
                ElementClass::Only(Format::Excel)
            } else if listed(POWERPOINT_NAMESPACES) {
                ElementClass::Only(Format::PowerPoint)
            } else if listed(ODF_NAMESPACES) {
                ElementClass::Only(Format::Odf)
            } else if listed(PACKAGE_NAMESPACES) {
                ElementClass::Only(Format::Package)
            } else {
                ElementClass::Foreign
            };
            let attribute = if listed(WML_ATTRIBUTE_NAMESPACES) {
                AttributeClass::Wordprocessing
            } else if listed(RELATIONSHIP_ATTRIBUTE_NAMESPACES) {
                AttributeClass::Relationships
            } else if listed(ODF_ATTRIBUTE_NAMESPACES) {
                AttributeClass::Odf
            } else {
                AttributeClass::Foreign
            };
            (element, attribute)
        };
        Self {
            prefix: prefix.map(str::to_owned),
            element,
            attribute,
            diagram: DIAGRAM_NAMESPACES.contains(&uri),
        }
    }
}

/// 有効な名前空間の束縛。宣言を持つ要素でだけ積み下ろしする。
///
/// 一覧との照合は宣言を読んだときに 1 回だけ行う。要素を読むたびに照合すると、長い URI を
/// 宣言しておくだけで、処理時間が URI の長さと要素の数の積になる。
/// `quick_xml::name::NamespaceResolver` は、束縛の数の上限などのエラーを検出するために使う
/// （`NsReader` は全要素で属性を走査するので使わない）。
struct Scopes {
    resolver: NamespaceResolver,
    /// 後の宣言ほど内側にある。先頭は予約済みの `xml`
    bindings: Vec<Binding>,
    /// 束縛を積んだ要素の深さ（根が 1）と、積む前の束縛の数
    declared_at: Vec<(usize, usize)>,
    /// 直前に引いた束縛の位置。同じ接頭辞が続くことが多いので、先に調べる。
    /// 束縛を積み下ろししたら無効にする（内側の宣言を見落とさないため）
    last: Option<usize>,
    /// パートの根の形式。`None` は、根から決まらないのですべての形式を扱う
    format: Option<RootFormat>,
}

/// 根の名前空間から決めた形式
#[derive(Clone, Copy)]
enum RootFormat {
    /// どの形式にも共通の名前空間（図形・グラフなど）
    Common,
    Only(Format),
}

impl Default for Scopes {
    fn default() -> Self {
        Self {
            resolver: NamespaceResolver::default(),
            bindings: vec![Binding::new(
                Some("xml"),
                "http://www.w3.org/XML/1998/namespace",
            )],
            declared_at: Vec::new(),
            last: None,
            format: None,
        }
    }
}

impl Scopes {
    #[inline]
    fn enter(&mut self, e: &BytesStart<'_>, depth: usize) -> Result<(), NamespaceError> {
        let raw = e.attributes_raw().as_bytes();
        // 部分文字列の検索は準備の処理が重いので、`xmlns` が必ず含むバイトで大半の要素を先に除く
        if has_byte(raw, b'x') && contains(raw, b"xmlns") {
            self.declare(e, depth)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn declare(&mut self, e: &BytesStart<'_>, depth: usize) -> Result<(), NamespaceError> {
        // 上限の超過などは、ここでエラーになる（以降の走査は束縛の数の上限で抑えられる）
        self.resolver.push(e)?;
        self.last = None;
        self.declared_at.push((depth, self.bindings.len()));
        let mut attributes = e.attributes();
        attributes.with_checks(false);
        // 解決器と同じく、壊れた属性があれば、その後ろの宣言は読まない
        for a in attributes.map_while(Result::ok) {
            if let Some(declaration) = a.key.as_namespace_binding() {
                let prefix = match declaration {
                    PrefixDeclaration::Default => None,
                    // `xml` は予約済みで、解決器も束縛を足さない
                    PrefixDeclaration::Named("xml") => continue,
                    PrefixDeclaration::Named(prefix) => Some(prefix),
                };
                // 宣言の値は原文のまま（文字参照が解決されていない）なので、解決してから
                // 比べる。そうしないと、正規の URI を参照で書くだけで要素が読み飛ばされる
                let uri = resolved(&a.value);
                self.bindings.push(Binding::new(prefix, &uri));
            }
        }
        Ok(())
    }

    /// 根の要素の名前空間で、パートの形式と構造の規則を決める。宣言がないときと一覧にないときは、
    /// 形式を決めない（すべての形式の名前空間を扱う）
    fn decide_format(&mut self, root: QName<'_>) -> Rules {
        let class = self.lookup(root.prefix()).map(|b| b.element);
        self.format = match class {
            Some(ElementClass::Common) => Some(RootFormat::Common),
            Some(ElementClass::Only(format)) => Some(RootFormat::Only(format)),
            Some(ElementClass::Foreign | ElementClass::Undeclared) | None => None,
        };
        match class {
            // 名前空間のないパートは、Office の文書ではないので選り分けない
            None | Some(ElementClass::Undeclared | ElementClass::Only(Format::Odf)) => {
                Rules::Unchecked
            }
            Some(ElementClass::Only(Format::Word)) => Rules::Word,
            Some(ElementClass::Only(Format::Excel)) => Rules::Excel,
            Some(
                ElementClass::Only(Format::PowerPoint | Format::Package)
                | ElementClass::Common
                | ElementClass::Foreign,
            ) => Rules::Other,
        }
    }

    /// この区分の名前空間の要素を、このパートで扱うか
    #[inline]
    fn handles(&self, class: ElementClass) -> bool {
        match class {
            ElementClass::Foreign => false,
            ElementClass::Undeclared | ElementClass::Common => true,
            ElementClass::Only(format) => match self.format {
                None => true,
                Some(RootFormat::Common) => false,
                Some(RootFormat::Only(root)) => root == format,
            },
        }
    }

    #[inline]
    fn leave(&mut self, depth: usize) {
        if let Some(&(declared, len)) = self.declared_at.last()
            && declared == depth
        {
            self.declared_at.pop();
            self.last = None;
            self.bindings.truncate(len);
            self.resolver.pop();
        }
    }

    fn lookup(&mut self, prefix: Option<Prefix<'_>>) -> Option<&Binding> {
        let prefix = prefix.map(Prefix::into_inner);
        let matches = |b: &Binding| b.prefix.as_deref() == prefix;
        let index = match self.last {
            Some(i) if matches(&self.bindings[i]) => i,
            _ => self.bindings.iter().rposition(matches)?,
        };
        self.last = Some(index);
        Some(&self.bindings[index])
    }

    /// 要素の名前に対応する束縛の位置
    #[inline]
    fn element_binding(&mut self, name: QName<'_>) -> Option<usize> {
        // 直前と同じ接頭辞なら、切り出しと検索を省く
        if let Some(i) = self.last {
            let name = name.as_ref().as_bytes();
            let same = match &self.bindings[i].prefix {
                Some(p) => name.get(p.len()) == Some(&b':') && name.starts_with(p.as_bytes()),
                None => !has_byte(name, b':'),
            };
            if same {
                return Some(i);
            }
        }
        self.lookup(name.prefix())?;
        self.last
    }

    /// 要素の名前空間を扱うか（`Err` は扱わない）。`Ok` の値は SmartArt の名前空間か
    #[inline]
    fn judge_element(&mut self, name: QName<'_>) -> Result<bool, Foreign> {
        let Some(i) = self.element_binding(name) else {
            return Ok(false);
        };
        let binding = &self.bindings[i];
        if self.handles(binding.element) {
            Ok(binding.diagram)
        } else {
            Err(Foreign)
        }
    }

    /// 属性を残すか。`xmlns:*` の宣言も、ローカル名が読む属性の名前と重なれば落とす。
    fn keeps_attribute(&mut self, key: QName<'_>) -> bool {
        if !is_read_attribute(key.local_name().as_ref()) {
            return true;
        }
        if key.as_namespace_binding().is_some() {
            return false;
        }
        let Some(prefix) = key.prefix() else {
            return true;
        };
        let Some(class) = self.lookup(Some(prefix)).map(|b| b.attribute) else {
            return true;
        };
        match class {
            AttributeClass::Undeclared => true,
            AttributeClass::Odf => self.handles(ElementClass::Only(Format::Odf)),
            AttributeClass::Wordprocessing => {
                key.local_name().as_ref() == "val" && self.handles(ElementClass::Only(Format::Word))
            }
            AttributeClass::Relationships => key.local_name().as_ref() == "id",
            AttributeClass::Foreign => false,
        }
    }

    /// 落とす属性がありうるか。属性を解析せずに `:` の前後だけを見る。
    ///
    /// ほとんどの要素をここで除くための下調べで、値の中の `:` に反応して `true` を返すことは
    /// あるが、落とす属性があるのに `false` を返すことはない。
    fn may_have_foreign_attribute(&mut self, raw: &str) -> bool {
        let is_boundary = |b: &u8| b.is_ascii_whitespace() || matches!(b, b'=' | b'"' | b'\'');
        let bytes = raw.as_bytes();
        let mut from = 0;
        while let Some(colon) = bytes[from..].iter().position(|&b| b == b':') {
            let colon = from + colon;
            from = colon + 1;
            // 読む名前より長ければ対象外。`:` を並べた長い名前で、`:` ごとに末尾まで
            // 走査して処理時間が 2 次で増えるのも防ぐ
            let limit = bytes.len().min(from + MAX_READ_ATTRIBUTE_LEN + 1);
            let end = bytes[from..limit]
                .iter()
                .position(is_boundary)
                .map(|n| from + n);
            if let Some(end) = end
                && is_read_attribute(&raw[from..end])
            {
                let start = bytes[..colon]
                    .iter()
                    .rposition(is_boundary)
                    .map_or(0, |n| n + 1);
                if !self.keeps_attribute(QName(&raw[start..end])) {
                    return true;
                }
            }
        }
        false
    }

    /// 落とす属性があるときだけ、残りの属性で作り直した要素を返す。値は原文のまま写す。
    fn without_foreign_attributes(&mut self, e: &BytesStart<'_>) -> Option<BytesStart<'static>> {
        let raw = e.attributes_raw();
        if !has_byte(raw.as_bytes(), b':') || !self.may_have_foreign_attribute(raw) {
            return None;
        }
        // 重複の検査は属性の数の 2 乗かかるので行わない（ハンドラーの読み取りは今までどおり行う）
        let mut attributes = e.attributes();
        attributes.with_checks(false);
        if attributes
            .clone()
            .flatten()
            .all(|a| self.keeps_attribute(a.key))
        {
            return None;
        }
        let qname = e.name();
        let name = qname.as_ref();
        let mut content = String::with_capacity(name.len() + raw.len());
        content.push_str(name);
        for a in attributes.flatten() {
            if self.keeps_attribute(a.key) {
                // 原文の値は、元の引用符を含まない
                let quote = if a.value.contains('"') { '\'' } else { '"' };
                content.push(' ');
                content.push_str(a.key.as_ref());
                content.push('=');
                content.push(quote);
                content.push_str(&a.value);
                content.push(quote);
            }
        }
        Some(BytesStart::from_content(Cow::Owned(content), name.len()))
    }
}

/// 扱わない名前空間の要素
struct Foreign;

/// パートの形式ごとの、構造の規則の種類
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Rules {
    Word,
    Excel,
    /// ODF と、根に名前空間がないパート。構造の規則を使わず、直下の文字も落とさない
    #[default]
    Unchecked,
    /// PowerPoint と、根が共通の名前空間か一覧にない名前空間のパート
    Other,
}

/// 構造の規則で追跡する要素の種類。1 ビットが 1 種類で、同じ形式の中で重ならなければよい
mod kind {
    /// 扱わない名前空間の要素と、`ext`
    pub(super) const WALL: u32 = 1;
    // Excel
    pub(super) const ROW: u32 = 1 << 1;
    pub(super) const C: u32 = 1 << 2;
    pub(super) const V: u32 = 1 << 3;
    pub(super) const F: u32 = 1 << 4;
    pub(super) const IS: u32 = 1 << 5;
    pub(super) const SI: u32 = 1 << 6;
    pub(super) const FONTS: u32 = 1 << 7;
    pub(super) const FONT: u32 = 1 << 8;
    pub(super) const CELL_XFS: u32 = 1 << 9;
    pub(super) const XF: u32 = 1 << 10;
    pub(super) const NUM_FMTS: u32 = 1 << 11;
    pub(super) const NUM_FMT: u32 = 1 << 12;
    pub(super) const CONDITIONAL_FORMATTING: u32 = 1 << 13;
    pub(super) const CF_RULE: u32 = 1 << 14;
    pub(super) const FORMULA: u32 = 1 << 15;
    pub(super) const DATA_VALIDATION: u32 = 1 << 16;
    pub(super) const VALIDATION_FORMULA: u32 = 1 << 17;
    pub(super) const DEFINED_NAME: u32 = 1 << 18;
    pub(super) const HEADER_FOOTER: u32 = 1 << 19;
    // Word
    pub(super) const TBL: u32 = 1 << 20;
    pub(super) const TR: u32 = 1 << 21;
    pub(super) const TC: u32 = 1 << 22;
    // PowerPoint と共通
    pub(super) const P: u32 = 1 << 23;
    pub(super) const PPT_COMMENT_TEXT: u32 = 1 << 24;
    // 複数の形式
    /// 文字の要素（`t`・`instrText`・`delText`）
    pub(super) const T: u32 = 1 << 25;
    pub(super) const R: u32 = 1 << 26;
    pub(super) const RPR: u32 = 1 << 27;
    pub(super) const COMMENT: u32 = 1 << 28;
    /// 文字だけを持ち、子要素を持たない要素。`formula1` は x14 で `xm:f` を持つので含めない
    pub(super) const TEXT_ONLY: u32 =
        T | V | F | FORMULA | DEFINED_NAME | HEADER_FOOTER | PPT_COMMENT_TEXT;
}

/// 要素 1 つ分の構造の規則
struct Rule {
    /// スタックに積む種類。0 は積まない
    push: u32,
    /// 祖先がこの中のどれかなら、要素を中身ごと落とす。`kind::WALL` を含むときは壁も含めて
    /// 一番近い祖先を、含まないときは壁を飛ばして一番近い祖先を見る
    drop_under: u32,
}

/// 追跡する要素なら、その規則を返す。
///
/// 祖先がこの表にない要素なら落とさない（知らない親の下にあるだけでは落とさない）。
/// **要素を追跡対象に足すときは、ほかの要素の `drop_under` にも足すかを確かめる。** 足さないと、
/// その要素を間に挟むだけで規則をすり抜ける。
fn rule(rules: Rules, local_name: &str) -> Option<Rule> {
    use kind::*;
    let rule = |push, drop_under| Some(Rule { push, drop_under });
    // 正規の親が `parents` のどれかか、追跡している祖先がない要素
    let child_of = |push, parents: u32| rule(push, !parents);
    // 同じく。壁の中に置かれることがある要素
    let child_of_across_walls = |push, parents: u32| rule(push, !(parents | WALL));
    match (rules, local_name) {
        (Rules::Unchecked, _) => None,
        (_, "ext") => rule(WALL, 0),

        (Rules::Excel, "row") => child_of(ROW, 0),
        (Rules::Excel, "c") => child_of(C, ROW),
        // 外部参照の `cell` は追跡しないので、`v` は `row` の下にも現れる
        (Rules::Excel, "v") => child_of(V, C | ROW),
        (Rules::Excel, "is") => child_of(IS, C),
        // x14 の `xm:f` は `ext` の中にあるので、壁は数えない
        (Rules::Excel, "f") => child_of_across_walls(
            F,
            C | CONDITIONAL_FORMATTING | CF_RULE | DATA_VALIDATION | VALIDATION_FORMULA,
        ),
        // `c` は、`is` を省いた `<c t="inlineStr"><t>` のため
        (Rules::Excel, "t") => child_of(T, C | IS | SI | COMMENT),
        (Rules::Excel, "si") => child_of(SI, 0),
        (Rules::Excel, "rPr") => child_of(RPR, C | IS | SI | COMMENT),
        (Rules::Excel, "strike") => child_of(0, RPR | FONT),
        (Rules::Excel, "fonts") => child_of(FONTS, 0),
        (Rules::Excel, "font") => child_of(FONT, FONTS),
        (Rules::Excel, "cellXfs") => child_of(CELL_XFS, 0),
        (Rules::Excel, "xf") => child_of(XF, CELL_XFS),
        (Rules::Excel, "numFmts") => child_of(NUM_FMTS, 0),
        (Rules::Excel, "numFmt") => child_of(NUM_FMT, NUM_FMTS),
        (Rules::Excel, "comment") => child_of_across_walls(COMMENT, 0),
        // 内容を持たず、指定だけで検索の結果を変える要素
        (Rules::Excel, "col" | "workbookPr") => child_of(0, 0),
        // x14 の条件付き書式と入力規則は `ext` の中にある
        (Rules::Excel, "conditionalFormatting") => child_of_across_walls(CONDITIONAL_FORMATTING, 0),
        (Rules::Excel, "cfRule") => child_of_across_walls(CF_RULE, CONDITIONAL_FORMATTING),
        (Rules::Excel, "formula") => child_of_across_walls(FORMULA, CF_RULE),
        (Rules::Excel, "dataValidation") => child_of_across_walls(DATA_VALIDATION, 0),
        (Rules::Excel, "formula1" | "formula2") => {
            child_of_across_walls(VALIDATION_FORMULA, DATA_VALIDATION)
        }
        (Rules::Excel, "definedName") => child_of_across_walls(DEFINED_NAME, 0),
        (
            Rules::Excel,
            "oddHeader" | "oddFooter" | "evenHeader" | "evenFooter" | "firstHeader" | "firstFooter",
        ) => child_of_across_walls(HEADER_FOOTER, 0),

        // 段落と run の入れ子はハンドラーが退避する
        (Rules::Word, "t" | "instrText" | "delText") => rule(T, T | RPR),
        (Rules::Word, "r") => rule(R, T | RPR),
        // 壁のすぐ下の `rPr` と書式は、扱わない名前空間の要素の中の指定
        (Rules::Word, "rPr") => rule(RPR, WALL | T),
        (Rules::Word, "strike" | "dstrike" | "vanish") => rule(0, WALL | T),
        (Rules::Word, "tbl") => rule(TBL, T | RPR | TBL | TR),
        (Rules::Word, "tr") => child_of_across_walls(TR, TBL),
        (Rules::Word, "tc") => child_of_across_walls(TC, TR),
        (Rules::Word, "comment") => child_of_across_walls(COMMENT, 0),

        (Rules::Other, "p") => rule(P, P | R | T | RPR | PPT_COMMENT_TEXT),
        (Rules::Other, "r") => rule(R, T | RPR | PPT_COMMENT_TEXT),
        (Rules::Other, "t") => rule(T, T | RPR),
        (Rules::Other, "rPr") => rule(RPR, WALL | T),
        // 従来形式のコメントの本文（`p:text`）
        (Rules::Other, "text") => rule(PPT_COMMENT_TEXT, P | R | T | RPR | PPT_COMMENT_TEXT),

        _ => None,
    }
}

/// スタックに積んだ、開いている要素
struct Open {
    depth: usize,
    kind: u32,
    /// 自身を含めて一番近い、壁でない要素の種類（なければ 0）。壁を飛ばすときに、
    /// スタックをさかのぼらずに引く
    nearest: u32,
}

/// 要素の扱い
enum Verdict {
    /// ハンドラーに渡す。値はスタックに積む種類（0 は積まない）
    Read(u32),
    /// タグと直下の文字を落とし、子要素は渡す
    SkipTag,
    /// 開始から終了まで渡さない
    SkipContents,
}

/// 扱わない名前空間のものと、親子関係のおかしい要素を選り分ける `Reader`。
pub(crate) struct FilteringReader<'i> {
    reader: Reader<&'i [u8]>,
    scopes: Scopes,
    rules: Rules,
    depth: usize,
    /// 追跡している開いた要素と壁
    open: Vec<Open>,
    /// 読み飛ばした、まだ閉じていない要素の深さ。終了の判定を開始と必ず一致させる
    foreign_depths: Vec<usize>,
    /// 中身ごと読み飛ばしている要素の深さ
    skipped_depth: Option<usize>,
}

impl<'i> FilteringReader<'i> {
    pub(crate) fn new(reader: Reader<&'i [u8]>) -> Self {
        Self {
            reader,
            scopes: Scopes::default(),
            rules: Rules::default(),
            depth: 0,
            open: Vec::new(),
            foreign_depths: Vec::new(),
            skipped_depth: None,
        }
    }

    pub(crate) fn buffer_position(&self) -> u64 {
        self.reader.buffer_position()
    }

    /// 次のイベントを読み、`(イベント, ハンドラーに渡さないイベントか)` を返す。
    ///
    /// 開始・空要素からは、扱わない属性を落としてある。2 つ目が `true` になるのは次のもの。
    /// 深さは呼び出し側で数える。終了の判定は、対になる開始の判定と一致する。
    /// - 扱わない名前空間の要素の開始・終了・空要素と、直下の文字・CDATA・実体参照
    /// - 親子関係のおかしい要素の、開始から終了までのすべてのイベント
    ///
    /// 束縛の数の上限など、名前空間の解決の失敗は `Err` になる。
    #[inline]
    pub(crate) fn read_event(&mut self) -> quick_xml::Result<(Event<'i>, bool)> {
        Ok(match self.reader.read_event()? {
            Event::Start(e) => {
                self.depth += 1;
                self.scopes.enter(&e, self.depth)?;
                if self.skipped_depth.is_some() {
                    return Ok((Event::Start(e), true));
                }
                let (e, verdict) = self.judge(e, self.depth);
                match verdict {
                    Verdict::Read(push) => {
                        if push != 0 {
                            self.push(push);
                        }
                        (Event::Start(e), false)
                    }
                    Verdict::SkipTag => {
                        self.foreign_depths.push(self.depth);
                        self.push(kind::WALL);
                        (Event::Start(e), true)
                    }
                    Verdict::SkipContents => {
                        self.skipped_depth = Some(self.depth);
                        (Event::Start(e), true)
                    }
                }
            }
            Event::Empty(e) => {
                let depth = self.depth + 1;
                self.scopes.enter(&e, depth)?;
                let (e, skip) = if self.skipped_depth.is_some() {
                    (e, true)
                } else {
                    let (e, verdict) = self.judge(e, depth);
                    (e, !matches!(verdict, Verdict::Read(_)))
                };
                self.scopes.leave(depth);
                (Event::Empty(e), skip)
            }
            Event::End(e) => {
                let skip = if self.skipped_depth.is_some() {
                    self.skipped_depth.take_if(|d| *d == self.depth);
                    true
                } else {
                    self.open.pop_if(|o| o.depth == self.depth);
                    self.foreign_depths.pop_if(|d| *d == self.depth).is_some()
                };
                self.scopes.leave(self.depth);
                self.depth = self.depth.saturating_sub(1);
                (Event::End(e), skip)
            }
            other => {
                // 扱わない名前空間の要素の直下の文字は、外側の要素のものではない
                let in_foreign = self.foreign_depths.last() == Some(&self.depth)
                    && self.rules != Rules::Unchecked;
                (other, self.skipped_depth.is_some() || in_foreign)
            }
        })
    }

    fn push(&mut self, kind: u32) {
        let nearest = if kind == kind::WALL {
            self.open.last().map_or(0, |o| o.nearest)
        } else {
            kind
        };
        self.open.push(Open {
            depth: self.depth,
            kind,
            nearest,
        });
    }

    #[inline]
    fn judge(&mut self, e: BytesStart<'i>, depth: usize) -> (BytesStart<'i>, Verdict) {
        if depth == 1 {
            self.rules = self.scopes.decide_format(e.name());
        }
        let verdict = match self.scopes.judge_element(e.name()) {
            Err(Foreign) => Verdict::SkipTag,
            Ok(diagram) => self.judge_structure(e.name().local_name().as_ref(), diagram),
        };
        match self.scopes.without_foreign_attributes(&e) {
            Some(filtered) => (filtered, verdict),
            None => (e, verdict),
        }
    }

    /// 親子関係の規則に当てはめる
    #[inline]
    fn judge_structure(&self, local_name: &str, diagram: bool) -> Verdict {
        let (innermost, nearest) = self.open.last().map_or((0, 0), |o| (o.kind, o.nearest));
        // 文字だけの要素の中では、追跡しない要素も落とす。渡すと、中の文字が外側の文字に混ざる
        if nearest & kind::TEXT_ONLY != 0 {
            return Verdict::SkipContents;
        }
        let Some(rule) = rule(self.rules, local_name) else {
            return Verdict::Read(0);
        };
        let ancestor = if rule.drop_under & kind::WALL != 0 {
            innermost
        } else {
            nearest
        };
        // x14 の `xm:f` は壁の中にあるが、セルの中の壁にはない
        let wrapped_in_cell = rule.push == kind::F
            && self.rules == Rules::Excel
            && innermost == kind::WALL
            && nearest == kind::C;
        if rule.drop_under & ancestor != 0 || wrapped_in_cell {
            Verdict::SkipContents
        } else if diagram && rule.push == kind::T {
            // `dgm:t` は段落を持つので、祖先として数えない
            Verdict::Read(0)
        } else {
            Verdict::Read(rule.push)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 読み飛ばさないイベントを `+名前 属性`・`-名前` の形で並べる
    fn events(xml: &str) -> Vec<String> {
        let mut reader = FilteringReader::new(Reader::from_str(xml));
        let mut out = Vec::new();
        loop {
            match reader.read_event().unwrap() {
                (Event::Eof, _) => return out,
                (_, true) => {}
                (Event::Start(e) | Event::Empty(e), false) => out.push(format!("+{}", &*e)),
                (Event::End(e), false) => out.push(format!("-{}", e.name().as_ref())),
                _ => {}
            }
        }
    }

    /// `events` から属性を除き、`+名前`・`-名前` だけにする
    fn names(xml: &str) -> Vec<String> {
        events(xml)
            .iter()
            .map(|e| e.split_whitespace().next().unwrap().to_string())
            .collect()
    }

    /// (要素, 落とすかを決める祖先の集合, 壁の下で落とすか)
    type RuleCase<'a> = (&'a str, Result<&'a [&'a str], &'a [&'a str]>, bool);

    /// 親子の組ごとの扱いを確かめる。
    /// 集合は `Ok` なら「これ以外の下では落とす」、`Err` なら「この下では落とす」
    fn check_rules(ns: &str, parents: &[&str], table: &[RuleCase]) {
        let delivered = |body: &str| {
            let xml = format!(r#"<root xmlns="{ns}" xmlns:x="urn:x">{body}</root>"#);
            events(&xml).iter().any(|e| e.ends_with(r#" k="1""#))
        };
        for &(child, ancestors, dropped_under_wall) in table {
            let element = format!(r#"<{child} k="1"/>"#);
            let wrapped = format!("<x:z>{element}</x:z>");
            assert!(delivered(&element), "{child}");
            assert_eq!(delivered(&wrapped), !dropped_under_wall, "壁の中の {child}");
            for &parent in parents {
                let allowed = match ancestors {
                    Ok(list) => list.contains(&parent),
                    Err(list) => !list.contains(&parent),
                };
                let direct = format!("<{parent}>{element}</{parent}>");
                assert_eq!(delivered(&direct), allowed, "{parent} の下の {child}");
                let across = format!("<{parent}>{wrapped}</{parent}>");
                // セルの中の壁に、正規の `f` はない
                let wrapped_in_cell = (parent, child) == ("c", "f");
                assert_eq!(
                    delivered(&across),
                    allowed && !dropped_under_wall && !wrapped_in_cell,
                    "{parent} の下の壁の中の {child}"
                );
            }
        }
    }

    #[test]
    fn excel_elements_are_dropped_under_unexpected_parents() {
        const F: &[&str] = &[
            "c",
            "conditionalFormatting",
            "cfRule",
            "dataValidation",
            "formula1",
            "formula2",
        ];
        const TEXT: &[&str] = &["c", "is", "si", "comment"];
        let parents = [
            "row",
            "c",
            "v",
            "is",
            "f",
            "t",
            "si",
            "rPr",
            "fonts",
            "font",
            "cellXfs",
            "xf",
            "numFmts",
            "numFmt",
            "comment",
            "conditionalFormatting",
            "cfRule",
            "formula",
            "dataValidation",
            "formula1",
            "formula2",
            "definedName",
            "oddHeader",
        ];
        check_rules(
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            &parents,
            &[
                ("row", Ok(&[]), true),
                ("c", Ok(&["row"]), true),
                ("v", Ok(&["c", "row"]), true),
                ("is", Ok(&["c"]), true),
                ("f", Ok(F), false),
                ("t", Ok(TEXT), true),
                ("si", Ok(&[]), true),
                ("rPr", Ok(TEXT), true),
                ("strike", Ok(&["rPr", "font"]), true),
                ("fonts", Ok(&[]), true),
                ("font", Ok(&["fonts"]), true),
                ("cellXfs", Ok(&[]), true),
                ("xf", Ok(&["cellXfs"]), true),
                ("numFmts", Ok(&[]), true),
                ("numFmt", Ok(&["numFmts"]), true),
                ("col", Ok(&[]), true),
                ("workbookPr", Ok(&[]), true),
                ("comment", Ok(&[]), false),
                ("conditionalFormatting", Ok(&[]), false),
                ("cfRule", Ok(&["conditionalFormatting"]), false),
                ("formula", Ok(&["cfRule"]), false),
                ("dataValidation", Ok(&[]), false),
                ("formula1", Ok(&["dataValidation"]), false),
                ("formula2", Ok(&["dataValidation"]), false),
                ("definedName", Ok(&[]), false),
                ("oddHeader", Ok(&[]), false),
            ],
        );
    }

    #[test]
    fn word_elements_are_dropped_under_unexpected_parents() {
        const RUN: &[&str] = &["t", "instrText", "delText", "rPr"];
        const FORMAT: &[&str] = &["t", "instrText", "delText"];
        let parents = [
            "t",
            "instrText",
            "delText",
            "r",
            "rPr",
            "tbl",
            "tr",
            "tc",
            "comment",
        ];
        check_rules(
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            &parents,
            &[
                ("t", Err(RUN), false),
                ("instrText", Err(RUN), false),
                ("delText", Err(RUN), false),
                ("r", Err(RUN), false),
                ("rPr", Err(FORMAT), true),
                ("strike", Err(FORMAT), true),
                ("dstrike", Err(FORMAT), true),
                ("vanish", Err(FORMAT), true),
                (
                    "tbl",
                    Err(&["t", "instrText", "delText", "rPr", "tbl", "tr"]),
                    false,
                ),
                ("tr", Ok(&["tbl"]), false),
                ("tc", Ok(&["tr"]), false),
                ("comment", Ok(&[]), false),
            ],
        );
    }

    #[test]
    fn presentation_and_drawing_elements_are_dropped_under_unexpected_parents() {
        const PARAGRAPH: &[&str] = &["p", "r", "t", "rPr", "text"];
        check_rules(
            "http://schemas.openxmlformats.org/presentationml/2006/main",
            &["p", "r", "t", "rPr", "text"],
            &[
                ("p", Err(PARAGRAPH), false),
                ("r", Err(&["t", "rPr", "text"]), false),
                ("t", Err(&["t", "rPr", "text"]), false),
                ("rPr", Err(&["t", "text"]), true),
                ("text", Err(PARAGRAPH), false),
            ],
        );
    }

    /// 文字だけを持つ要素の中では、規則の表にない要素も落とす
    #[test]
    fn untracked_elements_inside_text_elements_are_dropped() {
        const SML: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        const WML: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        const PML: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
        for (ns, parent, dropped) in [
            (SML, "t", true),
            (SML, "v", true),
            (SML, "f", true),
            (SML, "formula", true),
            (SML, "definedName", true),
            (SML, "oddHeader", true),
            (WML, "t", true),
            (PML, "text", true),
            // 子要素を持つ
            (SML, "formula1", false),
            (SML, "c", false),
            (WML, "r", false),
        ] {
            let xml = format!(r#"<root xmlns="{ns}"><{parent}><other/></{parent}></root>"#);
            let delivered = names(&xml).contains(&"+other".to_string());
            assert_eq!(delivered, !dropped, "{parent}");
        }
    }

    /// 開始と終了の判定は、要素自身が宣言した名前空間でも一致する
    #[test]
    fn start_and_end_agree_on_namespace_declared_on_the_element() {
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let xml = format!(
            r#"<w:a xmlns:w="{w}"><w:b xmlns:w="urn:x"><c xmlns="urn:y"/></w:b><w:d></w:d></w:a>"#
        );
        assert_eq!(names(&xml), ["+w:a", "+w:d", "-w:d", "-w:a"]);
    }

    /// 宣言は、その要素の中でだけ有効（空要素と、同じ接頭辞の宣言し直しを含む）
    #[test]
    fn declaration_goes_out_of_scope_with_its_element() {
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let xml = format!(
            r#"<a><b xmlns:x="urn:x"/><x:c/><x:d xmlns:x="{w}"><e xmlns:x="urn:x"></e><x:f/></x:d><x:g/></a>"#
        );
        assert_eq!(
            names(&xml),
            [
                "+a", "+b", "+x:c", "+x:d", "+e", "-e", "+x:f", "-x:d", "+x:g", "-a"
            ]
        );
    }

    #[test]
    fn rebuilt_attributes_keep_raw_values_and_quotes() {
        let xml = r#"<a p='say "hi" &amp; bye' xmlns:x="urn:x" x:t="1" x:q="3" u:r="2"/>"#;
        assert_eq!(
            events(xml),
            [r#"+a p='say "hi" &amp; bye' xmlns:x="urn:x" x:q="3" u:r="2""#]
        );
    }

    /// 書き方が変わっていても、読む名前と重なる属性を落とす（下調べで見落とさない）
    #[test]
    fn foreign_attribute_is_dropped_however_it_is_written() {
        for attrs in [
            r#"x:t="n""#,
            "x:t='n'",
            r#"x:t = "n""#,
            "\n\tx:t\n=\n\"n\"",
            r#"p="a:b" x:t="n""#,
            r#"p="x" xml:space="preserve" x:q="1" x:t="n""#,
            r#"w:val="1" x:t="n""#,
            r#"xmlns:t="urn:z""#,
        ] {
            let xml = format!(
                r#"<a xmlns:x="urn:x" xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><b {attrs} t="s"/></a>"#
            );
            let mut reader = FilteringReader::new(Reader::from_str(&xml));
            reader.read_event().unwrap();
            let (Event::Empty(e), false) = reader.read_event().unwrap() else {
                panic!("{attrs}");
            };
            let read: Vec<_> = e
                .attributes()
                .flatten()
                .filter(|a| a.key.local_name().as_ref() == "t")
                .map(|a| a.value.to_string())
                .collect();
            assert_eq!(read, ["s"], "{attrs}");
        }
    }

    /// 最も長い名前の属性も落とす（`MAX_READ_ATTRIBUTE_LEN` が短すぎない）
    #[test]
    fn longest_read_attribute_is_dropped() {
        let xml = r#"<a xmlns:x="urn:x"><b x:number-columns-repeated="9"/></a>"#;
        assert_eq!(events(xml), [r#"+a xmlns:x="urn:x""#, "+b", "-a"]);
        assert_eq!("number-columns-repeated".len(), MAX_READ_ATTRIBUTE_LEN);
    }

    /// `:` を大量に含む属性でも、処理時間が 2 次で増えない（2 次なら数分かかる長さ）
    #[test]
    fn attribute_with_many_colons_is_scanned_in_linear_time() {
        let colons = ":".repeat(1_000_000);
        for attr in [format!("a{colons}=\"1\""), format!("p=\"{colons}\"")] {
            let started = std::time::Instant::now();
            assert_eq!(events(&format!("<a {attr}/>")).len(), 1);
            assert!(started.elapsed().as_secs() < 10);
        }
    }

    /// 同じ接頭辞が続いても、宣言し直した範囲では新しい宣言で判定する
    #[test]
    fn repeated_prefix_follows_the_innermost_declaration() {
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let xml = format!(
            r#"<x:a xmlns:x="{w}" xmlns="{w}"><x:b/><x:c xmlns:x="urn:x"><x:d/><xx:e/><f/></x:c><x:g/><h/><i xmlns="urn:y"><j/></i><k/></x:a>"#
        );
        assert_eq!(
            names(&xml),
            ["+x:a", "+x:b", "+xx:e", "+f", "+x:g", "+h", "+k", "-x:a"]
        );
    }

    /// 落とす属性がなければ、元の要素をそのまま返す
    #[test]
    fn element_without_foreign_attribute_is_not_rebuilt() {
        let xml = r#"<a ref="A1:B2"  u:r='2'/>"#;
        assert_eq!(events(xml), [r#"+a ref="A1:B2"  u:r='2'"#]);
    }
}
