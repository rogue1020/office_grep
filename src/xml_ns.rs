//! 名前空間で要素と属性を選り分ける（`ARCHITECTURE.md` DP-XML-14）。
//!
//! パーサーは要素と属性をローカル名だけで見分け、開始で状態を立てて終了で戻す。別の名前空間の
//! 同名のものや、セルの中のセルのようなスキーマにない位置の要素を混ぜると、画面に見えている内容を
//! 検索から漏らせる。そこで、扱わない名前空間のもの、名前空間が定義していない名前の要素と属性、
//! 親子関係のおかしい要素は、ハンドラーに渡す前にここで落とす。宣言のない接頭辞のものは通す。
//! 名前空間のない要素は、根の形式が決まるパートでは、パーサーが読む名前のものだけ落とす。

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

/// 属性 `val`・`fldCharType` を接頭辞付きで読む名前空間（`w:val`）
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
    // `draw:style-name`（非表示スライドのスタイルの参照）
    "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0",
];

/// SmartArt。`dgm:t` は `a:p` を持つので、本文の `t` と区別する
const DIAGRAM_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/drawingml/2006/diagram",
    "http://purl.oclc.org/ooxml/drawingml/diagram",
];

/// `is_read_attribute` の最も長い名前（`default-cell-style-name`・`number-columns-repeated`・`text-line-through-style`）の長さ。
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
            | "default-cell-style-name"
            | "descr"
            | "display"
            | "family"
            | "fldCharType"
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
            | "parent-style-name"
            | "r"
            | "ref"
            | "s"
            | "show"
            | "sqref"
            | "state"
            | "strike"
            | "style-name"
            | "t"
            | "text-line-through-style"
            | "text-line-through-type"
            | "type"
            | "val"
            | "visibility"
    )
}

/// パーサーが読む要素のローカル名。名前空間が定義していない名前なら、その要素は落とす。
/// `cNvPr` は図形の各名前空間が正規に持つので含めない。
/// **新しい要素を読むときは、その名前をここと `vocabulary_of` に足す。**
fn is_read_element(local_name: &str) -> bool {
    matches!(
        local_name,
        "Company"
            | "Fallback"
            | "Manager"
            | "Relationship"
            | "a"
            | "annotation"
            | "automatic-styles"
            | "body"
            | "br"
            | "c"
            | "cellXfs"
            | "cfRule"
            | "col"
            | "comment"
            | "conditionalFormatting"
            | "covered-table-cell"
            | "cr"
            | "creator"
            | "ctrlPr"
            | "dataValidation"
            | "definedName"
            | "del"
            | "delText"
            | "description"
            | "docPr"
            | "drawing-page-properties"
            | "evenFooter"
            | "evenHeader"
            | "f"
            | "firstFooter"
            | "firstHeader"
            | "fld"
            | "fldChar"
            | "font"
            | "fonts"
            | "formula"
            | "formula1"
            | "formula2"
            | "h"
            | "hidden-paragraph"
            | "hidden-text"
            | "instrText"
            | "keywords"
            | "line-break"
            | "master-page"
            | "master-styles"
            | "note"
            | "note-body"
            | "note-citation"
            | "notes"
            | "numFmt"
            | "numFmts"
            | "oddFooter"
            | "oddHeader"
            | "p"
            | "page"
            | "ph"
            | "property"
            | "r"
            | "rPh"
            | "rPr"
            | "rPrChange"
            | "row"
            | "ruby-text"
            | "s"
            | "section"
            | "shapes"
            | "sheet"
            | "si"
            | "slicer"
            | "sld"
            | "sldId"
            | "sp"
            | "span"
            | "strike"
            | "style"
            | "styles"
            | "subject"
            | "t"
            | "tab"
            | "table"
            | "table-cell"
            | "table-column"
            | "table-properties"
            | "table-row"
            | "tbl"
            | "tc"
            | "text"
            | "text-box"
            | "text-properties"
            | "title"
            | "tr"
            | "txbx"
            | "txbxContent"
            | "v"
            | "vanish"
            | "workbookPr"
            | "xf"
    )
}

/// 読む要素の名前のうち、名前空間が定義しているもの。関数は `matches!` で名前を調べる
/// （一覧との順次比較は、要素の多いファイルで目立って遅い）
#[derive(Clone, Copy)]
enum Names {
    /// 照合しない
    All,
    /// `Fallback`（`mc` の要素）のほかはすべて
    NoFallback,
    Except(fn(&str) -> bool),
    Only(fn(&str) -> bool),
}

impl Names {
    #[inline]
    fn allows(self, local_name: &str) -> bool {
        match self {
            Self::All => true,
            Self::NoFallback => local_name != "Fallback",
            Self::Except(excluded) => !excluded(local_name),
            // よく現れる名前は定義しているものにあるので、先に調べる
            Self::Only(defined) => defined(local_name) || !is_read_element(local_name),
        }
    }
}

/// 名前や属性の扱いが、ほかと違う名前空間の区分
#[derive(Clone, Copy, PartialEq, Eq)]
enum Vocabulary {
    Wordprocessing,
    Spreadsheet,
    DrawingMl,
    /// `mc`。どのパートでも `Fallback` を読む
    Compatibility,
    Odf(Odf),
    Other,
}

/// ODF の名前空間
#[derive(Clone, Copy, PartialEq, Eq)]
enum Odf {
    Office,
    Text,
    Table,
    Style,
    Drawing,
    Presentation,
}

fn is_chart_name(local_name: &str) -> bool {
    matches!(
        local_name,
        "v" | "f"
            | "h"
            | "title"
            | "style"
            | "numFmt"
            | "oddHeader"
            | "oddFooter"
            | "evenHeader"
            | "evenFooter"
            | "firstHeader"
            | "firstFooter"
    )
}

/// 名前空間の区分と、定義している読む要素の名前。パッケージはすべて許す
fn vocabulary_of(uri: &str) -> (Vocabulary, Names) {
    use Names::Only;
    use Vocabulary::Other;
    match uri {
        "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
        | "http://purl.oclc.org/ooxml/wordprocessingml/main" => {
            (Vocabulary::Wordprocessing, Names::NoFallback)
        }
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
        | "http://purl.oclc.org/ooxml/spreadsheetml/main" => {
            (Vocabulary::Spreadsheet, Names::NoFallback)
        }
        "http://schemas.openxmlformats.org/presentationml/2006/main"
        | "http://purl.oclc.org/ooxml/presentationml/main" => (
            Other,
            Names::Except(|n| {
                matches!(
                    n,
                    "p" | "r"
                        | "fld"
                        | "t"
                        | "rPr"
                        | "br"
                        | "ctrlPr"
                        | "tbl"
                        | "tr"
                        | "tc"
                        | "Fallback"
                )
            }),
        ),
        "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
        | "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing" => {
            (Other, Only(|n| n == "docPr"))
        }
        "http://schemas.microsoft.com/office/word/2010/wordprocessingShape" => {
            (Other, Only(|n| matches!(n, "txbx" | "style")))
        }
        "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"
        | "http://schemas.openxmlformats.org/drawingml/2006/picture"
        | "http://purl.oclc.org/ooxml/drawingml/picture"
        | "http://schemas.microsoft.com/office/excel/2010/spreadsheetDrawing" => {
            (Other, Only(|_| false))
        }
        "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments" => {
            (Other, Only(|n| n == "text"))
        }
        "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" => (
            Other,
            Only(|n| {
                matches!(
                    n,
                    "conditionalFormatting"
                        | "cfRule"
                        | "formula1"
                        | "formula2"
                        | "dataValidation"
                        | "definedName"
                        | "slicer"
                )
            }),
        ),
        "http://schemas.microsoft.com/office/excel/2006/main" => (Other, Only(|n| n == "f")),
        "http://schemas.microsoft.com/office/powerpoint/2010/main" => {
            (Other, Only(|n| n == "section"))
        }
        "http://schemas.openxmlformats.org/officeDocument/2006/math"
        | "http://purl.oclc.org/ooxml/officeDocument/math" => {
            (Other, Only(|n| matches!(n, "r" | "t" | "ctrlPr" | "f")))
        }
        "http://schemas.openxmlformats.org/drawingml/2006/main"
        | "http://purl.oclc.org/ooxml/drawingml/main" => (
            Vocabulary::DrawingMl,
            Only(|n| {
                matches!(
                    n,
                    "p" | "r"
                        | "fld"
                        | "t"
                        | "rPr"
                        | "br"
                        | "sp"
                        | "tbl"
                        | "tr"
                        | "tc"
                        | "tab"
                        | "style"
                        | "font"
                )
            }),
        ),
        "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
        | "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing" => {
            (Other, Only(|n| matches!(n, "sp" | "row" | "col" | "style")))
        }
        "http://schemas.openxmlformats.org/drawingml/2006/chart"
        | "http://purl.oclc.org/ooxml/drawingml/chart"
        | "http://schemas.microsoft.com/office/drawing/2014/chartex" => {
            (Other, Only(is_chart_name))
        }
        "http://schemas.openxmlformats.org/drawingml/2006/diagram"
        | "http://purl.oclc.org/ooxml/drawingml/diagram" => {
            (Other, Only(|n| matches!(n, "t" | "title" | "style")))
        }
        "urn:schemas-microsoft-com:vml" => (Other, Only(|n| matches!(n, "f" | "h"))),
        "http://schemas.openxmlformats.org/markup-compatibility/2006" => {
            (Vocabulary::Compatibility, Only(|n| n == "Fallback"))
        }
        "urn:oasis:names:tc:opendocument:xmlns:office:1.0" => (
            Vocabulary::Odf(Odf::Office),
            Only(|n| {
                matches!(
                    n,
                    "annotation"
                        | "text"
                        | "automatic-styles"
                        | "styles"
                        | "body"
                        | "master-styles"
                )
            }),
        ),
        "urn:oasis:names:tc:opendocument:xmlns:text:1.0" => (
            Vocabulary::Odf(Odf::Text),
            Only(|n| {
                matches!(
                    n,
                    "p" | "h"
                        | "span"
                        | "a"
                        | "ruby-text"
                        | "hidden-text"
                        | "hidden-paragraph"
                        | "s"
                        | "tab"
                        | "line-break"
                        | "section"
                        | "note"
                        | "note-body"
                        | "note-citation"
                        | "page"
                        | "title"
                        | "subject"
                        | "creator"
                        | "keywords"
                        | "description"
                )
            }),
        ),
        "urn:oasis:names:tc:opendocument:xmlns:table:1.0" => (
            Vocabulary::Odf(Odf::Table),
            Only(|n| {
                matches!(
                    n,
                    "table"
                        | "table-column"
                        | "table-row"
                        | "table-cell"
                        | "covered-table-cell"
                        | "shapes"
                        | "title"
                )
            }),
        ),
        "urn:oasis:names:tc:opendocument:xmlns:style:1.0" => (
            Vocabulary::Odf(Odf::Style),
            Only(|n| {
                matches!(
                    n,
                    "style"
                        | "text-properties"
                        | "drawing-page-properties"
                        | "table-properties"
                        | "master-page"
                )
            }),
        ),
        "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" => (
            Vocabulary::Odf(Odf::Drawing),
            Only(|n| matches!(n, "page" | "text-box")),
        ),
        "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" => {
            (Vocabulary::Odf(Odf::Presentation), Only(|n| n == "notes"))
        }
        _ => (Other, Names::All),
    }
}

/// 属性を持つ要素の、属性の扱いを決める情報
struct Owner<'a> {
    local_name: &'a str,
    /// ODF の要素なら、その名前空間
    odf: Option<Odf>,
    /// 落とす接頭辞のない属性
    bare: Bare,
}

impl<'a> Owner<'a> {
    #[inline]
    fn new(vocabulary: Vocabulary, local_name: &'a str) -> Self {
        let (odf, bare) = match vocabulary {
            Vocabulary::Odf(odf) => (Some(odf), Bare::AllRead),
            Vocabulary::Wordprocessing if matches!(local_name, "strike" | "dstrike" | "vanish") => {
                (None, Bare::Named("val"))
            }
            Vocabulary::Wordprocessing if local_name == "fldChar" => {
                (None, Bare::Named("fldCharType"))
            }
            Vocabulary::Spreadsheet if local_name == "sheet" => (None, Bare::Named("id")),
            _ => (None, Bare::None),
        };
        Self {
            local_name,
            odf,
            bare,
        }
    }
}

/// 落とす接頭辞のない属性（正規のものは接頭辞を持ち、同じ名前を足すと結果が変わる）
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bare {
    None,
    Named(&'static str),
    /// パーサーが読む名前のすべて
    AllRead,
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
    vocabulary: Vocabulary,
    names: Names,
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
        let (vocabulary, names) = vocabulary_of(uri);
        Self {
            prefix: prefix.map(str::to_owned),
            element,
            attribute,
            vocabulary,
            names,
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
        // 壊れた属性があれば、その後ろの宣言は読まない。quick-xml 0.42 の解決器もそこで止まるので、
        // 読み進めると、束縛の数の上限が効かない（0.43 の解決器は、後ろの宣言も数える）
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

    /// 要素の名前空間を扱うか（`Err` は扱わない）。根の形式が決まるパートでは、名前空間のない
    /// 読む名前の要素も扱わない（正規の要素は根の形式の名前空間を持つ）。
    ///
    /// `local_name` は `name` のローカル名（呼び出し側と 2 度切り出さない）。
    /// `Ok` の値は、SmartArt の名前空間かと、名前空間の区分
    #[inline]
    fn judge_element(
        &mut self,
        name: QName<'_>,
        local_name: &str,
    ) -> Result<(bool, Vocabulary), Foreign> {
        let Some(i) = self.element_binding(name) else {
            // 束縛がないのは、既定の名前空間の宣言がないか、宣言のない接頭辞
            if name.prefix().is_none() && self.is_unqualified_read_element(name) {
                return Err(Foreign);
            }
            return Ok((false, Vocabulary::Other));
        };
        let binding = &self.bindings[i];
        // `xmlns=""` で取り消した既定の名前空間
        if binding.element == ElementClass::Undeclared
            && binding.prefix.is_none()
            && self.is_unqualified_read_element(name)
        {
            return Err(Foreign);
        }
        if self.handles(binding.element) && self.defines(binding, local_name) {
            Ok((binding.diagram, binding.vocabulary))
        } else {
            Err(Foreign)
        }
    }

    /// 根の形式が決まるパートの、読む名前の要素か（名前空間のない要素に使う）。
    /// 正規のファイルではほとんど呼ばないので、要素ごとの処理に展開しない
    #[inline(never)]
    fn is_unqualified_read_element(&self, name: QName<'_>) -> bool {
        self.format.is_some() && is_read_element(name.as_ref())
    }

    /// 要素の名前を、その名前空間がこのパートで定義しているか
    #[inline]
    fn defines(&self, binding: &Binding, local_name: &str) -> bool {
        // 根の形式による制限は共通の名前空間だけなので、要素の多い 2 つの名前空間は先に決める
        if matches!(binding.names, Names::All | Names::NoFallback) {
            return binding.names.allows(local_name);
        }
        match self.format {
            // 本文を図形の名前空間で書かない形式。ハンドラーは `a:p` なども自分のものとして読む
            Some(RootFormat::Only(Format::Excel | Format::Package | Format::Odf))
                if binding.element == ElementClass::Common
                    && binding.vocabulary != Vocabulary::Compatibility =>
            {
                !is_read_element(local_name)
            }
            // Word の run の書式と表は WordprocessingML で書く。`a:p` は描画キャンバスにある
            Some(RootFormat::Only(Format::Word))
                if binding.vocabulary == Vocabulary::DrawingMl
                    && matches!(local_name, "rPr" | "tbl" | "tr" | "tc") =>
            {
                false
            }
            _ => binding.names.allows(local_name),
        }
    }

    /// 属性を残すか。`xmlns:*` の宣言も、ローカル名が読む属性の名前と重なれば落とす。
    fn keeps_attribute(&mut self, key: QName<'_>, owner: &Owner<'_>) -> bool {
        let local_name = key.local_name();
        let local_name = local_name.as_ref();
        if !is_read_attribute(local_name) {
            return true;
        }
        if key.as_namespace_binding().is_some() {
            return false;
        }
        let Some(prefix) = key.prefix() else {
            return match owner.bare {
                Bare::None => true,
                Bare::Named(name) => local_name != name,
                Bare::AllRead => false,
            };
        };
        let Some((class, vocabulary)) = self
            .lookup(Some(prefix))
            .map(|b| (b.attribute, b.vocabulary))
        else {
            return true;
        };
        match class {
            AttributeClass::Undeclared => true,
            // ODF の要素の属性は、要素と同じ名前空間のものが正規
            AttributeClass::Odf => {
                self.handles(ElementClass::Only(Format::Odf))
                    && owner.odf.is_none_or(|element| {
                        vocabulary == Vocabulary::Odf(element)
                            || matches!(
                                (element, owner.local_name, vocabulary, local_name),
                                (
                                    Odf::Style,
                                    "drawing-page-properties",
                                    Vocabulary::Odf(Odf::Presentation),
                                    "visibility"
                                ) | (
                                    Odf::Style,
                                    "table-properties",
                                    Vocabulary::Odf(Odf::Table),
                                    "display"
                                )
                            )
                    })
            }
            AttributeClass::Wordprocessing => {
                matches!(local_name, "val" | "fldCharType")
                    && self.handles(ElementClass::Only(Format::Word))
            }
            AttributeClass::Relationships => key.local_name().as_ref() == "id",
            AttributeClass::Foreign => false,
        }
    }

    /// 落とす属性がありうるか。属性を解析せずに `:` の前後だけを見る。
    ///
    /// ほとんどの要素をここで除くための下調べで、値の中の `:` に反応して `true` を返すことは
    /// あるが、落とす属性があるのに `false` を返すことはない。
    fn may_have_foreign_attribute(&mut self, raw: &str, owner: &Owner<'_>) -> bool {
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
                if !self.keeps_attribute(QName(&raw[start..end]), owner) {
                    return true;
                }
            }
        }
        false
    }

    /// 落とす属性があるときだけ、残りの属性で作り直した要素を返す。値は原文のまま写す。
    fn without_foreign_attributes(
        &mut self,
        e: &BytesStart<'_>,
        vocabulary: Vocabulary,
    ) -> Option<BytesStart<'static>> {
        let raw = e.attributes_raw();
        // 接頭辞のない属性を落とすのは ODF・WordprocessingML・SpreadsheetML の要素だけ
        let has_prefix = has_byte(raw.as_bytes(), b':');
        if raw.is_empty()
            || (!has_prefix
                && matches!(
                    vocabulary,
                    Vocabulary::DrawingMl | Vocabulary::Compatibility | Vocabulary::Other
                ))
        {
            return None;
        }
        let qname = e.name();
        let name = qname.as_ref();
        let owner = Owner::new(vocabulary, qname.local_name().into_inner());
        // 接頭辞のない属性を落とす要素は、下調べ（`:` を手がかりにする）を使えない
        if owner.bare == Bare::None
            && (!has_prefix || !self.may_have_foreign_attribute(raw, &owner))
        {
            return None;
        }
        // 重複の検査は属性の数の 2 乗かかるので行わない（ハンドラーの読み取りは今までどおり行う）
        let mut attributes = e.attributes();
        attributes.with_checks(false);
        if attributes
            .clone()
            .flatten()
            .all(|a| self.keeps_attribute(a.key, &owner))
        {
            return None;
        }
        let mut content = String::with_capacity(name.len() + raw.len());
        content.push_str(name);
        for a in attributes.flatten() {
            if self.keeps_attribute(a.key, &owner) {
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
    /// 図形（PowerPoint と共通）
    pub(super) const SP: u32 = 1 << 29;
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
        // 壁のすぐ下の `rPr`・書式・フィールドの区切りは、扱わない名前空間の要素の中の指定
        (Rules::Word, "rPr") => rule(RPR, WALL | T),
        (Rules::Word, "strike" | "dstrike" | "vanish" | "fldChar") => rule(0, WALL | T),
        (Rules::Word, "tbl") => rule(TBL, T | RPR | TBL | TR),
        (Rules::Word, "tr") => child_of_across_walls(TR, TBL),
        (Rules::Word, "tc") => child_of_across_walls(TC, TR),
        (Rules::Word, "comment") => child_of_across_walls(COMMENT, 0),

        (Rules::Other, "p") => rule(P, P | R | T | RPR | PPT_COMMENT_TEXT),
        // 描画キャンバスの `a:sp` は `p:graphicFrame` の中にあり、図形の中にはない
        (Rules::Other, "sp") => rule(SP, SP | P | R | T | RPR | PPT_COMMENT_TEXT),
        // DrawingML の run は入れ子にならない（数式の `m:r` は `a:p` の中の `a14:m` に入る）。
        // `a:fld` は `a:r` と並ぶ run の一種
        (Rules::Other, "r" | "fld") => rule(R, R | T | RPR | PPT_COMMENT_TEXT),
        // 数式の制御文字の書式。run の中の `rPr` を書き換えないように落とす
        (Rules::Other, "ctrlPr") => rule(0, R | T | RPR),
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
        let name = e.name();
        let local_name = name.local_name();
        let local_name = local_name.as_ref();
        let (verdict, vocabulary) = match self.scopes.judge_element(name, local_name) {
            // 中身を読まないので、属性の扱いは区別しない
            Err(Foreign) => (Verdict::SkipTag, Vocabulary::Other),
            Ok((diagram, vocabulary)) => (self.judge_structure(local_name, diagram), vocabulary),
        };
        match self.scopes.without_foreign_attributes(&e, vocabulary) {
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
    /// `root` は根の要素の名前と、名前空間の宣言
    fn check_rules(root: (&str, &str), parents: &[&str], table: &[RuleCase]) {
        let delivered = |body: &str| {
            let (name, declarations) = root;
            let xml = format!(r#"<{name} {declarations} xmlns:x="urn:x">{body}</{name}>"#);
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
            (
                "root",
                r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#,
            ),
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
            (
                "root",
                r#"xmlns="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#,
            ),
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
                ("fldChar", Err(FORMAT), true),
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
        const PARAGRAPH: &[&str] = &["p", "r", "fld", "t", "rPr", "p:text"];
        check_rules(
            (
                "p:root",
                r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns="http://schemas.openxmlformats.org/drawingml/2006/main""#,
            ),
            &["p", "r", "fld", "t", "rPr", "p:text", "p:sp"],
            &[
                (
                    "p:sp",
                    Err(&["p", "r", "fld", "t", "rPr", "p:text", "p:sp"]),
                    false,
                ),
                ("p", Err(PARAGRAPH), false),
                ("r", Err(&["r", "fld", "t", "rPr", "p:text"]), false),
                ("fld", Err(&["r", "fld", "t", "rPr", "p:text"]), false),
                ("t", Err(&["t", "rPr", "p:text"]), false),
                ("rPr", Err(&["t", "p:text"]), true),
                ("p:text", Err(PARAGRAPH), false),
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

    /// 壊れた属性より後ろの宣言は使わない（宣言のない接頭辞として扱い、要素を通す）
    #[test]
    fn declaration_after_a_broken_attribute_is_ignored() {
        assert_eq!(
            names(r#"<a><x:b xmlns:x="urn:x" y=1/><x:c y=1 xmlns:x="urn:x"/></a>"#),
            ["+a", "+x:c", "-a"]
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

    /// 根の名前空間が `root` のパートで、名前空間 `ns` の要素 `name` を渡すか
    fn accepted(root: &str, ns: &str, name: &str) -> bool {
        let xml = format!(r#"<root xmlns="{root}" xmlns:n="{ns}"><n:{name} k="1"/></root>"#);
        events(&xml).iter().any(|e| e.ends_with(r#" k="1""#))
    }

    const OOXML: &str = "http://schemas.openxmlformats.org";
    const MS: &str = "http://schemas.microsoft.com/office";
    const ODF: &str = "urn:oasis:names:tc:opendocument:xmlns";

    fn chart_root() -> String {
        format!("{OOXML}/drawingml/2006/chart")
    }

    /// 名前空間が定義する、読む要素の名前は渡し、それ以外の読む要素の名前は落とす
    #[test]
    fn each_namespace_accepts_only_the_names_it_defines() {
        let chart = chart_root();
        let sml = format!("{OOXML}/spreadsheetml/2006/main");
        let wml = format!("{OOXML}/wordprocessingml/2006/main");
        let pml = format!("{OOXML}/presentationml/2006/main");
        let odt = format!("{ODF}:office:1.0");
        let header_footer = [
            "oddHeader",
            "oddFooter",
            "evenHeader",
            "evenFooter",
            "firstHeader",
            "firstFooter",
        ];
        let chart_names: Vec<&str> = ["v", "f", "h", "title", "style", "numFmt"]
            .into_iter()
            .chain(header_footer)
            .collect();
        // (根, 名前空間, 渡す名前, 落とす名前)
        type Case<'a> = (&'a str, String, &'a [&'a str], &'a [&'a str]);
        let cases: &[Case] = &[
            (
                &wml,
                wml.clone(),
                &["p", "tbl", "rPr", "sheet", "title"],
                &[],
            ),
            (&sml, sml.clone(), &["si", "col", "p", "sp"], &[]),
            (
                &pml,
                pml.clone(),
                &["sp", "ph", "text", "sld", "notes", "style"],
                &["p", "r", "fld", "t", "rPr", "br"],
            ),
            (
                &wml,
                format!("{OOXML}/drawingml/2006/wordprocessingDrawing"),
                &["docPr"],
                &["p", "r"],
            ),
            (
                &wml,
                format!("{MS}/word/2010/wordprocessingShape"),
                &["txbx", "style"],
                &["p", "r", "t"],
            ),
            (
                &wml,
                format!("{MS}/word/2010/wordprocessingGroup"),
                &[],
                &["p", "txbx", "style"],
            ),
            (
                &sml,
                format!("{MS}/spreadsheetml/2009/9/main"),
                &[
                    "conditionalFormatting",
                    "cfRule",
                    "formula1",
                    "formula2",
                    "dataValidation",
                    "definedName",
                    "slicer",
                ],
                &["si", "col", "row", "c", "v", "t", "sheet", "workbookPr"],
            ),
            (
                &sml,
                format!("{MS}/excel/2006/main"),
                &["f"],
                &["v", "c", "si"],
            ),
            (
                &sml,
                format!("{MS}/spreadsheetml/2018/threadedcomments"),
                &["text"],
                &["comment", "t"],
            ),
            (
                &pml,
                format!("{MS}/powerpoint/2010/main"),
                &["section"],
                &["sp", "p", "text"],
            ),
            (
                &pml,
                format!("{OOXML}/officeDocument/2006/math"),
                &["r", "t", "ctrlPr", "f"],
                &["rPr", "p"],
            ),
            (
                &pml,
                format!("{OOXML}/drawingml/2006/main"),
                &[
                    "p", "r", "fld", "t", "rPr", "br", "sp", "tbl", "tr", "tc", "tab", "style",
                    "font",
                ],
                &["si", "col", "row", "docPr", "title"],
            ),
            (
                &chart,
                format!("{OOXML}/drawingml/2006/picture"),
                &[],
                &["p", "sp", "style"],
            ),
            (
                &chart,
                format!("{OOXML}/drawingml/2006/spreadsheetDrawing"),
                &["sp", "row", "col", "style"],
                &["p", "t", "c"],
            ),
            (
                &chart,
                format!("{MS}/excel/2010/spreadsheetDrawing"),
                &[],
                &["sp", "col"],
            ),
            (&chart, chart.clone(), &chart_names, &["p", "t", "r"]),
            (
                &chart,
                format!("{MS}/drawing/2014/chartex"),
                &chart_names,
                &["p", "t"],
            ),
            (
                &chart,
                format!("{OOXML}/drawingml/2006/diagram"),
                &["t", "title", "style"],
                &["p", "r"],
            ),
            (
                &chart,
                "urn:schemas-microsoft-com:vml".to_string(),
                &["f", "h"],
                &["p", "t"],
            ),
            (
                &chart,
                format!("{OOXML}/markup-compatibility/2006"),
                &["Fallback"],
                &["p", "t"],
            ),
            (
                &odt,
                format!("{ODF}:text:1.0"),
                &[
                    "p",
                    "h",
                    "span",
                    "hidden-text",
                    "hidden-paragraph",
                    "s",
                    "tab",
                    "line-break",
                    "section",
                    "note",
                    "note-body",
                    "note-citation",
                    "page",
                    "title",
                    "subject",
                    "creator",
                    "keywords",
                    "description",
                ],
                &["table-row"],
            ),
            (
                &odt,
                format!("{ODF}:table:1.0"),
                &[
                    "table",
                    "table-column",
                    "table-row",
                    "table-cell",
                    "covered-table-cell",
                    "shapes",
                    "title",
                ],
                &["p", "page", "line-break"],
            ),
            (
                &odt,
                format!("{ODF}:drawing:1.0"),
                &["page", "text-box"],
                &["p", "table-row"],
            ),
            (
                &odt,
                format!("{ODF}:office:1.0"),
                &["annotation", "text"],
                &["p"],
            ),
            (
                &odt,
                format!("{ODF}:style:1.0"),
                &["style", "text-properties", "master-page"],
                &["p"],
            ),
            (
                &odt,
                format!("{ODF}:presentation:1.0"),
                &["notes"],
                &["p", "page"],
            ),
        ];
        for (root, ns, passed, dropped) in cases {
            for name in *passed {
                assert!(accepted(root, ns, name), "{ns} {name}");
            }
            for name in *dropped {
                assert!(!accepted(root, ns, name), "{ns} {name}");
            }
            // 読まない名前は、どの名前空間でも渡す
            assert!(accepted(root, ns, "other"), "{ns}");
        }
    }

    #[test]
    fn root_format_limits_common_namespace_elements() {
        let dml = format!("{OOXML}/drawingml/2006/main");
        let mc = format!("{OOXML}/markup-compatibility/2006");
        for root in [
            format!("{OOXML}/spreadsheetml/2006/main"),
            format!("{OOXML}/package/2006/metadata/core-properties"),
            format!("{ODF}:office:1.0"),
        ] {
            for name in ["p", "r", "t"] {
                assert!(!accepted(&root, &dml, name), "{root} {name}");
            }
            assert!(accepted(&root, &mc, "Fallback"), "{root}");
            assert!(accepted(&root, &dml, "other"), "{root}");
        }
        let wml = format!("{OOXML}/wordprocessingml/2006/main");
        for name in ["rPr", "tbl", "tr", "tc"] {
            assert!(!accepted(&wml, &dml, name), "{name}");
        }
        for name in ["p", "r", "t", "br", "sp"] {
            assert!(accepted(&wml, &dml, name), "{name}");
        }
    }

    /// `element` を渡したときに残る属性
    fn attributes_of(element: &str) -> String {
        let xml = format!(
            r#"<root xmlns:w="{OOXML}/wordprocessingml/2006/main" xmlns:s="{OOXML}/spreadsheetml/2006/main" xmlns:text="{ODF}:text:1.0" xmlns:table="{ODF}:table:1.0" xmlns:style="{ODF}:style:1.0" xmlns:draw="{ODF}:drawing:1.0" xmlns:presentation="{ODF}:presentation:1.0">{element}</root>"#
        );
        let out = events(&xml);
        out[1]
            .split_once(' ')
            .map_or(String::new(), |(_, a)| a.to_string())
    }

    #[test]
    fn attributes_are_kept_only_from_the_expected_namespace() {
        for (element, kept) in [
            (r#"<w:strike val="1"/>"#, ""),
            (r#"<w:dstrike val="1"/>"#, ""),
            (r#"<w:vanish val="1"/>"#, ""),
            (r#"<w:sz val="1"/>"#, r#"val="1""#),
            (r#"<w:fldChar fldCharType="end"/>"#, ""),
            (
                r#"<w:fldChar w:fldCharType="end"/>"#,
                r#"w:fldCharType="end""#,
            ),
            (r#"<s:strike val="0"/>"#, r#"val="0""#),
            (r#"<s:sheet id="a" sheetId="1"/>"#, r#"sheetId="1""#),
            (r#"<s:c t="s" r="A1"/>"#, r#"t="s" r="A1""#),
            // 宣言のない接頭辞の要素は今までどおり
            (r#"<u:strike val="1"/>"#, r#"val="1""#),
            (
                r#"<u:p name="n" text:name="m"/>"#,
                r#"name="n" text:name="m""#,
            ),
            (
                r#"<table:table-row visibility="collapse" x="1"/>"#,
                r#"x="1""#,
            ),
            (r#"<table:table-row text:visibility="collapse"/>"#, ""),
            (
                r#"<table:table-row table:visibility="collapse"/>"#,
                r#"table:visibility="collapse""#,
            ),
            (
                r#"<style:drawing-page-properties presentation:visibility="hidden"/>"#,
                r#"presentation:visibility="hidden""#,
            ),
            (
                r#"<style:table-properties table:display="false"/>"#,
                r#"table:display="false""#,
            ),
            (r#"<draw:page presentation:visibility="hidden"/>"#, ""),
            (
                r#"<draw:page draw:style-name="dp1"/>"#,
                r#"draw:style-name="dp1""#,
            ),
            (r#"<draw:frame presentation:visibility="hidden"/>"#, ""),
            (r#"<draw:page presentation:name="n"/>"#, ""),
            (
                r#"<style:text-properties style:text-line-through-style="solid"/>"#,
                r#"style:text-line-through-style="solid""#,
            ),
            (r#"<style:style text:text-line-through-style="solid"/>"#, ""),
            (r#"<style:text-properties text:name="n"/>"#, ""),
        ] {
            assert_eq!(attributes_of(element), kept, "{element}");
        }
    }

    #[test]
    fn names_that_a_namespace_does_not_define_are_dropped_and_regular_ones_are_kept() {
        let wml = format!("{OOXML}/wordprocessingml/2006/main");
        let sml = format!("{OOXML}/spreadsheetml/2006/main");
        let pml = format!("{OOXML}/presentationml/2006/main");
        for root in [&wml, &sml] {
            assert!(!accepted(root, root, "Fallback"), "{root}");
        }
        for name in ["ctrlPr", "tbl", "tr", "tc", "Fallback"] {
            assert!(!accepted(&pml, &pml, name), "{name}");
        }
        for ns in [
            format!("{OOXML}/drawingml/2006/chart"),
            format!("{MS}/drawing/2014/chartex"),
        ] {
            assert!(accepted(&chart_root(), &ns, "h"), "{ns}");
        }
        assert!(accepted(
            &format!("{ODF}:office:1.0"),
            &format!("{ODF}:text:1.0"),
            "page"
        ));
        let threaded = format!("{MS}/spreadsheetml/2018/threadedcomments");
        assert!(accepted(&sml, &threaded, "text"));
    }

    /// 根の形式が決まらないパートと、宣言のない接頭辞の要素は、名前空間がなくても渡す
    #[test]
    fn element_without_namespace_is_dropped_only_in_a_part_with_a_known_root() {
        let wml = format!("{OOXML}/wordprocessingml/2006/main");
        let root = format!(r#"<w:a xmlns:w="{wml}">"#);
        assert_eq!(
            names(&format!(r#"{root}<p/><other/><u:p/><p xmlns=""/></w:a>"#)),
            ["+w:a", "+other", "+u:p", "-w:a"]
        );
        for xml in [
            "<a><p/></a>",
            r#"<x:a xmlns:x="urn:x"><p/></x:a>"#,
            r#"<u:a><p/></u:a>"#,
        ] {
            assert!(names(xml).contains(&"+p".to_string()), "{xml}");
        }
    }

    #[test]
    fn control_properties_inside_run_and_text_are_dropped() {
        let dml = format!("{OOXML}/drawingml/2006/main");
        let math = format!("{OOXML}/officeDocument/2006/math");
        for parent in ["r", "fld", "t", "rPr", "p"] {
            let xml = format!(
                r#"<root xmlns="{dml}" xmlns:m="{math}"><{parent}><m:ctrlPr k="1"/></{parent}></root>"#
            );
            let delivered = events(&xml).iter().any(|e| e.ends_with(r#" k="1""#));
            assert_eq!(delivered, parent == "p", "{parent}");
        }
    }
}
