//! Shared by the `budgets` benches (the engine bench includes this file by path).
//! Each metric is one JSON line `{"metric","unit","median","p95","runs"}` in the file named by
//! `BENCH_OUT` (a relative path is taken from the workspace root; default `target/bench/rust.jsonl`).
//! Writing a metric replaces any earlier line of the same name, so reruns do not pile up.
#![allow(dead_code)]

use std::path::PathBuf;
use std::time::Instant;

pub fn out_path() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    match std::env::var_os("BENCH_OUT") {
        Some(p) if !p.is_empty() => {
            let p = PathBuf::from(p);
            if p.is_absolute() { p } else { root.join(p) }
        }
        _ => root.join("target/bench/rust.jsonl"),
    }
}

/// Nearest-rank percentile of an unsorted sample.
pub fn percentile(samples: &[f64], q: f64) -> f64 {
    let mut s = samples.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let rank = ((q * s.len() as f64).ceil() as usize).clamp(1, s.len());
    s[rank - 1]
}

pub fn record(metric: &str, unit: &str, samples: &[f64]) {
    let median = percentile(samples, 0.5);
    let p95 = percentile(samples, 0.95);
    let line = serde_json::json!({
        "metric": metric, "unit": unit, "median": round3(median), "p95": round3(p95),
        "runs": samples.len(),
    });
    eprintln!("{line}");
    let path = out_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut kept: Vec<&str> = old
        .lines()
        .filter(|l| {
            serde_json::from_str::<serde_json::Value>(l)
                .ok()
                .is_none_or(|v| v["metric"] != metric)
        })
        .collect();
    let line = line.to_string();
    kept.push(&line);
    std::fs::write(&path, kept.join("\n") + "\n").unwrap();
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Runs `f` `warmups` times (discarded) then `runs` times; each call returns its own
/// elapsed milliseconds, so setup inside `f` stays out of the timing.
pub fn measure(metric: &str, warmups: usize, runs: usize, mut f: impl FnMut() -> f64) {
    for _ in 0..warmups {
        f();
    }
    let samples: Vec<f64> = (0..runs).map(|_| f()).collect();
    record(metric, "ms", &samples);
}

pub fn ms_since(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}
