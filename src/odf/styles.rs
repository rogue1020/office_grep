//! ODF のスタイル（`style:style`）から、取り消し線と非表示の指定を集める
//! （`ARCHITECTURE.md` DP-XML-15）。

use quick_xml::events::{BytesEnd, BytesStart};
use std::borrow::Cow;
use std::collections::HashMap;

use crate::xml_util::{Truncated, XmlParseHandler, finish, run_xml_loop};

use super::attr_str;

/// `text-line-through-style` の値のうち、線を引くもの（ODF 1.3 part 3 の 20.373）
const LINE_STYLES: &[&str] = &[
    "solid",
    "dotted",
    "dash",
    "long-dash",
    "dot-dash",
    "dot-dot-dash",
    "wave",
];
/// `text-line-through-type` の値のうち、線を引くもの（同 20.376）
const LINE_TYPES: &[&str] = &["single", "double"];

/// 使うスタイルの family。名前は family の中でだけ一意（同 19.502）
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Family {
    Text,
    DrawingPage,
    Table,
    Paragraph,
    TableCell,
}

/// スタイル 1 つ分の指定
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Style {
    /// 取り消し線。`None` は指定なし、`Some(false)` は線なし
    strike: Option<bool>,
    /// 非表示（スライドとシート）
    hidden: bool,
}

impl Style {
    /// 食い違う定義は、表示する側（線なし・非表示でない）にする
    fn merge(self, other: Self) -> Self {
        if self == other {
            return self;
        }
        Self {
            strike: if self.strike == other.strike {
                self.strike
            } else {
                Some(false)
            },
            hidden: self.hidden && other.hidden,
        }
    }
}

/// 1 つの置き場所（`office:automatic-styles` か `office:styles`）のスタイル
#[derive(Clone, Default)]
pub(crate) struct StyleMap(HashMap<(Family, String), Style>);

impl StyleMap {
    fn get(&self, key: &(Family, String)) -> Option<Style> {
        self.0.get(key).copied()
    }

    fn insert(&mut self, family: Family, name: String, style: Style) {
        self.0
            .entry((family, name))
            .and_modify(|s| *s = s.merge(style))
            .or_insert(style);
    }

    /// 指定した名前のスパン用スタイルに取り消し線が付いたマップ（ハンドラーのテスト用）
    #[cfg(test)]
    pub(crate) fn struck(names: &[&str]) -> Self {
        let mut map = Self::default();
        for name in names {
            let style = Style {
                strike: Some(true),
                hidden: false,
            };
            map.insert(Family::Text, name.to_string(), style);
        }
        map
    }
}

#[derive(Clone, Copy)]
enum Place {
    Automatic,
    Common,
}

/// 読んでいる途中の `style:style`
struct Open {
    family: Family,
    name: String,
    /// `style:parent-style-name` があるか
    has_parent: bool,
    /// プロパティ要素があれば、その指定
    style: Option<Style>,
}

/// XML を読みながらスタイルを集め、参照を引く。
///
/// ハンドラーは、すべての開始と終了を [`Styles::on_start`] と [`Styles::on_end`] に渡す。
/// 収集を終えた後は、bool の判定 1 回で抜ける。
pub(crate) struct Styles<'a> {
    automatic: StyleMap,
    /// `office:styles`。`content.xml` を読むときは、`styles.xml` から集めた分を借りる
    common: Cow<'a, StyleMap>,
    collecting: bool,
    /// 段落とセルのスタイルも集めるか（取り消し線を除くときだけ使う）
    collects_blocks: bool,
    /// この要素の開始で収集を終える
    stop_at: &'static str,
    /// `office:styles` も集めるか（`content.xml` にはスキーマ上ない）
    collects_common: bool,
    place: Option<Place>,
    open: Option<Open>,
}

impl<'a> Styles<'a> {
    /// `content.xml` 用。`common` は `styles.xml` の `office:styles`。
    /// どちらの除外もしないなら何も集めない
    pub(crate) fn for_content(
        common: &'a StyleMap,
        skip_strikethrough: bool,
        exclude_hidden: bool,
    ) -> Self {
        Self {
            automatic: StyleMap::default(),
            common: Cow::Borrowed(common),
            collecting: skip_strikethrough || exclude_hidden,
            collects_blocks: skip_strikethrough,
            stop_at: "body",
            collects_common: false,
            place: None,
            open: None,
        }
    }

    /// `styles.xml` 用。`collect` が偽なら何も集めない
    pub(crate) fn for_styles_xml(collect: bool) -> Self {
        Self {
            automatic: StyleMap::default(),
            common: Cow::Owned(StyleMap::default()),
            collecting: collect,
            collects_blocks: collect,
            stop_at: "master-styles",
            collects_common: true,
            place: None,
            open: None,
        }
    }

    #[inline]
    pub(crate) fn on_start(&mut self, e: &BytesStart<'_>) {
        if self.collecting {
            self.collect_start(e);
        }
    }

    #[inline]
    pub(crate) fn on_end(&mut self, e: &BytesEnd<'_>) {
        if self.collecting {
            self.collect_end(e);
        }
    }

    fn collect_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            name if name == self.stop_at => self.collecting = false,
            "automatic-styles" => self.place = Some(Place::Automatic),
            "styles" if self.collects_common => self.place = Some(Place::Common),
            "style" if self.place.is_some() => self.open = open_style(e, self.collects_blocks),
            "text-properties" => self.add(
                &[Family::Text, Family::Paragraph, Family::TableCell],
                || Style {
                    strike: strike_of(e),
                    hidden: false,
                },
            ),
            "drawing-page-properties" => self.add(&[Family::DrawingPage], || Style {
                strike: None,
                hidden: attr_value(e, "visibility").as_deref() == Some("hidden"),
            }),
            "table-properties" => self.add(&[Family::Table], || Style {
                strike: None,
                hidden: attr_value(e, "display").as_deref() == Some("false"),
            }),
            _ => {}
        }
    }

    /// 開いているスタイルの family に合うプロパティ要素だけを取り込む
    fn add(&mut self, families: &[Family], style: impl FnOnce() -> Style) {
        if let Some(open) = self.open.as_mut().filter(|o| families.contains(&o.family)) {
            let style = style();
            open.style = Some(open.style.map_or(style, |s| s.merge(style)));
        }
    }

    fn collect_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "style" => {
                if let (Some(open), Some(place)) = (self.open.take(), self.place) {
                    let map = match place {
                        Place::Automatic => &mut self.automatic,
                        Place::Common => self.common.to_mut(),
                    };
                    let mut style = open.style.unwrap_or_default();
                    // 親が「線なし」だと外側の取り消し線は付かない。親は調べず、表示する側にする
                    if open.has_parent {
                        style.strike = style.strike.or(Some(false));
                    }
                    map.insert(open.family, open.name, style);
                }
            }
            "automatic-styles" | "styles" => {
                self.place = None;
                self.open = None;
            }
            _ => {}
        }
    }

    /// 先に見つかった定義で決める（`office:automatic-styles`、`office:styles` の順）
    fn strike_in(&self, family: Family, name: String) -> Option<bool> {
        let key = (family, name);
        self.automatic
            .get(&key)
            .or_else(|| self.common.get(&key))
            .and_then(|s| s.strike)
    }

    /// `text:span`・`text:a`・`text:ruby-text` の `style-name` が指す取り消し線の指定。定義がなければ指定なし
    pub(super) fn strike(&self, e: &BytesStart<'_>) -> Option<bool> {
        attr_value(e, "style-name").and_then(|name| self.strike_in(Family::Text, name))
    }

    /// `text:p`・`text:h` の `style-name` が指す段落スタイルの取り消し線の指定
    pub(super) fn paragraph_strike(&self, e: &BytesStart<'_>) -> Option<bool> {
        attr_value(e, "style-name").and_then(|name| self.strike_in(Family::Paragraph, name))
    }

    /// 属性 `attr` が指すセルのスタイルに取り消し線が付くか。名前がない（空を含む）ときは `None`。
    /// 名前があれば、定義や指定がなくても `Some(false)` を返す
    pub(super) fn cell_strike(&self, e: &BytesStart<'_>, attr: &str) -> Option<bool> {
        let name = attr_value(e, attr).filter(|n| !n.is_empty())?;
        Some(self.strike_in(Family::TableCell, name) == Some(true))
    }

    /// `draw:page` のスタイルが非表示を指定しているか
    pub(super) fn page_hidden(&self, e: &BytesStart<'_>) -> bool {
        self.hidden(Family::DrawingPage, e)
    }

    /// `table:table` のスタイルが非表示を指定しているか
    pub(super) fn table_hidden(&self, e: &BytesStart<'_>) -> bool {
        self.hidden(Family::Table, e)
    }

    /// スライドとシートは `office:automatic-styles` だけを見る
    fn hidden(&self, family: Family, e: &BytesStart<'_>) -> bool {
        attr_value(e, "style-name")
            .and_then(|name| self.automatic.get(&(family, name)))
            .is_some_and(|s| s.hidden)
    }
}

/// 要素の、ローカル名が `name` の属性値。定義側と参照側の名前は、どちらもこれで読む
fn attr_value(e: &BytesStart<'_>, name: &str) -> Option<String> {
    let mut attributes = e.attributes();
    // 最初の 1 つを使うので、重複の検査（要素ごとのメモリ確保）は要らない
    attributes.with_checks(false);
    attributes
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name)
        .map(|a| attr_str(&a.value))
}

/// 使う family で名前のある `style:style` だけを開く。段落とセルは `blocks` が真のときだけ使う
fn open_style(e: &BytesStart<'_>, blocks: bool) -> Option<Open> {
    let family = match attr_value(e, "family")?.as_str() {
        "text" => Family::Text,
        "drawing-page" => Family::DrawingPage,
        "table" => Family::Table,
        "paragraph" if blocks => Family::Paragraph,
        "table-cell" if blocks => Family::TableCell,
        _ => return None,
    };
    Some(Open {
        family,
        name: attr_value(e, "name")?,
        has_parent: attr_value(e, "parent-style-name").is_some_and(|p| !p.is_empty()),
        style: None,
    })
}

/// `style:text-properties` の取り消し線。ある属性の値がすべて線を引く値のときだけ線あり
fn strike_of(e: &BytesStart<'_>) -> Option<bool> {
    let mut strike = None;
    for a in e.attributes().flatten() {
        let lines = match a.key.local_name().as_ref() {
            "text-line-through-style" => LINE_STYLES,
            "text-line-through-type" => LINE_TYPES,
            _ => continue,
        };
        let drawn = lines.contains(&attr_str(&a.value).as_str());
        strike = Some(strike.unwrap_or(true) && drawn);
    }
    strike
}

/// `styles.xml` の `office:styles` を集める。打ち切りを検知するため、文書の最後まで読む
pub(super) fn collect_common_styles(styles_xml: &str) -> Result<StyleMap, Truncated<StyleMap>> {
    let mut handler = CollectHandler(Styles::for_styles_xml(true));
    let r = if styles_xml.is_empty() {
        Ok(())
    } else {
        run_xml_loop(styles_xml, &mut handler)
    };
    finish(r, handler.0.common.into_owned())
}

struct CollectHandler(Styles<'static>);

impl XmlParseHandler for CollectHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.0.on_start(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.0.on_end(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0""#;

    /// `styles.xml` の `office:styles` に `styles` を置いて集めた、線ありの名前（昇順）
    fn struck(styles: &str) -> Vec<String> {
        let xml = format!(
            "<office:document-styles {NS}><office:styles>\n{styles}\n</office:styles></office:document-styles>"
        );
        let map = collect_common_styles(&xml).map_err(|t| t.cause).unwrap();
        let mut names: Vec<String> = map
            .0
            .iter()
            .filter(|((f, _), s)| *f == Family::Text && s.strike == Some(true))
            .map(|((_, n), _)| n.clone())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn collects_only_styles_that_draw_a_line() {
        let styles = r##"<style:style style:name="T1" style:family="text">
              <style:text-properties style:text-line-through-style="solid"/>
            </style:style>
            <style:style style:name="T2" style:family="text">
              <style:text-properties style:text-line-through-style="none"/>
            </style:style>
            <style:style style:name="A &amp; B" style:family="text">
              <style:text-properties style:text-line-through-type="double"></style:text-properties>
            </style:style>
            <style:style style:name="T3" style:family="text">
              <style:text-properties fo:color="#000000"/>
            </style:style>
            <style:text-properties style:text-line-through-style="solid"/>"##;
        assert_eq!(struck(styles), ["A & B", "T1"]);
    }

    #[test]
    fn ignores_text_properties_after_empty_style() {
        // 空要素 `<style/>` の名前が残ると、後ろの style 外の取り消し線がその名前のものになり、
        // 「取り消し線を除く」で通常の文字が検索から漏れる
        let styles = r#"<style:style style:name="Lone" style:family="text"/>
            <style:text-properties style:text-line-through-style="solid"/>"#;
        assert_eq!(struck(styles), [] as [&str; 0]);
    }

    #[test]
    fn collects_paragraph_and_table_cell_styles_per_family() {
        let style = |family: &str| {
            format!(
                r#"<style:style style:name="N" style:family="{family}"><style:text-properties style:text-line-through-style="solid"/></style:style>"#
            )
        };
        let xml = format!(
            "<office:document-styles {NS}><office:styles>{}{}</office:styles></office:document-styles>",
            style("paragraph"),
            style("table-cell")
        );
        let map = collect_common_styles(&xml).map_err(|t| t.cause).unwrap();
        for family in [Family::Paragraph, Family::TableCell] {
            assert_eq!(map.get(&(family, "N".into())).unwrap().strike, Some(true));
        }
        assert!(map.get(&(Family::Text, "N".into())).is_none());
    }

    /// 非表示を除くだけのときは、段落とセルのスタイルを溜めない
    #[test]
    fn paragraph_and_cell_styles_are_not_collected_without_skip_strikethrough() {
        let empty = StyleMap::default();
        for (skip_strikethrough, expected) in [(false, 0), (true, 2)] {
            let mut styles = Styles::for_content(&empty, skip_strikethrough, true);
            let xml = format!(
                r#"<office:document-content {NS}><office:automatic-styles><style:style style:name="P" style:family="paragraph"/><style:style style:name="C" style:family="table-cell"/></office:automatic-styles></office:document-content>"#
            );
            let mut handler = BorrowedHandler(&mut styles);
            run_xml_loop(&xml, &mut handler).unwrap();
            assert_eq!(styles.automatic.0.len(), expected, "{skip_strikethrough}");
        }
    }

    struct BorrowedHandler<'a, 'b>(&'a mut Styles<'b>);

    impl XmlParseHandler for BorrowedHandler<'_, '_> {
        fn on_start(&mut self, e: &BytesStart<'_>) {
            self.0.on_start(e);
        }
        fn on_empty(&mut self, e: &BytesStart<'_>) {
            self.0.on_start(e);
            self.0.on_end(&e.to_end());
        }
        fn on_text(&mut self, _text: &str) {}
        fn on_end(&mut self, e: &BytesEnd<'_>) {
            self.0.on_end(e);
        }
    }

    /// `office:automatic-styles` か `office:styles` を閉じた後の定義は集めない
    #[test]
    fn styles_after_the_end_of_a_container_are_not_collected() {
        let line = r#"<style:style style:name="T" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style>"#;

        let xml = format!(
            "<office:document-styles {NS}><office:styles></office:styles>{line}</office:document-styles>"
        );
        let map = collect_common_styles(&xml).map_err(|t| t.cause).unwrap();
        assert!(map.0.is_empty(), "styles.xml の office:styles の後ろ");

        let empty = StyleMap::default();
        for (place, after) in [
            ("外側", line.to_string()),
            (
                "content.xml の office:styles",
                format!("<office:styles>{line}</office:styles>"),
            ),
        ] {
            let mut styles = Styles::for_content(&empty, true, false);
            let xml = format!(
                "<office:document-content {NS}><office:automatic-styles></office:automatic-styles>{after}</office:document-content>"
            );
            run_xml_loop(&xml, &mut BorrowedHandler(&mut styles)).unwrap();
            assert!(styles.automatic.0.is_empty(), "{place}");
            assert!(styles.common.0.is_empty(), "{place}");
        }
    }

    #[test]
    fn empty_styles_xml_collects_nothing() {
        let map = collect_common_styles("").map_err(|t| t.cause).unwrap();
        assert!(map.0.is_empty());
    }
}
