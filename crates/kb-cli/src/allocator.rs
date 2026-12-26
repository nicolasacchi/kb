//! The allocator of the `kb` binary on x86-64 Linux: jemalloc.
//!
//! The one of glibc keeps what is freed. A daemon that had just started held
//! 192 MB and kept 698 MB more, and grew to almost 5 GB within a day. jemalloc
//! gives memory back after a few seconds, and typical searches took a third less
//! time with it. It replaces `malloc` for the C libraries too (sqlite, zstd).
//!
//! Only there: elsewhere the page size of the machine that builds may differ
//! from the one that runs it, which jemalloc does not survive.

use kb_core::process_memory::{set_heap_reader, HeapUse};
use tikv_jemalloc_ctl::{epoch, stats};

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Read by jemalloc before `main`. A thread of its own gives pages back two
/// seconds after they were freed, so an idle daemon shrinks as well. Eight
/// arenas: the default of four for each core kept 60 MB more on eight cores and
/// was not faster. The environment variable `MALLOC_CONF` overrides it.
#[allow(non_upper_case_globals)]
#[export_name = "malloc_conf"]
pub static malloc_conf: &[u8] =
    b"background_thread:true,dirty_decay_ms:2000,muzzy_decay_ms:0,narenas:8\0";

/// Lets `kb metrics --memory` ask this allocator instead of the one of glibc.
pub fn install_reader() {
    set_heap_reader(heap_use);
}

fn heap_use() -> Option<HeapUse> {
    // The counters are a copy, renewed by this.
    epoch::advance().ok()?;
    let in_use = stats::allocated::read().ok()? as u64;
    let resident = stats::resident::read().ok()? as u64;
    Some(HeapUse {
        in_use_bytes: in_use,
        kept_free_bytes: resident.saturating_sub(in_use),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_is_held() {
        const HELD: usize = 64 << 20;
        let before = heap_use().unwrap();
        let held = std::hint::black_box(vec![1u8; HELD]);
        let during = heap_use().unwrap();
        // Other tests run beside this one: half of it is proof enough.
        assert!(during.in_use_bytes >= before.in_use_bytes + (HELD as u64) / 2);
        drop(held);
    }

    /// The settings are found by name at link time: a wrong name would be
    /// ignored without a word.
    #[test]
    fn the_settings_are_the_ones_above() {
        assert!(tikv_jemalloc_ctl::opt::background_thread::read().unwrap());
        // SAFETY: the name ends in a zero byte and the value has the type the
        // manual gives for it (ssize_t).
        let decay: isize =
            unsafe { tikv_jemalloc_ctl::raw::read(b"opt.dirty_decay_ms\0") }.unwrap();
        assert_eq!(decay, 2000);
        assert_eq!(tikv_jemalloc_ctl::opt::narenas::read().unwrap(), 8);
    }

    #[test]
    fn c_libraries_use_it_too() {
        const HELD: usize = 64 << 20;
        let before = heap_use().unwrap();
        // SAFETY: a plain allocation, written once and freed below.
        let p = unsafe { libc::malloc(HELD) };
        assert!(!p.is_null());
        unsafe { p.cast::<u8>().write_volatile(1) };
        let during = heap_use().unwrap();
        unsafe { libc::free(p) };
        assert!(during.in_use_bytes >= before.in_use_bytes + (HELD as u64) / 2);
    }
}
