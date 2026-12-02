//! Measures the memory used by the browser and its child processes, and compresses
//! cold memory into zram.
//!
//! **Measurement.** The governed figure is `Pss_Anon + Pss_Shmem` summed over the
//! browser process and its descendants, plus their swapped-out memory (`SwapPss`)
//! divided by the zram compression ratio, because compressed pages still occupy RAM in
//! the zram pool. PSS splits shared pages between the processes that map them, so
//! nothing is counted twice. File-backed pages (the mapped CEF library and resources)
//! are left out: they are clean page cache the kernel can drop at any time.
//!
//! **Reclaim.** `memory.reclaim` asks the kernel to reclaim memory from a cgroup. The
//! kernel's LRU (MGLRU where enabled) picks the coldest pages first, which are the
//! pages of frozen tabs that nothing has touched since they were frozen. It is used
//! only on cgroups that contain nothing but browser processes, for anonymous memory
//! only where the kernel supports it (`swappiness=max`, Linux 6.16+), and only when all
//! swap is zram, so page contents never reach a disk. `memory.reclaim` needs Linux 5.19.
//!
//! Reading `smaps_rollup` walks page tables and writing `memory.reclaim` blocks, so
//! both run on a dedicated thread.

#[cfg(target_os = "linux")]
use crate::system::scope::{self, Scope};
use std::collections::{HashMap, HashSet};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
#[cfg(target_os = "linux")]
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::Instant;

/// `EAGAIN`: `memory.reclaim` reclaimed less than requested.
const EAGAIN: i32 = 11;
/// `EINVAL`: kernels before 6.16 do not accept the `swappiness=` argument.
const EINVAL: i32 = 22;

/// Shared view of the latest measurement.
#[derive(Debug, Default)]
struct Stats {
    /// Governed memory in bytes; 0 until the first sample.
    governed: AtomicU64,
    /// Whether compressing memory into zram is possible on this system.
    reclaim_available: AtomicBool,
    /// Whether the zram swap devices are (almost) full, so compressing would fail.
    swap_full: AtomicBool,
    /// Whether the system runs out of memory and swap (see `memory_low`).
    memory_low: AtomicBool,
}

/// Free swap below which compressing is paused: `memory.reclaim` cannot move memory
/// into a full zram device and only burns CPU scanning for it.
const MIN_FREE_SWAP: u64 = 256 * 1024 * 1024;

/// Handle to the memory thread.
#[derive(Clone)]
pub struct Monitor {
    stats: Arc<Stats>,
    requests: Sender<Request>,
}

/// Bytes to compress, the client ids of renderers whose tabs may all be compressed, and
/// whether only those renderers may be compressed (nothing else when they have no
/// cgroups of their own).
type Request = (u64, HashSet<u32>, bool);

impl Monitor {
    /// Asks the memory thread to compress up to `bytes` of cold browser memory, from
    /// the renderers with client ids in `renderers` first when they have cgroups of
    /// their own (see `scope`). Returns immediately; the effect shows up in later
    /// samples.
    pub fn request_reclaim(&self, bytes: u64, renderers: HashSet<u32>) {
        self.send((bytes, renderers, false));
    }

    /// Asks the memory thread to compress all anonymous memory of the renderers with
    /// client ids in `renderers`, and nothing else. Without per-renderer cgroups nothing
    /// is compressed (a warning says so once): the alternative would compress the
    /// browser, GPU and utility processes, which are always in use, and tabs whose
    /// background purge has not run yet.
    pub fn compress_renderers(&self, renderers: HashSet<u32>) {
        self.send((u64::MAX, renderers, true));
    }

    fn send(&self, request: Request) {
        if self.requests.send(request).is_err() {
            eprintln!("error: the memory thread has stopped");
        }
    }

    /// Latest governed memory in bytes, or `None` before the first sample.
    pub fn governed(&self) -> Option<u64> {
        Some(self.stats.governed.load(Ordering::Relaxed)).filter(|&b| b > 0)
    }

    /// Whether compressing memory is possible now: all swap is zram and it has room.
    pub fn reclaim_available(&self) -> bool {
        self.stats.reclaim_available.load(Ordering::Relaxed)
            && !self.stats.swap_full.load(Ordering::Relaxed)
    }

    /// Whether the whole system runs out of memory and swap (see `memory_low`). The
    /// kernel's out-of-memory killer is then near, and it would kill renderers (tabs
    /// crash and lose their state). Low available memory alone does not count: with
    /// zram, pages moved to swap leave little memory available in ordinary use.
    pub fn under_pressure(&self) -> bool {
        self.stats.memory_low.load(Ordering::Relaxed)
    }
}

/// Starts the memory thread: samples every `interval` and serves reclaim requests.
#[cfg(target_os = "linux")]
pub fn spawn(interval: Duration) -> Result<Monitor, String> {
    let stats = Arc::new(Stats::default());
    let (requests, receiver) = mpsc::channel();
    match zram_ratio() {
        Ok(_) => stats.reclaim_available.store(true, Ordering::Relaxed),
        Err(reason) => eprintln!("warning: memory compression is disabled: {reason}"),
    }
    let shared = stats.clone();
    let root = std::process::id();
    std::thread::Builder::new()
        .name("memory".to_string())
        .spawn(move || run(root, interval, &shared, &receiver))
        .map_err(|e| format!("cannot start the memory thread: {e}"))?;
    Ok(Monitor { stats, requests })
}

#[cfg(target_os = "linux")]
fn run(root: u32, interval: Duration, stats: &Stats, requests: &Receiver<Request>) {
    let mut pids = Vec::new();
    let mut last_full: Option<(Instant, Footprint)> = None;
    let mut renderers_only_warned = false;
    loop {
        // Inside the browser's scope, the page-table walk is skipped while the scope's
        // cgroup counters show no change (see `full_sample_due`). Once another program
        // moved the browser out, the scope holds none of its processes and the counters
        // stop moving: the scope is given up and every sample walks the process tree.
        let scope = scope::current().filter(|scope| scope.still_inside());
        let footprint = scope.and_then(|scope| match footprint(scope.root()) {
            Ok(footprint) => Some(footprint),
            Err(e) => {
                eprintln!("warning: {e}");
                None
            }
        });
        let now = Instant::now();
        let due = full_sample_due(
            last_full.map(|(at, before)| (now.duration_since(at), before)),
            footprint,
        );
        match due.then(|| sample(root)) {
            None => {}
            Some(Ok(sample)) => {
                last_full = footprint.map(|f| (now, f));
                let ratio = if stats.reclaim_available.load(Ordering::Relaxed) {
                    zram_ratio().unwrap_or(1.0)
                } else {
                    1.0
                };
                let governed = sample.resident + (sample.swapped as f64 / ratio) as u64;
                stats.governed.store(governed, Ordering::Relaxed);
                pids = sample.pids;
            }
            Some(Err(e)) => eprintln!("warning: memory sampling failed: {e}"),
        }
        if stats.reclaim_available.load(Ordering::Relaxed) {
            update_swap_full(stats);
        }
        update_memory_low(stats);
        match requests.recv_timeout(interval) {
            Ok((bytes, renderers, renderers_only)) => {
                let scope = scope::current();
                let result = if renderers_only && !scope.is_some_and(Scope::knows_client_ids) {
                    if !renderers_only_warned {
                        renderers_only_warned = true;
                        eprintln!(
                            "warning: frozen tabs are not compressed: renderers have no cgroups of their own"
                        );
                    }
                    Ok(())
                } else {
                    match scope {
                        Some(scope) => reclaim_in_scope(scope, bytes, &renderers),
                        None => reclaim(&pids, bytes),
                    }
                };
                if let Err(e) = result {
                    eprintln!("warning: memory compression failed: {e}");
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The scope's cgroup counters: `anon + shmem` and `memory.swap.current`, bytes.
type Footprint = (u64, u64);

/// Longest time the governed figure goes without a full sample.
const FULL_SAMPLE_MAX_AGE: Duration = Duration::from_secs(20);
/// Change in the cgroup counters that triggers a full sample.
const FULL_SAMPLE_DELTA: u64 = 8 * 1024 * 1024;

/// Whether to walk every process's page tables (`smaps_rollup`) now. That walk costs a
/// few percent of a core every sample with a handful of heavy tabs, almost all of it
/// kernel time. The scope's cgroup counters cost one file read but are not the
/// governed figure (they count pages no process maps), so they only tell when the
/// governed figure may have changed: a full sample is due when they moved by
/// `FULL_SAMPLE_DELTA` since the last one, when that one is `FULL_SAMPLE_MAX_AGE`
/// old, or when there are no counters to compare. `last` is the age and counters of
/// the last full sample.
fn full_sample_due(last: Option<(Duration, Footprint)>, now: Option<Footprint>) -> bool {
    let (Some((age, (resident, swap))), Some((resident_now, swap_now))) = (last, now) else {
        return true;
    };
    age >= FULL_SAMPLE_MAX_AGE
        || resident.abs_diff(resident_now) + swap.abs_diff(swap_now) >= FULL_SAMPLE_DELTA
}

#[cfg(target_os = "linux")]
fn footprint(scope: &std::path::Path) -> Result<Footprint, String> {
    let read = |file: &str| {
        std::fs::read_to_string(scope.join(file))
            .map_err(|e| format!("cannot read {}: {e}", scope.join(file).display()))
    };
    let stat = read("memory.stat")?;
    let resident = parse_stat(&stat, "anon").unwrap_or(0) + parse_stat(&stat, "shmem").unwrap_or(0);
    let swap = read("memory.swap.current")?
        .trim()
        .parse()
        .map_err(|e| format!("invalid memory.swap.current in {}: {e}", scope.display()))?;
    Ok((resident, swap))
}

struct Sample {
    /// `Pss_Anon + Pss_Shmem`, bytes.
    resident: u64,
    /// `SwapPss`, bytes.
    swapped: u64,
    pids: Vec<u32>,
}

#[cfg(target_os = "linux")]
fn sample(root: u32) -> std::io::Result<Sample> {
    let pids = match scope::current() {
        Some(scope) => scope_pids(scope.root())?,
        None => descendants_of(root)?,
    };
    let (mut resident, mut swapped) = (0, 0);
    for pid in &pids {
        if let Ok(rollup) = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) {
            resident += parse_kib(&rollup, "Pss_Anon:").unwrap_or(0)
                + parse_kib(&rollup, "Pss_Shmem:").unwrap_or(0);
            swapped += parse_kib(&rollup, "SwapPss:").unwrap_or(0);
        }
    }
    Ok(Sample {
        resident,
        swapped,
        pids,
    })
}

/// Every process in the cgroup tree below `dir`. The browser's own scope holds exactly
/// its processes, so this replaces a walk over every process on the system.
#[cfg(target_os = "linux")]
fn scope_pids(dir: &std::path::Path) -> std::io::Result<Vec<u32>> {
    let mut pids: Vec<u32> = std::fs::read_to_string(dir.join("cgroup.procs"))?
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            // A renderer's cgroup can disappear between listing and reading.
            match scope_pids(&entry.path()) {
                Ok(more) => pids.extend(more),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(pids)
}

/// `root` and its descendants, from a walk over `/proc`.
#[cfg(target_os = "linux")]
fn descendants_of(root: u32) -> std::io::Result<Vec<u32>> {
    let mut parents = HashMap::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        // Processes can exit between listing and reading; skip them.
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status"))
            && let Some(ppid) = parse_ppid(&status)
        {
            parents.insert(pid, ppid);
        }
    }
    Ok(descendants(root, &parents))
}

/// Reclaims up to `bytes` of anonymous memory from the cgroups that hold only browser
/// processes, split in proportion to their anonymous memory.
#[cfg(target_os = "linux")]
fn reclaim(pids: &[u32], bytes: u64) -> Result<(), String> {
    let ours: HashSet<u32> = pids.iter().copied().collect();
    let mut groups: Vec<(PathBuf, u64)> = Vec::new();
    for dir in cgroups_of(pids) {
        let procs = std::fs::read_to_string(dir.join("cgroup.procs"))
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        if !exclusive(&procs, &ours) {
            continue;
        }
        let stat = std::fs::read_to_string(dir.join("memory.stat"))
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        if let Some(anon) = parse_stat(&stat, "anon") {
            groups.push((dir, anon));
        }
    }
    if groups.iter().all(|(_, anon)| *anon == 0) {
        return Err("no cgroup contains only browser processes".to_string());
    }
    reclaim_from(&groups, bytes)
}

/// Reclaims up to `bytes` in the browser's own scope, only from the renderers in
/// `renderers` (those whose tabs may all be compressed), in proportion to their
/// anonymous memory; never from the browser, GPU and utility processes, which are
/// always in use, or from renderers of tabs in use. Without renderer client ids (no
/// process titles), from the whole scope, where the kernel's LRU picks the coldest
/// pages.
#[cfg(target_os = "linux")]
fn reclaim_in_scope(scope: &Scope, bytes: u64, renderers: &HashSet<u32>) -> Result<(), String> {
    if !scope.knows_client_ids() {
        return reclaim_from(&[(scope.root().to_path_buf(), 1)], bytes);
    }
    let mut groups = Vec::new();
    for dir in scope.renderer_cgroups(renderers) {
        // A renderer's cgroup disappears when it exits.
        if let Ok(stat) = std::fs::read_to_string(dir.join("memory.stat"))
            && let Some(anon) = parse_stat(&stat, "anon")
        {
            groups.push((dir, anon));
        }
    }
    let cold: u64 = groups.iter().map(|(_, anon)| anon).sum();
    reclaim_from(&groups, bytes.min(cold))
}

/// Writes `memory.reclaim` for each cgroup, splitting `bytes` in proportion to the
/// weights (their anonymous memory).
#[cfg(target_os = "linux")]
fn reclaim_from(groups: &[(PathBuf, u64)], bytes: u64) -> Result<(), String> {
    let total: u64 = groups.iter().map(|(_, anon)| anon).sum();
    for (dir, anon) in groups {
        let share = (u128::from(bytes) * u128::from(*anon) / u128::from(total.max(1))) as u64;
        if share < 1024 * 1024 {
            continue;
        }
        let file = dir.join("memory.reclaim");
        // Anonymous memory only where supported (Linux 6.16+); older kernels reclaim
        // file cache as well, which is less effective but harmless.
        let mut result = std::fs::write(&file, format!("{share} swappiness=max"));
        if result
            .as_ref()
            .is_err_and(|e| e.raw_os_error() == Some(EINVAL))
        {
            result = std::fs::write(&file, share.to_string());
        }
        match result {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(EAGAIN) => {}
            Err(e) => return Err(format!("cannot write {}: {e}", file.display())),
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn cgroups_of(pids: &[u32]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = pids
        .iter()
        .filter_map(|pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok())
        .filter_map(|c| parse_cgroup_path(&c))
        .map(|p| PathBuf::from("/sys/fs/cgroup").join(p.trim_start_matches('/')))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Pauses compression while the swap devices have less than `MIN_FREE_SWAP` free, and
/// says so when that changes.
#[cfg(target_os = "linux")]
fn update_swap_full(stats: &Stats) {
    let free = match std::fs::read_to_string("/proc/swaps") {
        Ok(swaps) => swap_free(&swaps),
        Err(e) => {
            eprintln!("warning: cannot read /proc/swaps: {e}");
            return;
        }
    };
    let full = free < MIN_FREE_SWAP;
    if stats.swap_full.swap(full, Ordering::Relaxed) != full {
        if full {
            eprintln!(
                "warning: zram swap is full ({} MiB free); compressing tabs pauses",
                free / 1024 / 1024
            );
        } else {
            eprintln!("warning: zram swap has room again; compressing tabs resumes");
        }
    }
}

/// Records whether the system runs out of memory and swap (see `memory_low`), and says
/// so when that changes.
#[cfg(target_os = "linux")]
fn update_memory_low(stats: &Stats) {
    let was_low = stats.memory_low.load(Ordering::Relaxed);
    let low = match std::fs::read_to_string("/proc/meminfo") {
        Ok(meminfo) => memory_low(&meminfo, was_low),
        Err(e) => {
            eprintln!("warning: cannot read /proc/meminfo: {e}");
            return;
        }
    };
    let Some(low) = low else {
        eprintln!("warning: /proc/meminfo lacks MemTotal, MemAvailable, SwapTotal or SwapFree");
        return;
    };
    if stats.memory_low.swap(low, Ordering::Relaxed) != low {
        if low {
            eprintln!(
                "warning: the system is out of memory and swap; the least recently used tabs are discarded whatever their age"
            );
        } else {
            eprintln!("warning: the system has memory available again");
        }
    }
}

/// Available memory under which the system can count as out of memory, whatever the
/// share of RAM: the kernel keeps its own reserves below about this much, and reclaim
/// then stalls every program.
const MIN_AVAILABLE: u64 = 256 * 1024 * 1024;

/// Whether the system runs out of memory and swap, from `/proc/meminfo`: `MemAvailable`
/// below 5 % of `MemTotal` (and below `MIN_AVAILABLE` at least) while `SwapFree` is below
/// 10 % of `SwapTotal` or there is no swap. Both must be low, as for the out-of-memory
/// killer: with zram, little memory is available in ordinary use while swap still has
/// room. Once low (`was_low`), the system stays low until memory reaches 7.5 % or free
/// swap 15 %, so that one discard does not end the state and the next sample start it
/// again. `None` when a field is missing or malformed.
fn memory_low(meminfo: &str, was_low: bool) -> Option<bool> {
    let field = |name: &str| -> Option<u64> {
        let line = meminfo.lines().find(|l| l.starts_with(name))?;
        let rest = line.strip_prefix(name)?.trim_start().strip_suffix("kB")?;
        rest.trim().parse::<u64>().ok()?.checked_mul(1024)
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    let swap_total = field("SwapTotal:")?;
    let swap_free = field("SwapFree:")?;
    // Thresholds in thousandths: entering, then staying.
    let (memory_per_mille, swap_per_mille) = if was_low { (75, 150) } else { (50, 100) };
    let memory_low = available < (total / 1000 * memory_per_mille).max(MIN_AVAILABLE);
    let swap_low = swap_total == 0 || swap_free < swap_total / 1000 * swap_per_mille;
    Some(memory_low && swap_low)
}

/// Free space on all swap devices, in bytes (`Size - Used` in `/proc/swaps`, KiB).
fn swap_free(swaps: &str) -> u64 {
    swaps
        .lines()
        .skip(1)
        .filter_map(|l| {
            let fields: Vec<u64> = l
                .split_whitespace()
                .skip(2)
                .take(2)
                .filter_map(|f| f.parse().ok())
                .collect();
            Some(fields.first()?.saturating_sub(*fields.get(1)?) * 1024)
        })
        .sum()
}

/// Compression ratio of the zram swap devices, or why compression is unavailable.
#[cfg(target_os = "linux")]
fn zram_ratio() -> Result<f64, String> {
    let swaps = std::fs::read_to_string("/proc/swaps")
        .map_err(|e| format!("cannot read /proc/swaps: {e}"))?;
    let (mut original, mut used) = (0u64, 0u64);
    for device in zram_devices(&swaps)? {
        let stat = std::fs::read_to_string(format!("/sys/block/{device}/mm_stat"))
            .map_err(|e| format!("cannot read zram statistics for {device}: {e}"))?;
        let fields: Vec<u64> = stat
            .split_whitespace()
            .filter_map(|f| f.parse().ok())
            .collect();
        original += fields.first().copied().unwrap_or(0);
        used += fields.get(2).copied().unwrap_or(0);
    }
    // Before anything is compressed, assume a conservative 2:1.
    Ok(if used == 0 {
        2.0
    } else {
        (original as f64 / used as f64).max(1.0)
    })
}

/// Names of the active swap devices if they are all zram; an error otherwise.
fn zram_devices(swaps: &str) -> Result<Vec<String>, String> {
    let devices: Vec<&str> = swaps
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    if devices.is_empty() {
        return Err("no swap is configured".to_string());
    }
    devices
        .iter()
        .map(|d| {
            d.strip_prefix("/dev/")
                .filter(|n| n.starts_with("zram"))
                .map(str::to_string)
                .ok_or_else(|| {
                    format!("swap on {d} is not zram, and page contents must not reach a disk")
                })
        })
        .collect()
}

/// `root` plus every process whose ancestor chain reaches `root`.
fn descendants(root: u32, parents: &HashMap<u32, u32>) -> Vec<u32> {
    let mut out = vec![root];
    for &pid in parents.keys() {
        let mut current = pid;
        // Bounded walk: a pid table snapshot can contain stale cycles in theory.
        for _ in 0..64 {
            match parents.get(&current) {
                Some(&parent) if parent == root => {
                    out.push(pid);
                    break;
                }
                Some(&parent) if parent > 1 => current = parent,
                _ => break,
            }
        }
    }
    out
}

/// Whether every process listed in `cgroup.procs` is one of ours.
fn exclusive(procs: &str, ours: &HashSet<u32>) -> bool {
    let mut any = false;
    for pid in procs.lines().filter_map(|l| l.trim().parse::<u32>().ok()) {
        if !ours.contains(&pid) {
            return false;
        }
        any = true;
    }
    any
}

/// The cgroup v2 path from `/proc/<pid>/cgroup` (`0::/path`).
pub fn parse_cgroup_path(cgroup: &str) -> Option<String> {
    cgroup
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(str::to_string)
}

fn parse_ppid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("PPid:"))
        .and_then(|v| v.trim().parse().ok())
}

/// The value of a `smaps_rollup` line such as `Pss_Anon:`, in bytes.
fn parse_kib(rollup: &str, field: &str) -> Option<u64> {
    let kib: u64 = rollup
        .lines()
        .find_map(|l| l.strip_prefix(field))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib * 1024)
}

/// A `memory.stat` entry, in bytes.
fn parse_stat(stat: &str, key: &str) -> Option<u64> {
    stat.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        (k == key).then(|| v.trim().parse().ok()).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ppid() {
        assert_eq!(parse_ppid("Name:\tbrowser\nPid:\t42\nPPid:\t7\n"), Some(7));
        assert_eq!(parse_ppid("Name:\tx\n"), None);
    }

    #[test]
    fn parses_named_fields_only() {
        let rollup = "Rss:  2000 kB\nPss:  1500 kB\nPss_Anon:  10 kB\nPss_File: 5 kB\nPss_Shmem: 7 kB\nSwapPss: 3 kB\n";
        assert_eq!(parse_kib(rollup, "Pss_Anon:"), Some(10 * 1024));
        assert_eq!(parse_kib(rollup, "Pss_Shmem:"), Some(7 * 1024));
        assert_eq!(parse_kib(rollup, "Pss:"), Some(1500 * 1024));
        assert_eq!(parse_kib(rollup, "SwapPss:"), Some(3 * 1024));
        assert_eq!(parse_kib(rollup, "Swap:"), None);
    }

    #[test]
    fn finds_all_descendants() {
        // 10 is the root; 11 and 12 are children; 13 is a grandchild; 20 is unrelated.
        let parents = HashMap::from([(11, 10), (12, 10), (13, 12), (20, 1), (10, 1)]);
        let mut found = descendants(10, &parents);
        found.sort();
        assert_eq!(found, vec![10, 11, 12, 13]);
    }

    #[test]
    fn stale_cycles_terminate() {
        let parents = HashMap::from([(5, 6), (6, 5)]);
        assert_eq!(descendants(10, &parents), vec![10]);
    }

    #[test]
    fn exclusive_cgroups_contain_only_our_processes() {
        let ours = HashSet::from([10, 11, 12]);
        assert!(exclusive("10\n11\n", &ours));
        assert!(
            !exclusive("10\n99\n", &ours),
            "a foreign process makes it shared"
        );
        assert!(
            !exclusive("", &ours),
            "an empty cgroup has nothing to reclaim"
        );
    }

    #[test]
    fn parses_cgroup_v2_path() {
        assert_eq!(
            parse_cgroup_path("0::/user.slice/app.slice/x.scope\n").as_deref(),
            Some("/user.slice/app.slice/x.scope")
        );
        assert_eq!(parse_cgroup_path("1:name=systemd:/x\n"), None);
    }

    #[test]
    fn parses_memory_stat() {
        let stat = "anon 1048576\nfile 2048\nanon_thp 0\n";
        assert_eq!(parse_stat(stat, "anon"), Some(1048576));
        assert_eq!(parse_stat(stat, "anon_thp"), Some(0));
        assert_eq!(parse_stat(stat, "shmem"), None);
    }

    #[test]
    fn full_samples_follow_cgroup_changes_and_age() {
        const MIB: u64 = 1024 * 1024;
        let base = (500 * MIB, 100 * MIB);
        let recent = Some((Duration::from_secs(2), base));
        assert!(full_sample_due(None, Some(base)), "first sample");
        assert!(full_sample_due(recent, None), "no counters to compare");
        assert!(!full_sample_due(recent, Some(base)), "nothing changed");
        assert!(!full_sample_due(recent, Some((504 * MIB, 103 * MIB))));
        assert!(
            full_sample_due(recent, Some((508 * MIB, 100 * MIB))),
            "grew"
        );
        assert!(
            full_sample_due(recent, Some((496 * MIB, 104 * MIB))),
            "swapped out"
        );
        assert!(full_sample_due(
            Some((FULL_SAMPLE_MAX_AGE, base)),
            Some(base)
        ));
    }

    #[test]
    fn free_swap_sums_every_device() {
        let swaps = "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0 partition\t15919100\t15900668\t100\n/dev/zram1 partition 1000 0 50\n";
        assert_eq!(swap_free(swaps), (15919100 - 15900668 + 1000) * 1024);
        assert_eq!(swap_free("Filename Type Size Used Priority\n"), 0);
    }

    #[test]
    fn only_zram_swap_enables_compression() {
        let zram = "Filename Type Size Used Priority\n/dev/zram0 partition 100 0 100\n";
        assert_eq!(zram_devices(zram), Ok(vec!["zram0".to_string()]));
        let mixed = "Filename Type Size Used Priority\n/dev/zram0 partition 1 0 100\n/swapfile file 1 0 -2\n";
        assert!(
            zram_devices(mixed).is_err(),
            "any disk swap disables compression"
        );
        let none = "Filename Type Size Used Priority\n";
        assert!(zram_devices(none).is_err());
    }

    fn meminfo(
        total_kib: u64,
        available_kib: u64,
        swap_total_kib: u64,
        swap_free_kib: u64,
    ) -> String {
        format!(
            "MemTotal:       {total_kib} kB\nMemFree:          123456 kB\nMemAvailable:   {available_kib} kB\nBuffers:            1024 kB\nSwapTotal:      {swap_total_kib} kB\nSwapFree:       {swap_free_kib} kB\n"
        )
    }

    // About 8 GB of RAM and 4 GB of swap, in KiB. Multiples of 1000 KiB keep the
    // per-mille boundaries exact in bytes.
    const RAM: u64 = 8_000_000;
    const SWAP: u64 = 4_000_000;

    #[test]
    fn out_of_memory_needs_little_memory_and_little_swap() {
        let five = RAM / 20;
        let ten = SWAP / 10;
        assert_eq!(
            memory_low(&meminfo(RAM, five - 1, SWAP, ten - 1), false),
            Some(true)
        );
        assert_eq!(
            memory_low(&meminfo(RAM, five, SWAP, ten - 1), false),
            Some(false)
        );
        assert_eq!(
            memory_low(&meminfo(RAM, five - 1, SWAP, ten), false),
            Some(false)
        );
        // Little memory available while zram still has room is ordinary use.
        assert_eq!(
            memory_low(&meminfo(RAM, 1, SWAP, SWAP / 2), false),
            Some(false)
        );
        assert_eq!(
            memory_low(&meminfo(RAM, RAM / 2, SWAP, 0), false),
            Some(false)
        );
    }

    #[test]
    fn without_swap_little_memory_is_enough() {
        assert_eq!(
            memory_low(&meminfo(RAM, RAM / 20 - 1, 0, 0), false),
            Some(true)
        );
        assert_eq!(
            memory_low(&meminfo(RAM, RAM / 20, 0, 0), false),
            Some(false)
        );
    }

    #[test]
    fn out_of_memory_lasts_until_memory_or_swap_recovers_further() {
        let (seven_and_a_half, fifteen) = (RAM / 1000 * 75, SWAP / 1000 * 150);
        // Between the thresholds: stays as it was.
        let between = meminfo(RAM, RAM / 20 + 1000, SWAP, SWAP / 10 + 1000);
        assert_eq!(memory_low(&between, true), Some(true));
        assert_eq!(memory_low(&between, false), Some(false));
        // Either one recovering past its higher threshold ends it.
        assert_eq!(
            memory_low(&meminfo(RAM, seven_and_a_half, SWAP, 0), true),
            Some(false)
        );
        assert_eq!(
            memory_low(&meminfo(RAM, 0, SWAP, fifteen), true),
            Some(false)
        );
        assert_eq!(
            memory_low(&meminfo(RAM, seven_and_a_half - 1, SWAP, fifteen - 1), true),
            Some(true)
        );
    }

    #[test]
    fn small_machines_count_as_out_of_memory_below_the_floor() {
        // 2 GiB: 5 % is 102 MiB, so the 256 MiB floor applies.
        let total = 2 * 1024 * 1024;
        assert_eq!(
            memory_low(&meminfo(total, 255 * 1024, 0, 0), false),
            Some(true)
        );
        assert_eq!(
            memory_low(&meminfo(total, 256 * 1024, 0, 0), false),
            Some(false)
        );
    }

    #[test]
    fn memory_low_needs_every_field_well_formed() {
        let full = meminfo(RAM, 1, SWAP, 1);
        for name in ["MemTotal:", "MemAvailable:", "SwapTotal:", "SwapFree:"] {
            let without: String = full
                .lines()
                .filter(|l| !l.starts_with(name))
                .map(|l| format!("{l}\n"))
                .collect();
            assert_eq!(memory_low(&without, false), None, "without {name}");
            let malformed = full.replace(&format!("{name} "), &format!("{name} x"));
            assert_eq!(memory_low(&malformed, false), None, "malformed {name}");
        }
        assert_eq!(memory_low(&full.replace(" kB", ""), false), None);
        assert_eq!(memory_low("", false), None);
        // A field name must match exactly: MemAvailableX is not MemAvailable.
        let other = full.replace("MemAvailable:", "MemAvailableX: 1 kB\nMemAvailable:");
        assert_eq!(memory_low(&other, false), Some(true));
        let plenty = format!("MemAvailableX: 1 kB\n{}", meminfo(RAM, RAM / 2, SWAP, 1));
        assert_eq!(memory_low(&plenty, false), Some(false));
    }
}
