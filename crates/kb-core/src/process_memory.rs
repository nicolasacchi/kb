//! How much memory this process has, how much of it is in use, and how much the
//! allocator only keeps for later.
//!
//! An allocator can give most of what is freed back to itself, not to the system:
//! after a day the process can be several times larger than what it holds. The
//! size alone cannot tell a cache that is too big from that, and the two need
//! different cures.

use serde::Serialize;
use std::sync::OnceLock;

/// All in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProcessMemory {
    /// What the system counts for this process, mapped files included.
    pub resident_bytes: u64,
    /// The part of it that is the process's own data.
    pub anonymous_bytes: u64,
    /// What the code holds right now, over all arenas.
    pub in_use_bytes: u64,
    /// Freed by the code and kept by the allocator. Part of it may already be
    /// back with the system, so it can exceed the difference of the others.
    pub kept_free_bytes: u64,
}

/// The half of the answer only the allocator knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapUse {
    pub in_use_bytes: u64,
    pub kept_free_bytes: u64,
}

static HEAP_READER: OnceLock<fn() -> Option<HeapUse>> = OnceLock::new();

/// For a binary that brings an allocator of its own. Without it the one of glibc
/// is asked. The first call counts.
pub fn set_heap_reader(reader: fn() -> Option<HeapUse>) {
    let _ = HEAP_READER.set(reader);
}

/// `None` where the allocator or the system does not say (not Linux with glibc).
///
/// Takes the lock of every arena for a moment and walks its free lists, so it is
/// for a question somebody asks, not for a timer. Blocking.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn read() -> Option<ProcessMemory> {
    let (resident_bytes, anonymous_bytes) =
        parse_status(&std::fs::read_to_string("/proc/self/status").ok()?)?;
    let heap = match HEAP_READER.get() {
        Some(reader) => reader()?,
        None => glibc_heap(),
    };
    Some(ProcessMemory {
        resident_bytes,
        anonymous_bytes,
        in_use_bytes: heap.in_use_bytes,
        kept_free_bytes: heap.kept_free_bytes,
    })
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn glibc_heap() -> HeapUse {
    // SAFETY: no arguments, returns a plain struct of counters; glibc takes its
    // own locks.
    let heap = unsafe { libc::mallinfo2() };
    HeapUse {
        in_use_bytes: (heap.uordblks as u64).saturating_add(heap.hblkhd as u64),
        kept_free_bytes: heap.fordblks as u64,
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn read() -> Option<ProcessMemory> {
    None
}

/// What this process made the disk do since it started, over all its threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskReads {
    /// Page faults that had to wait for the disk.
    pub major_faults: u64,
    /// Bytes read from the disk, faults included. What the page cache had is
    /// not counted.
    pub bytes: u64,
}

/// One system call that asks no disk, so it is cheap enough for every request.
/// `None` where the system does not count this way.
#[cfg(target_os = "linux")]
pub fn disk_reads() -> Option<DiskReads> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: the pointer is to a `rusage` of our own, which the call fills in;
    // all zeroes is a valid value of it too.
    let usage = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        usage.assume_init()
    };
    Some(DiskReads {
        major_faults: usage.ru_majflt as u64,
        // Linux counts blocks of 512 bytes here, whatever the disk has.
        bytes: usage.ru_inblock as u64 * 512,
    })
}

#[cfg(not(target_os = "linux"))]
pub fn disk_reads() -> Option<DiskReads> {
    None
}

/// `VmRSS` and `RssAnon` of `/proc/<pid>/status`, in bytes.
#[cfg_attr(not(all(target_os = "linux", target_env = "gnu")), allow(dead_code))]
fn parse_status(text: &str) -> Option<(u64, u64)> {
    let kib = |key: &str| {
        let rest = text.lines().find_map(|l| l.strip_prefix(key))?;
        rest.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()
    };
    Some((kib("VmRSS:")? * 1024, kib("RssAnon:")? * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_two_sizes_of_a_status_file() {
        let text = "Name:\tkb\nVmHWM:\t 9 kB\nVmRSS:\t  3203404 kB\nRssAnon:\t 3052820 kB\n";
        assert_eq!(
            parse_status(text),
            Some((3_203_404 * 1024, 3_052_820 * 1024))
        );
        assert_eq!(parse_status("Name:\tkb\nVmRSS:\t12 kB\n"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn disk_reads_only_grow() {
        let before = disk_reads().unwrap();
        let after = disk_reads().unwrap();
        assert!(after.bytes >= before.bytes);
        assert!(after.major_faults >= before.major_faults);
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn what_is_held_is_counted_as_in_use() {
        const HELD: usize = 64 << 20;
        let before = read().unwrap();
        let held = std::hint::black_box(vec![1u8; HELD]);
        let during = read().unwrap();
        // Other tests run beside this one: half of it is proof enough.
        assert!(during.in_use_bytes >= before.in_use_bytes + (HELD as u64) / 2);
        assert!(during.anonymous_bytes <= during.resident_bytes);
        drop(held);
    }
}
