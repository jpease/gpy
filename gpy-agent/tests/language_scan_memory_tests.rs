//! What a language scan leaves on the heap. A binary of its own: it counts
//! every allocation of the process, so no other test may run beside it.

// That build has an allocator of its own.
#![cfg(not(feature = "heap-profile"))]

use gpy_agent::language::detector::Detector;
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Bytes allocated and not freed.
static LIVE: AtomicUsize = AtomicUsize::new(0);

struct Counting;

#[allow(
    unsafe_code,
    reason = "GlobalAlloc is an unsafe trait; every call is passed on to System unchanged"
)]
// SAFETY: each method forwards its arguments to `System`, which upholds the contract.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller upholds `alloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Files whose paths and contents reach every lazily built matcher state a
/// scan uses: the exclusion globs and, for `.h` and `.ts`, the heuristics.
fn write_project(root: &Path) {
    for index in 0..200_u32 {
        let dir = root.join(format!("module{}/part-{index}", index % 7));
        std::fs::create_dir_all(&dir).expect("project directory");
        for (name, contents) in [
            (
                format!("view_{index}.h"),
                "#include <vector>\nclass A {};\n",
            ),
            (format!("Item{index}.ts"), "import { a } from './a';\n"),
            (format!("item-{index}.rs"), "fn main() {}\n"),
        ] {
            std::fs::write(dir.join(name), contents.repeat(20)).expect("project file");
        }
    }
}

#[test]
fn repeated_scans_leave_no_matcher_memory_behind() {
    let project = tempfile::TempDir::new().expect("temp dir");
    write_project(project.path());
    // The first scan compiles the shared matchers, which stay.
    assert!(!Detector::detect_directory(project.path()).is_empty());
    let after_first = LIVE.load(Ordering::Relaxed);

    // Each scan walks on new threads.
    for _ in 0..12_u32 {
        assert!(!Detector::detect_directory(project.path()).is_empty());
    }

    let grown = LIVE.load(Ordering::Relaxed).saturating_sub(after_first);
    assert!(
        grown < 64 * 1024,
        "12 more scans left {grown} bytes on the heap ({after_first} after the first)"
    );
}
