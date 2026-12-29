use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use voxflow_types::{VoxError, VoxResult};

/// Summary latency distribution in milliseconds computed from nanosecond measurements.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LatencyStats {
    pub run_count: usize,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    pub mean_ms: f64,
}

impl LatencyStats {
    /// Computes [`LatencyStats`] from raw nanosecond samples.
    pub fn from_nanos(samples_ns: &[u128]) -> Self {
        if samples_ns.is_empty() {
            return Self {
                run_count: 0,
                median_ms: 0.0,
                p95_ms: 0.0,
                min_ms: 0.0,
                max_ms: 0.0,
                mean_ms: 0.0,
            };
        }
        let mut sorted = samples_ns.to_vec();
        sorted.sort_unstable();
        let n = sorted.len();
        let median_ns = if n % 2 == 1 {
            sorted[n / 2] as f64
        } else {
            ((sorted[(n / 2) - 1] + sorted[n / 2]) as f64) * 0.5
        };
        let p95_idx = ((n * 95).saturating_sub(1) / 100).min(n - 1);
        let sum_ns: u128 = sorted.iter().copied().sum();

        Self {
            run_count: n,
            median_ms: median_ns / 1_000_000.0,
            p95_ms: (sorted[p95_idx] as f64) / 1_000_000.0,
            min_ms: (sorted[0] as f64) / 1_000_000.0,
            max_ms: (sorted[n - 1] as f64) / 1_000_000.0,
            mean_ms: (sum_ns as f64) / (n as f64) / 1_000_000.0,
        }
    }

    /// Computes [`LatencyStats`] from [`Duration`] samples.
    pub fn from_durations(durations: &[Duration]) -> Self {
        let nanos: Vec<u128> = durations.iter().map(Duration::as_nanos).collect();
        Self::from_nanos(&nanos)
    }
}

/// Process resident memory and context-switch snapshot read from `/proc/self/status`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcessMemorySnapshot {
    pub vm_rss_kb: u64,
    pub vm_hwm_kb: u64,
    pub vm_size_kb: u64,
    pub vm_rss_mib: f64,
    pub vm_hwm_mib: f64,
    pub voluntary_ctxt_switches: u64,
    pub nonvoluntary_ctxt_switches: u64,
}

impl ProcessMemorySnapshot {
    /// Reads `/proc/self/status` on Linux, returning zeroed fields on non-procfs hosts.
    pub fn capture() -> Self {
        let Ok(status) = fs::read_to_string("/proc/self/status") else {
            return Self::default();
        };
        let mut snap = Self::default();
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                snap.vm_rss_kb = parse_kb_field(rest);
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                snap.vm_hwm_kb = parse_kb_field(rest);
            } else if let Some(rest) = line.strip_prefix("VmSize:") {
                snap.vm_size_kb = parse_kb_field(rest);
            } else if let Some(rest) = line.strip_prefix("voluntary_ctxt_switches:") {
                snap.voluntary_ctxt_switches = rest.trim().parse().unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("nonvoluntary_ctxt_switches:") {
                snap.nonvoluntary_ctxt_switches = rest.trim().parse().unwrap_or(0);
            }
        }
        snap.vm_rss_mib = (snap.vm_rss_kb as f64) / 1_024.0;
        snap.vm_hwm_mib = (snap.vm_hwm_kb as f64) / 1_024.0;
        snap
    }
}

fn parse_kb_field(raw: &str) -> u64 {
    raw.split_whitespace()
        .next()
        .and_then(|tok| tok.parse::<u64>().ok())
        .unwrap_or(0)
}

/// Process CPU user + kernel tick snapshot read from `/proc/self/stat` (`USER_HZ = 100` on Linux).
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuTickSnapshot {
    pub utime_ticks: u64,
    pub stime_ticks: u64,
}

impl CpuTickSnapshot {
    /// Captures current process `utime` and `stime` ticks from `/proc/self/stat`.
    pub fn capture() -> Self {
        let Ok(stat) = fs::read_to_string("/proc/self/stat") else {
            return Self::default();
        };
        let Some(rparen) = stat.rfind(')') else {
            return Self::default();
        };
        let after = stat[rparen + 1..].split_whitespace().collect::<Vec<_>>();
        if after.len() <= 12 {
            return Self::default();
        }
        let utime_ticks = after[11].parse::<u64>().unwrap_or(0);
        let stime_ticks = after[12].parse::<u64>().unwrap_or(0);
        Self {
            utime_ticks,
            stime_ticks,
        }
    }

    /// Computes total CPU time in milliseconds elapsed since `earlier` assuming `USER_HZ = 100`.
    pub fn cpu_ms_since(self, earlier: Self) -> f64 {
        let du = self.utime_ticks.saturating_sub(earlier.utime_ticks);
        let ds = self.stime_ticks.saturating_sub(earlier.stime_ticks);
        ((du + ds) as f64) * 10.0
    }
}

/// Host cache hierarchy and base frequency metadata read from Linux `sysfs` and `/proc/cpuinfo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMicroarchAudit {
    pub cpu_mhz: f64,
    pub l1d_cache: String,
    pub l2_cache: String,
    pub l3_cache: String,
    pub l3_cache_kib: u64,
    pub perf_event_paranoid: Option<i32>,
}

impl HostMicroarchAudit {
    /// Audits Linux `sysfs` CPU cache descriptors, `/proc/cpuinfo` frequency, and `perf_event_paranoid`.
    pub fn probe() -> Self {
        let l1d_cache = read_trimmed("/sys/devices/system/cpu/cpu0/cache/index0/size")
            .unwrap_or_else(|| "unknown".to_owned());
        let l2_cache = read_trimmed("/sys/devices/system/cpu/cpu0/cache/index2/size")
            .unwrap_or_else(|| "unknown".to_owned());
        let l3_cache = read_trimmed("/sys/devices/system/cpu/cpu0/cache/index3/size")
            .unwrap_or_else(|| "unknown".to_owned());
        let l3_cache_kib = parse_cache_kib(&l3_cache);

        let max_freq_mhz = read_trimmed("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            .and_then(|s| s.parse::<f64>().ok())
            .map(|khz| khz / 1_000.0)
            .filter(|&mhz| mhz >= 500.0);

        let proc_cpu_mhz = fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|info| {
                info.lines()
                    .filter_map(|line| {
                        let rest = line.strip_prefix("cpu MHz")?;
                        let after_colon = rest.split(':').nth(1)?;
                        after_colon.trim().parse::<f64>().ok()
                    })
                    .reduce(f64::max)
            });

        let cpu_mhz = match (max_freq_mhz, proc_cpu_mhz) {
            (Some(max_m), Some(cur_m)) => max_m.max(cur_m),
            (Some(max_m), None) => max_m,
            (None, Some(cur_m)) => cur_m,
            (None, None) => 2_100.0,
        };

        let perf_event_paranoid = read_trimmed("/proc/sys/kernel/perf_event_paranoid")
            .and_then(|s| s.parse::<i32>().ok());

        Self {
            cpu_mhz,
            l1d_cache,
            l2_cache,
            l3_cache,
            l3_cache_kib,
            perf_event_paranoid,
        }
    }
}

fn read_trimmed(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn parse_cache_kib(raw: &str) -> u64 {
    let s = raw.trim();
    if let Some(num) = s.strip_suffix('K') {
        num.parse::<u64>().unwrap_or(0)
    } else if let Some(num) = s.strip_suffix('M') {
        num.parse::<u64>().unwrap_or(0) * 1_024
    } else {
        s.parse::<u64>().unwrap_or(0)
    }
}

/// Gate-3 physical-limit sanity check comparing measured latency against Xeon L3/DRAM and VNNI ceilings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicalLimitAudit {
    pub active_weight_bytes: u64,
    pub estimated_int8_ops: u64,
    pub theoretical_l3_bw_gbps: f64,
    pub theoretical_vnni_tops: f64,
    pub memory_bw_floor_ms: f64,
    pub compute_floor_ms: f64,
    pub achieved_weight_bw_gbps: f64,
    pub within_physical_limits: bool,
}

impl PhysicalLimitAudit {
    /// Evaluates physical lower bounds for `active_weight_bytes` and `estimated_int8_ops` against `measured_ms`.
    pub fn evaluate(
        active_weight_bytes: u64,
        estimated_int8_ops: u64,
        measured_ms: f64,
        physical_cores: u32,
        cpu_mhz: f64,
        has_wide_vnni: bool,
    ) -> Self {
        let cores = f64::from(physical_cores.max(1));
        let ghz = (cpu_mhz / 1_000.0).max(0.5);
        let ops_per_cycle_per_core = if has_wide_vnni { 256.0 } else { 128.0 };
        let theoretical_vnni_tops = (cores * ghz * ops_per_cycle_per_core) / 1_000.0;
        let theoretical_l3_bw_gbps = cores * 45.0;

        let memory_bw_floor_ms =
            ((active_weight_bytes as f64) / (theoretical_l3_bw_gbps * 1.0e9)) * 1_000.0;
        let compute_floor_ms =
            ((estimated_int8_ops as f64) / (theoretical_vnni_tops * 1.0e12)) * 1_000.0;
        let achieved_weight_bw_gbps = if measured_ms > 0.0 {
            (active_weight_bytes as f64) / (measured_ms / 1_000.0) / 1.0e9
        } else {
            0.0
        };
        let lower_bound_ms = memory_bw_floor_ms.max(compute_floor_ms);
        let within_physical_limits = measured_ms >= lower_bound_ms;

        Self {
            active_weight_bytes,
            estimated_int8_ops,
            theoretical_l3_bw_gbps,
            theoretical_vnni_tops,
            memory_bw_floor_ms,
            compute_floor_ms,
            achieved_weight_bw_gbps,
            within_physical_limits,
        }
    }
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Incremental pure-Rust FIPS 180-4 SHA-256 hasher for Gate-7 output consumption proof.
#[derive(Debug, Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    /// Creates a new FIPS 180-4 SHA-256 state.
    pub const fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    /// Feeds `data` into the SHA-256 state.
    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                compress_block(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            compress_block(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    /// Finalizes the digest and returns `(total_bytes, hex_digest)`.
    pub fn finalize_hex(mut self) -> (u64, String) {
        let total = self.total_bytes;
        let bit_len = total.wrapping_mul(8);

        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            compress_block(&mut self.state, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        compress_block(&mut self.state, &block);

        let mut hex = String::with_capacity(64);
        for word in self.state {
            for byte in word.to_be_bytes() {
                use core::fmt::Write;
                let _ = write!(&mut hex, "{byte:02x}");
            }
        }
        (total, hex)
    }
}

fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let j = i * 4;
        w[i] = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Computes the 64-character lowercase hexadecimal SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize_hex().1
}

/// Streams a file through [`Sha256Hasher`] returning `(size_bytes, sha256_hex)`.
pub fn sha256_file(path: &Path) -> VoxResult<(u64, String)> {
    let mut file = File::open(path).map_err(|err| VoxError::ModelLoad {
        model_id: path.display().to_string(),
        detail: format!("failed opening file for SHA-256 audit: {err}"),
    })?;
    let mut hasher = Sha256Hasher::new();
    let mut chunk = [0u8; 65_536];
    loop {
        let n = file.read(&mut chunk).map_err(|err| VoxError::ModelLoad {
            model_id: path.display().to_string(),
            detail: format!("failed reading file for SHA-256 audit: {err}"),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
    }
    Ok(hasher.finalize_hex())
}
