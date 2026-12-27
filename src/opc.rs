//! OOXML のパートを、`_rels` の関係の種類（`Type`）と参照先（`Target`）から探す
//! （`ARCHITECTURE.md` DP-PARSER-18）。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::zip_util::{
    PartFailures, Relationship, Rels, make_rels_path, normalize_zip_path, parse_rels, zip_names,
};

/// パッケージ全体の rels
pub(crate) const ROOT_RELS: &str = "_rels/.rels";

/// 参照先のパスの長さの上限（バイト）。超えるものは、正規化も検索もしない
const MAX_PATH_BYTES: usize = 4096;

/// 通知に出す参照先の最大の文字数
const MAX_SHOWN_TARGET_CHARS: usize = 100;

/// 関係の種類。同じ役割の URI（Transitional・Strict など）をまとめる
pub(crate) type Kind = &'static [&'static str];

/// `officeDocument` の下の種類。Transitional と Strict
macro_rules! office_kind {
    ($name:literal) => {
        office_kind!($name, $name)
    };
    ($transitional:literal, $strict:literal) => {
        &[
            concat!(
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/",
                $transitional
            ),
            concat!(
                "http://purl.oclc.org/ooxml/officeDocument/relationships/",
                $strict
            ),
        ]
    };
}

pub(crate) mod kind {
    use super::Kind;

    pub const MAIN: Kind = office_kind!("officeDocument");
    pub const CORE_PROPS: Kind = &[
        "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/metadata/core-properties",
    ];
    pub const APP_PROPS: Kind = office_kind!("extended-properties", "extendedProperties");
    pub const CUSTOM_PROPS: Kind = office_kind!("custom-properties", "customProperties");

    pub const SHARED_STRINGS: Kind = office_kind!("sharedStrings");
    pub const STYLES: Kind = office_kind!("styles");
    pub const DRAWING: Kind = office_kind!("drawing");
    pub const COMMENTS: Kind = office_kind!("comments");
    pub const TABLE: Kind = office_kind!("table");
    pub const SLICER: Kind = &["http://schemas.microsoft.com/office/2007/relationships/slicer"];

    pub const CHART: Kind = office_kind!("chart");
    pub const CHART_EX: Kind = &["http://schemas.microsoft.com/office/2014/relationships/chartEx"];
    pub const DIAGRAM_DATA: Kind = office_kind!("diagramData");

    pub const HEADER: Kind = office_kind!("header");
    pub const FOOTER: Kind = office_kind!("footer");
    pub const FOOTNOTES: Kind = office_kind!("footnotes");
    pub const ENDNOTES: Kind = office_kind!("endnotes");
    pub const GLOSSARY: Kind = office_kind!("glossaryDocument");

    pub const SLIDE: Kind = office_kind!("slide");
    pub const NOTES_SLIDE: Kind = office_kind!("notesSlide");
    pub const SLIDE_MASTER: Kind = office_kind!("slideMaster");
    pub const SLIDE_LAYOUT: Kind = office_kind!("slideLayout");
    pub const NOTES_MASTER: Kind = office_kind!("notesMaster");
    pub const HANDOUT_MASTER: Kind = office_kind!("handoutMaster");
    pub const MODERN_COMMENTS: Kind =
        &["http://schemas.microsoft.com/office/2018/10/relationships/comments"];
}

/// 参照先を読めない理由
pub(crate) enum Unreadable {
    /// `TargetMode="External"`
    External(String),
    /// 形式のフォルダの外（S-5）
    Outside(String),
    /// ZIP に無い
    Missing(String),
    /// パスが [`MAX_PATH_BYTES`] を超える
    TooLong,
}

impl Unreadable {
    /// 通知の文にする。`role` はパートの役割、`folder` は形式のフォルダ
    fn reason(&self, role: &str, folder: Option<&str>) -> String {
        let shown = |s: &str| match s.char_indices().nth(MAX_SHOWN_TARGET_CHARS) {
            Some((end, _)) => format!("{}…", &s[..end]),
            None => s.to_string(),
        };
        match self {
            Self::External(t) => format!("{role}の参照先 {} が外部を指しています", shown(t)),
            Self::Outside(t) => format!(
                "{role}の参照先 {} が {} の外にあります",
                shown(t),
                folder.unwrap_or_default()
            ),
            Self::Missing(t) => format!("{role}の参照先 {} がありません", shown(t)),
            Self::TooLong => format!("{role}の参照先のパスが長すぎます"),
        }
    }
}

/// パート名の比較に使う形。`%XX` を復号し、ASCII の大文字小文字をそろえる
/// （OPC では、この形が同じ名前は同じパートを指す）。
pub(crate) fn fold(name: &str) -> String {
    let decoded: Vec<u8> = percent_decoded(name).collect();
    String::from_utf8_lossy(&decoded).to_ascii_lowercase()
}

/// `name` の [`fold`] が `folder`（小文字の `xl/` など）で始まるか。
/// パス全体は変換せず、先頭の必要な長さだけを見る
fn starts_with_folded(name: &str, folder: &str) -> bool {
    percent_decoded(name)
        .map(|b| b.to_ascii_lowercase())
        .take(folder.len())
        .eq(folder.bytes())
}

/// `%XX` を復号したバイト列
fn percent_decoded(name: &str) -> impl Iterator<Item = u8> + '_ {
    let hex = |b: u8| (b as char).to_digit(16);
    let bytes = name.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        let &first = bytes.get(i)?;
        if first == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex),
                bytes.get(i + 2).copied().and_then(hex),
            )
        {
            i += 3;
            Some((hi * 16 + lo) as u8)
        } else {
            i += 1;
            Some(first)
        }
    })
}

/// 参照先を正規化する前に長さを調べる。相対パスは rels のパスと合わせた長さ
fn is_too_long(rels_path: &str, target: &str) -> bool {
    let base = if target.starts_with('/') {
        0
    } else {
        rels_path.len()
    };
    base + target.len() > MAX_PATH_BYTES
}

/// ZIP のエントリ名の索引と、パッケージ全体の rels。ファイルごとに 1 回だけ作る
pub(crate) struct Package {
    /// ZIP の中の順
    names: Vec<String>,
    exact: HashSet<String>,
    /// [`fold`] した名前 → ZIP の中で最初のエントリ名
    folded: HashMap<String, String>,
    root: Rels,
    /// [`Package::rels_of`] で読んだ rels のエントリ名
    read_rels: RefCell<HashSet<String>>,
}

impl Package {
    pub(crate) fn new(
        zf: &mut zip::ZipArchive<std::fs::File>,
        failures: &mut PartFailures,
    ) -> Self {
        let names = zip_names(zf);
        let exact = names.iter().cloned().collect();
        let mut folded = HashMap::with_capacity(names.len());
        for name in &names {
            let first = folded.entry(fold(name)).or_insert_with(|| name.clone());
            // どちらを指すのか決められない参照があるので通知する。フォルダは数えない
            if first != name && !name.ends_with('/') {
                let reason = "名前の大文字小文字などだけが違うパートがあります";
                failures.record(reason, reason.to_string());
            }
        }
        let mut package = Self {
            names,
            exact,
            folded,
            root: Rels::default(),
            read_rels: RefCell::default(),
        };
        let entry = package.entry_or(ROOT_RELS);
        if let Some(xml) = failures.read(zf, &entry) {
            package.root = failures.absorb(&entry, parse_rels(&xml));
        }
        package
    }

    pub(crate) fn names(&self) -> &[String] {
        &self.names
    }

    pub(crate) fn root(&self) -> &Rels {
        &self.root
    }

    /// `path` が指すエントリ名。バイト単位で一致するものを先に使う
    pub(crate) fn find(&self, path: &str) -> Option<&str> {
        match self.exact.get(path) {
            Some(name) => Some(name),
            None => self.folded.get(&fold(path)).map(String::as_str),
        }
    }

    /// `path` が指すエントリ名。無ければ `path` のまま（読む側が「不在」を扱う）
    pub(crate) fn entry_or(&self, path: &str) -> String {
        self.find(path).unwrap_or(path).to_string()
    }

    /// `part` の rels のパスと中身。rels が無ければ空。
    ///
    /// 名前の大文字小文字や `%XX` だけが違うパートは、同じ rels に当たる。パートの数だけ
    /// 読み直さないよう、2 回目以降も空にする（S-22。そのようなパートがあることは
    /// [`Package::new`] が通知する）。1 つのパートについて 2 回呼ばないこと
    pub(crate) fn rels_of(
        &self,
        zf: &mut zip::ZipArchive<std::fs::File>,
        part: &str,
        failures: &mut PartFailures,
    ) -> (String, Rels) {
        let rels_path = make_rels_path(part);
        let entry = self.entry_or(&rels_path);
        if !self.read_rels.borrow_mut().insert(entry.clone()) {
            return (rels_path, Rels::default());
        }
        let rels = match failures.read(zf, &entry) {
            Some(xml) => failures.absorb(&entry, parse_rels(&xml)),
            None => Rels::default(),
        };
        (rels_path, rels)
    }

    /// `rel` の指すパス。ZIP に無くても返す。長すぎる参照は通知して `None`
    pub(crate) fn path_of(
        &self,
        rels_path: &str,
        rel: &Relationship,
        role: &str,
        failures: &mut PartFailures,
    ) -> Option<String> {
        match self.locate(rels_path, rel, None) {
            Ok(entry) => Some(entry.to_string()),
            Err(Unreadable::Missing(path)) => Some(path),
            Err(unreadable) => {
                failures.record_with(|| unreadable.reason(role, None));
                None
            }
        }
    }

    /// 参照先のエントリ名。`folder`（`xl/` など）を指定すると、その外は読まない（S-5）
    pub(crate) fn locate(
        &self,
        rels_path: &str,
        rel: &Relationship,
        folder: Option<&str>,
    ) -> Result<&str, Unreadable> {
        if rel.external {
            return Err(Unreadable::External(rel.target.clone()));
        }
        if is_too_long(rels_path, &rel.target) {
            return Err(Unreadable::TooLong);
        }
        let path = normalize_zip_path(rels_path, &rel.target);
        if let Some(folder) = folder
            && !starts_with_folded(&path, folder)
        {
            return Err(Unreadable::Outside(path));
        }
        self.find(&path).ok_or(Unreadable::Missing(path))
    }

    /// 読むエントリ名を返す。`typed`（種類が一致する）参照は、読めなければ通知する。
    /// `by_name`（名前の部分一致だけ）の参照は通知しない。ただしパスが長すぎるものは、
    /// 読めていた参照を読まなくなるので通知する
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pick(
        &self,
        rels_path: &str,
        rel: &Relationship,
        folder: Option<&str>,
        typed: bool,
        by_name: bool,
        role: &str,
        failures: &mut PartFailures,
    ) -> Option<String> {
        if !typed && !by_name {
            return None;
        }
        match self.locate(rels_path, rel, folder) {
            Ok(entry) => Some(entry.to_string()),
            Err(unreadable) => {
                if typed || matches!(unreadable, Unreadable::TooLong) {
                    // 文をキーにして、同じ理由は 1 件にまとめる。rels のパスや参照先の全体を
                    // キーにすると、長い名前のパートで参照の数だけ記憶域を使う
                    failures.record_with(|| unreadable.reason(role, folder));
                }
                None
            }
        }
    }

    /// 種類が `kind` の参照が指す、読めるエントリ名（文書順。重複は除く）
    pub(crate) fn typed(
        &self,
        rels_path: &str,
        rels: &Rels,
        kind: Kind,
        folder: Option<&str>,
        role: &str,
        failures: &mut PartFailures,
    ) -> Vec<String> {
        let mut seen = HashSet::new();
        rels.iter()
            .filter(|rel| rel.is(kind))
            .filter_map(|rel| self.pick(rels_path, rel, folder, true, false, role, failures))
            .filter(|entry| seen.insert(entry.clone()))
            .collect()
    }

    /// 1 つしか使わないパート。種類が一致する最初の読める参照を使い、無ければ固定の名前。
    /// 別々のパートを指す参照が 2 つ以上あれば通知する
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn single(
        &self,
        rels_path: &str,
        rels: &Rels,
        kind: Kind,
        folder: Option<&str>,
        fixed: &str,
        role: &str,
        failures: &mut PartFailures,
    ) -> String {
        // 参照先を全部は持たない（長い名前のパートで、参照の数だけ記憶域を使わないため）
        let mut targets = rels.iter().filter(|rel| rel.is(kind)).map(|rel| {
            if rel.external || is_too_long(rels_path, &rel.target) {
                rel.target.clone()
            } else {
                fold(&normalize_zip_path(rels_path, &rel.target))
            }
        });
        if let Some(first) = targets.next()
            && targets.any(|target| target != first)
        {
            failures.record(
                &format!("{role}が複数あります"),
                format!("{role}が複数あります（使っていないものがあります）"),
            );
        }
        self.typed(rels_path, rels, kind, folder, role, failures)
            .into_iter()
            .next()
            .unwrap_or_else(|| self.entry_or(fixed))
    }

    /// 本体のパート
    pub(crate) fn main_part(
        &self,
        folder: &str,
        fixed: &str,
        failures: &mut PartFailures,
    ) -> String {
        self.single(
            ROOT_RELS,
            &self.root,
            kind::MAIN,
            Some(folder),
            fixed,
            "本体",
            failures,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_decodes_percent_escapes_and_ignores_ascii_case() {
        assert_eq!(fold("XL/My%20Sheet.XML"), "xl/my sheet.xml");
        // 16 進でない `%` と、途中で切れた `%` はそのまま
        assert_eq!(fold("a%zz%2"), "a%zz%2");
        assert_eq!(fold("%E3%81%82"), "あ");
    }

    #[test]
    fn folder_prefix_ignores_case_and_percent_escapes() {
        assert!(starts_with_folded("XL/a.xml", "xl/"));
        assert!(starts_with_folded("%78%6C%2Fa.xml", "xl/"));
        assert!(!starts_with_folded("xla/a.xml", "xl/"));
        assert!(!starts_with_folded("xl", "xl/"));
    }

    #[test]
    fn long_targets_are_shortened_in_reasons() {
        let reason = Unreadable::Missing("長".repeat(500)).reason("図形", None);
        assert_eq!(reason.chars().filter(|&c| c == '長').count(), 100);
        assert!(reason.ends_with("… がありません"), "{reason}");
    }
}
