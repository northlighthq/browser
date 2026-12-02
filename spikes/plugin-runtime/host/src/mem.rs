//! The process's own memory, from `/proc/self/smaps_rollup` (kB values turned to bytes).
//! `governed` is the project's figure: `Pss_Anon + Pss_Shmem` (CLAUDE.md, Measurements).

use serde::Serialize;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::sync::OnceLock;

/// `/proc/self/smaps_rollup` and `/proc/self/status`, opened before the sandbox: once it
/// is in place nothing can be opened, and a non-dumpable process's `/proc/self` files
/// belong to root. Re-read with `pread` (an entry the benchmark adds to the filter).
static FILES: OnceLock<(File, File)> = OnceLock::new();

pub fn prepare() -> Result<(), String> {
    let open = |p: &str| File::open(p).map_err(|e| format!("cannot open {p}: {e}"));
    let _ = FILES.set((open("/proc/self/smaps_rollup")?, open("/proc/self/status")?));
    Ok(())
}

/// Descriptors the sandbox must keep open for `read`.
pub fn fds() -> Vec<i32> {
    FILES
        .get()
        .map(|(a, b)| vec![a.as_raw_fd(), b.as_raw_fd()])
        .unwrap_or_default()
}

fn read_all(f: &File) -> Result<String, String> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = f
            .read_at(&mut buf, out.len() as u64)
            .map_err(|e| format!("cannot read /proc: {e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    String::from_utf8(out).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Mem {
    pub rss: u64,
    pub pss: u64,
    pub pss_anon: u64,
    pub pss_file: u64,
    pub pss_shmem: u64,
    pub swap_pss: u64,
    pub governed: u64,
    pub vm_size: u64,
}

pub fn read() -> Result<Mem, String> {
    let (rollup, status) = FILES.get().ok_or("mem::prepare was not called")?;
    let text = read_all(rollup)?;
    let mut m = Mem::default();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(key), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(kb) = value.parse::<u64>() else {
            continue;
        };
        let bytes = kb * 1024;
        match key {
            "Rss:" => m.rss = bytes,
            "Pss:" => m.pss = bytes,
            "Pss_Anon:" => m.pss_anon = bytes,
            "Pss_File:" => m.pss_file = bytes,
            "Pss_Shmem:" => m.pss_shmem = bytes,
            "SwapPss:" => m.swap_pss = bytes,
            _ => {}
        }
    }
    m.governed = m.pss_anon + m.pss_shmem;
    let status = read_all(status)?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmSize:") {
            m.vm_size = rest
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse::<u64>()
                .unwrap_or(0)
                * 1024;
        }
    }
    Ok(m)
}
