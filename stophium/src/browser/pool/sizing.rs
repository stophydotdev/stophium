//! How many browsers and sessions a machine holds, from the memory this process may use and
//! its cores, so the defaults fit a 2 GB machine as well as a large one.

use super::{memory, room};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

/// What one browser holds with no page open.
const BROWSER: u64 = 384 * MIB;

/// What one session costs its browser: a parked one far less, a live one more, and wakes
/// wait for room in memory anyway.
const SESSION: u64 = 32 * MIB;

/// Browsers and sessions sized for this machine.
///
/// The rule: one browser per GiB of memory the process may use (its cgroup's limit, else the
/// machine's), at least one, and no more than the reads at once need: cores times
/// `per_core`, over `contexts` reads per browser. Each browser holds as many sessions as its
/// share of memory has room for, less 384 MiB for the browser itself, at 32 MiB a session,
/// at least one. A Fly `performance-1x` (2 GB, one core) gets one browser of 52 sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizing {
    /// Browsers a pool keeps.
    pub browsers: u32,
    /// Sessions one browser holds.
    pub sessions_per_browser: u32,
}

impl Sizing {
    /// The sizes for this machine, for a pool with `contexts` reads per browser and
    /// `per_core` reads per core.
    #[must_use]
    pub fn for_this_machine(contexts: u32, per_core: u32) -> Self {
        let capacity = u64::from(per_core.max(1)) * room::cores();
        Self::of(memory::total(), capacity, contexts)
    }

    pub(crate) fn of(memory: u64, capacity: u64, contexts: u32) -> Self {
        let needed = capacity.div_ceil(u64::from(contexts.max(1))).max(1);
        let browsers = (memory / GIB).clamp(1, needed);
        let share = memory / browsers;
        let sessions = (share.saturating_sub(BROWSER) / SESSION).max(1);
        Self {
            browsers: u32::try_from(browsers).unwrap_or(u32::MAX),
            sessions_per_browser: u32::try_from(sessions).unwrap_or(u32::MAX),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GIB, MIB, Sizing};

    #[test]
    fn a_machine_gets_a_browser_per_gib_up_to_what_its_reads_need_and_sessions_by_memory() {
        let sized = |memory, capacity, contexts| {
            let Sizing {
                browsers,
                sessions_per_browser,
            } = Sizing::of(memory, capacity, contexts);
            (browsers, sessions_per_browser)
        };
        assert_eq!(sized(2 * GIB, 3, 3), (1, 52));
        assert_eq!(sized(8 * GIB, 6, 3), (2, 116));
        assert_eq!(sized(8 * GIB, 30, 3), (8, 20));
        assert_eq!(sized(512 * MIB, 3, 3), (1, 4));
        assert_eq!(sized(100 * MIB, 3, 3), (1, 1));
    }
}
