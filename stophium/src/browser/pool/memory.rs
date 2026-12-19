//! How much memory the machine has free, and how much one browser holds. In a cgroup with a
//! limit, as in a container, free memory is the cgroup's, not the host's.

use std::fs;
use std::path::{Path, PathBuf};

/// The memory free for more reads, in bytes: the least of what the kernel can give without
/// swapping and what this process's cgroup still allows, its reclaimable page cache counted
/// as free.
pub(crate) fn available() -> Option<u64> {
    let machine = meminfo_available();
    let cgroup = cgroup().and_then(|dir| cgroup_available(&dir));
    match (machine, cgroup) {
        (Some(machine), Some(cgroup)) => Some(machine.min(cgroup)),
        (machine, cgroup) => machine.or(cgroup),
    }
}

/// The memory this process may use at most, in bytes: its cgroup's limit, else the machine's.
pub(crate) fn total() -> u64 {
    let limit = cgroup().and_then(|dir| fs::read_to_string(dir.join("memory.max")).ok());
    let limit = limit.and_then(|limit| limit.trim().parse::<u64>().ok());
    let machine = fs::read_to_string("/proc/meminfo").ok().and_then(|info| {
        kilobytes(
            info.lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))?,
        )
    });
    match (limit, machine) {
        (Some(limit), Some(machine)) => limit.min(machine),
        (limit, machine) => limit.or(machine).unwrap_or(u64::MAX),
    }
}

fn meminfo_available() -> Option<u64> {
    let info = fs::read_to_string("/proc/meminfo").ok()?;
    kilobytes(
        info.lines()
            .find_map(|line| line.strip_prefix("MemAvailable:"))?,
    )
}

/// This process's cgroup v2 folder.
fn cgroup() -> Option<PathBuf> {
    let groups = fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
    Some(Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

/// The cgroup's limit less what it holds, its page cache counted as free but not its shared
/// memory, which Chromium keeps in `/dev/shm` and the kernel cannot drop; `None` when it has
/// no limit. Counting only inactive cache as free took the browser's own mapped binary for
/// used memory and kept sessions from waking on a machine with room for them.
fn cgroup_available(dir: &Path) -> Option<u64> {
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let limit: u64 = read("memory.max")?.trim().parse().ok()?;
    let current: u64 = read("memory.current")?.trim().parse().ok()?;
    let stat = read("memory.stat").unwrap_or_default();
    let field = |name: &str| {
        stat.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
            .and_then(|bytes| bytes.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let cache = field("file").saturating_sub(field("shmem"));
    Some(limit.saturating_sub(current.saturating_sub(cache)))
}

#[cfg(test)]
#[test]
fn page_cache_counts_as_free_and_shared_memory_does_not() {
    let dir = std::env::temp_dir().join(format!("stophium-cgroup-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mib = 1 << 20;
    fs::write(dir.join("memory.max"), format!("{}\n", 2048 * mib)).unwrap();
    fs::write(dir.join("memory.current"), format!("{}\n", 1600 * mib)).unwrap();
    let stat = format!(
        "anon {}\nfile {}\nshmem {}\ninactive_file {}\n",
        900 * mib,
        700 * mib,
        200 * mib,
        100 * mib
    );
    fs::write(dir.join("memory.stat"), stat).unwrap();
    assert_eq!(cgroup_available(&dir), Some((2048 - 1600 + 500) * mib));
    fs::remove_dir_all(dir).ok();
}

/// Proportional set size of every process in the process group `group`, in bytes, so memory
/// Chromium's processes share counts once.
pub(crate) fn group_pss(group: i32) -> u64 {
    let Ok(entries) = fs::read_dir("/proc") else {
        return 0;
    };
    let group = group.to_string();
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| crate::browser::launch::stat(*pid, 2).as_deref() == Some(group.as_str()))
        .map(pss)
        .sum()
}

fn pss(pid: i32) -> u64 {
    let rollup = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    rollup
        .lines()
        .find_map(|line| line.strip_prefix("Pss:"))
        .and_then(kilobytes)
        .unwrap_or(0)
}

/// A `  1234 kB` value in bytes.
fn kilobytes(value: &str) -> Option<u64> {
    let kb: u64 = value.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kb.checked_mul(1024)
}
