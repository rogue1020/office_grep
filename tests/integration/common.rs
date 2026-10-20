//! 複数のテストファイルで共有するヘルパー。
//!
//! 同一バイナリ（`main.rs` 参照）に入るので `crate::common::*` で使える。
//! 本体が同じ関数を各ファイルに複製しないためにここへ置く。

use std::io::{Cursor, Write};
use std::path::PathBuf;

use zip::write::{SimpleFileOptions, ZipWriter};

/// `(エントリ名, 内容)` の並びからメモリ上に ZIP を組み立てる。
pub fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let buf = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(buf);
    let opts = SimpleFileOptions::default();
    for (name, content) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// 一時ディレクトリに `test.<ext>` として書き出す。`TempDir` を落とすと消える。
pub fn write_tempfile(data: Vec<u8>, ext: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("test.{}", ext));
    std::fs::write(&path, data).unwrap();
    (dir, path)
}

/// 一時ディレクトリに `test.txt` を書き出す。`TempDir` を落とすと消える。
pub fn make_temp_txt(content: &str) -> (tempfile::TempDir, PathBuf) {
    write_tempfile(content.as_bytes().to_vec(), "txt")
}
