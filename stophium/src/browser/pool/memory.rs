//! How much memory the machine has free, and how much one browser holds. A machine's limit is
//! its cgroup's when it runs in one, as on Fly.io or in a container, else its own.

use std::fs;
use std::path::PathBuf;

/// The memory free for more reads, in bytes: the least of what the kernel can give without
/// swapping and what the cgroup still allows. Page cache counts as free in both, as the
/// kernel drops it before it fails an allocation.
pub(crate) fn available() -> Option<u64> {
    let machine = meminfo_available();
    let cgroup = cgroup().and_then(|dir| cgroup_available(&dir));
    match (machine, cgroup) {
        (Some(machine), Some(cgroup)) => Some(machine.min(cgroup)),
        (machine, cgroup) => machine.or(cgroup),
    }
}

/// `MemAvailable` from `/proc/meminfo`.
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
    Some(PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

/// The cgroup's limit less what it holds, its inactive page cache counted as free; `None`
/// when it has no limit.
fn cgroup_available(dir: &std::path::Path) -> Option<u64> {
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let limit: u64 = read("memory.max")?.trim().parse().ok()?;
    let current: u64 = read("memory.current")?.trim().parse().ok()?;
    let stat = read("memory.stat").unwrap_or_default();
    let cache = stat
        .lines()
        .find_map(|line| line.strip_prefix("inactive_file "))
        .and_then(|bytes| bytes.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Some(limit.saturating_sub(current.saturating_sub(cache)))
}

/// Proportional set size of every process in the process group `group`, in bytes: memory
/// shared between Chromium's processes counts once.
pub(crate) fn group_pss(group: i32) -> u64 {
    let Ok(entries) = fs::read_dir("/proc") else {
        return 0;
    };
    let pids = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok());
    let members =
        pids.filter(|pid| crate::browser::launch::stat(*pid, 2) == Some(group.to_string()));
    members.map(pss).sum()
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::cgroup_available;

    #[test]
    fn a_cgroup_leaves_its_limit_less_what_it_holds_with_inactive_cache_free() {
        let dir = std::env::temp_dir().join(format!("stophium-cgroup-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("memory.max"), "2147483648\n").unwrap();
        fs::write(dir.join("memory.current"), "1610612736\n").unwrap();
        fs::write(dir.join("memory.stat"), "anon 1\ninactive_file 536870912\n").unwrap();
        assert_eq!(cgroup_available(&dir), Some(1 << 30));
        fs::write(dir.join("memory.max"), "max\n").unwrap();
        assert_eq!(cgroup_available(&dir), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
