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
    /// この要素の開始で収集を終える
    stop_at: &'static str,
    /// `office:styles` も集めるか（`content.xml` にはスキーマ上ない）
    collects_common: bool,
    place: Option<Place>,
    open: Option<Open>,
}

impl<'a> Styles<'a> {
    /// `content.xml` 用。`common` は `styles.xml` の `office:styles`。
    /// `collect` が偽なら何も集めない
    pub(crate) fn for_content(common: &'a StyleMap, collect: bool) -> Self {
        Self {
            automatic: StyleMap::default(),
            common: Cow::Borrowed(common),
            collecting: collect,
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
            "style" if self.place.is_some() => self.open = open_style(e),
            "text-properties" => self.add(Family::Text, || Style {
                strike: strike_of(e),
                hidden: false,
            }),
            "drawing-page-properties" => self.add(Family::DrawingPage, || Style {
                strike: None,
                hidden: attr_value(e, "visibility").as_deref() == Some("hidden"),
            }),
            "table-properties" => self.add(Family::Table, || Style {
                strike: None,
                hidden: attr_value(e, "display").as_deref() == Some("false"),
            }),
            _ => {}
        }
    }

    /// 開いているスタイルの family に合うプロパティ要素だけを取り込む
    fn add(&mut self, family: Family, style: impl FnOnce() -> Style) {
        if let Some(open) = self.open.as_mut().filter(|o| o.family == family) {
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
    fn text_strike(&self, name: String) -> Option<bool> {
        let key = (Family::Text, name);
        self.automatic
            .get(&key)
            .or_else(|| self.common.get(&key))
            .and_then(|s| s.strike)
    }

    /// `text:span`・`text:a`・`text:ruby-text` の `style-name` が指す取り消し線の指定。定義がなければ指定なし
    pub(super) fn strike(&self, e: &BytesStart<'_>) -> Option<bool> {
        attr_value(e, "style-name").and_then(|name| self.text_strike(name))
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
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name)
        .map(|a| attr_str(&a.value))
}

/// 使う family で名前のある `style:style` だけを開く
fn open_style(e: &BytesStart<'_>) -> Option<Open> {
    let family = match attr_value(e, "family")?.as_str() {
        "text" => Family::Text,
        "drawing-page" => Family::DrawingPage,
        "table" => Family::Table,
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
    fn empty_styles_xml_collects_nothing() {
        let map = collect_common_styles("").map_err(|t| t.cause).unwrap();
        assert!(map.0.is_empty());
    }
}
