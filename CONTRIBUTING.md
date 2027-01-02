# Contributing to OfficeGrep

## 開発環境のセットアップ

### 必要なもの

- **Rust** 1.100 以上 — [rustup.rs](https://rustup.rs/) でインストール
- **Windows 10 以降**（Windows 専用ツールのため）
- **Visual Studio Build Tools** — C コンパイラが必要（`winreg` と `mimalloc` クレートのビルドに使用）
  - [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) からインストール
  - 「C++ によるデスクトップ開発」ワークロードを選択

### ビルド

```bash
# デバッグビルド
cargo build

# テスト実行
cargo test

# リリースビルド（.cargo/config.toml によりスタティックリンク）
cargo build --release
# → target/release/office_grep.exe
```

---

## コードの読み方

設計の全体像は [`ARCHITECTURE.md`](ARCHITECTURE.md) に記載しています。作業前に読むことを推奨します。

- パーサー別の対応範囲・制限: [`docs/PARSERS.md`](docs/PARSERS.md)
- セキュリティ制約の一覧: [`docs/SECURITY.md`](docs/SECURITY.md)
- 変更履歴: [`CHANGELOG.md`](CHANGELOG.md)

主要ファイル:

| ファイル | 役割 |
|---------|------|
| `src/searcher.rs` | ファイル探索・並列処理・チャネル管理 |
| `crates/gui/src/app.rs` | UI（egui）・状態管理・ポーリング |
| `src/word/docx.rs` | Word パーサー |
| `src/excel/xlsx.rs` | Excel パーサー |
| `src/powerpoint/pptx.rs` | PowerPoint パーサー |
| `src/odf/` | ODF（.odt/.ods/.odp）パーサー |
| `src/matcher.rs` | 正規表現・ハイライト処理 |
| `src/result.rs` | 結果型・CSV 出力 |

---

## 設計上の制約（変更前に確認してください）

### `.doc` / `.ppt` は意図的に未対応

COM 自動化による実装を検討しましたが、**AV誤検知リスクとポータブル性の問題**から採用しないことにしています。詳細と回避策は [`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md) を参照してください。

### CLI は対象外

このツールは Windows GUI ツールとして設計されています。CLI 対応は現時点でスコープ外です。詳細と回避策（CSV出力での後処理）は [`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md) を参照してください。

---

## テスト

```bash
cargo test
```

パーサーだけを触っているときは、GUI クレートをビルド対象から外せます:

```bash
cargo test -p office_grep
```

統合テストは `tests/integration/` 配下にあります。`tests/integration/main.rs` が `mod` で束ね、**1 本のテストバイナリ**にしています（理由は `main.rs` の冒頭コメント）。ファイル別の役割は [`docs/TESTING.md`](docs/TESTING.md) の一覧を参照してください（ここには再掲しない — ファイルが増減するたびに二重更新が必要になるため）。

新機能を追加する場合は、対応するテストも追加してください。

---

## 品質チェック: コミット前に `cargo lint` と `cargo fmt` を通す

```bash
cargo lint   # .cargo/config.toml の alias
cargo fmt
```

コミット前にこの2つを通すこと。

CI では綴りも [typos](https://github.com/crate-ci/typos) で検査します。手元でも確かめるときは、`.github/workflows/ci.yml` の typos ジョブと同じ版を使ってください（版が違うと辞書が違い、結果が食い違います）。
ドメイン用語などの誤検知は、リポジトリ直下の `_typos.toml` に理由のコメントを付けて足してください。語そのものを許可する `extend-words` より、その書き方だけを除く `extend-ignore-re` を優先してください。

---

## ライセンス

このリポジトリへの貢献は、MIT OR Apache-2.0 のデュアルライセンス下で提供されたものとみなします。
