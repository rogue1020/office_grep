//! メモリの割り当て（mimalloc）と、検索が終わったあとの OS への返却。

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// 空いているメモリを、別のスレッドで OS へ返す。
///
/// mimalloc は、終わったスレッドが使っていたメモリを、次の割り当てに備えて抱え続ける。検索スレッドは
/// 検索のたびに終わるので、呼ばないと検索中の最大量に近いメモリが残る。数十 ms かかることが
/// あるため、描画スレッドでは行わない。スレッドを作れなければ何もしない（次の検索の完了時に返る）。
pub(crate) fn release_unused() -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .spawn(|| mimalloc::collect(true))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// このプロセスがコミットしているメモリのバイト数
    fn committed() -> usize {
        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        // SAFETY: `counters` は有効な書き込み先で、`cb` にその大きさを渡している
        unsafe {
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            assert_ne!(
                K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size),
                0
            );
            counters.PagefileUsage
        }
    }

    /// 同時に走るほかのテストの割り当てが混ざらないよう、下のテストだけを別のプロセスで動かす。
    #[test]
    fn memory_of_finished_threads_goes_back_to_the_os() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "memory::tests::measure_in_own_process",
            ])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        // 名前が変わって 0 件になっても成功扱いになるので、実行した件数も確かめる
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
    }

    #[test]
    #[ignore = "memory_of_finished_threads_goes_back_to_the_os が別のプロセスで動かす"]
    fn measure_in_own_process() {
        const MB: usize = 1024 * 1024;
        std::thread::spawn(|| {
            let blocks: Vec<Vec<u8>> = (0..256 * 1024).map(|i| vec![i as u8; 1024]).collect();
            std::hint::black_box(&blocks);
        })
        .join()
        .unwrap();
        let before = committed();
        if let Some(thread) = release_unused() {
            thread.join().unwrap();
        }
        let after = committed();
        assert!(
            after + 128 * MB < before,
            "返却前 {} MB、返却後 {} MB",
            before / MB,
            after / MB
        );
    }
}
