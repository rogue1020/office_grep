//! 照合で確保するメモリの量を測るテスト（DP-SEARCH-1「位置の戻し方」）。
//!
//! 確保量を数えるために `#[global_allocator]` を差し替えるので、ほかの統合テストとは別の
//! テストバイナリにしている。数えるのは、測定中のスレッドが確保した分だけ。

use office_grep::matcher::{build_pattern, highlight_match, mark_all_matches};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

struct Counting;

fn count(delta: isize) {
    // スレッドの終了処理の中でも呼ばれるので、読めないときは数えない
    let _ = CURRENT.try_with(|c| {
        c.set(c.get() + delta);
        let _ = PEAK.try_with(|p| p.set(p.get().max(c.get())));
    });
}

// SAFETY: 確保と解放は `System` にそのまま渡し、大きさを数えるだけ
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// `f` の実行中に増えた確保量の最大値（バイト）と、`f` の戻り値。
fn peak_of<T>(f: impl FnOnce() -> T) -> (usize, T) {
    let base = CURRENT.get();
    PEAK.set(base);
    let value = f();
    ((PEAK.get() - base) as usize, value)
}

/// 正規表現エンジンが使い回す作業領域など、本文の長さに関係しない分の余裕。
const FIXED: usize = 256 * 1024;
const LEN: usize = 4 * 1024 * 1024;

/// 検索語 `term` で 1 回照合したときの確保量の最大値。`term` が見つかるかも確かめる。
fn peak_of_highlight(text: &str, term: &str, ignore_width: bool, found: bool) -> usize {
    let re = build_pattern(term, false, false, ignore_width).unwrap();
    let (peak, hit) = peak_of(|| highlight_match(text, &re, ignore_width, 40));
    assert_eq!(hit.is_some(), found);
    peak
}

#[test]
fn matching_does_not_copy_text_that_normalization_leaves_unchanged() {
    for (name, unit) in [("ASCII", "a"), ("かな", "あ")] {
        let text = format!("{}needle", unit.repeat(LEN / unit.len()));
        for ignore_width in [true, false] {
            for (term, found) in [("zzz", false), ("needle", true)] {
                let peak = peak_of_highlight(&text, term, ignore_width, found);
                assert!(
                    peak < FIXED,
                    "{name} {term} ignore_width={ignore_width}: {peak} バイト"
                );
            }
        }
    }
}

#[test]
fn matching_allocates_only_the_normalized_text_when_normalization_changes_it() {
    // U+FDFA は 3 バイトの 1 文字から 33 バイトの 18 文字に展開される
    let text = format!("{}needle", "\u{FDFA}".repeat(LEN / 33));
    let normalized = LEN + 64;
    for (term, found) in [("zzz", false), ("needle", true)] {
        let peak = peak_of_highlight(&text, term, true, found);
        // 正規化後の文字列を伸ばす間は、伸ばす前と後の領域が同時に残る（最大で 3 倍）
        assert!(peak < normalized * 3 + FIXED, "{term}: {peak} バイト");
    }
}

#[test]
fn a_match_as_long_as_the_text_is_elided_without_copying_it() {
    let text = "a".repeat(LEN);
    let re = build_pattern("a+", true, true, false).unwrap();
    let (peak, hit) = peak_of(|| highlight_match(&text, &re, false, 40));
    assert!(hit.is_some());
    assert!(peak < FIXED, "{peak} バイト");
}

#[test]
fn marking_the_whole_text_allocates_only_the_output() {
    let text = format!("{}needle", "あ".repeat(LEN / 3));
    let re = build_pattern("needle", false, false, true).unwrap();
    let (peak, marked) = peak_of(|| mark_all_matches(&text, &re, true));
    assert!(marked.ends_with("\x01needle\x02"));
    assert!(peak < text.len() * 2 + FIXED, "{peak} バイト");
}
