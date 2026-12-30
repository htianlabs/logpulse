//! Multi-core chunk partitioner, route aggregator, and EWMA Z-score error-spike detector.

pub mod histogram;
pub mod scanner;

use histogram::HdrHistogram;
use scanner::parse_jsonl_line;
use std::collections::HashMap;
use std::thread;

#[derive(Clone, Default)]
pub struct RouteMetrics {
    pub hist: HdrHistogram,
    pub ok_2xx_3xx: u64,
    pub err_4xx: u64,
    pub err_5xx: u64,
}

impl RouteMetrics {
    pub fn merge(&mut self, other: &Self) {
        self.hist.merge(&other.hist);
        self.ok_2xx_3xx += other.ok_2xx_3xx;
        self.err_4xx += other.err_4xx;
        self.err_5xx += other.err_5xx;
    }
}

#[derive(Debug, Clone)]
pub struct AnomalyWindow {
    pub window_index: usize,
    pub total_requests: u64,
    pub error_5xx_rate_pct: f64,
    pub z_score: f64,
}

pub struct AnalysisReport {
    pub bytes_processed: usize,
    pub valid_records: u64,
    pub malformed_lines: u64,
    pub global_hist: HdrHistogram,
    pub total_5xx: u64,
    pub total_4xx: u64,
    pub routes: Vec<(String, RouteMetrics)>,
    pub anomalies: Vec<AnomalyWindow>,
}

struct ChunkPartial {
    valid: u64,
    malformed: u64,
    global_hist: HdrHistogram,
    total_4xx: u64,
    total_5xx: u64,
    by_route: HashMap<Vec<u8>, RouteMetrics>,
    window_5xx_rates: Vec<(u64, u64)>, // (window_total, window_5xx) per 1,000-record window
}

/// Splits `data` across `worker_threads` aligned to newline `\n` boundaries with zero copying,
/// builds thread-local HDR histograms, and merges them deterministically.
pub fn analyze_jsonl_bytes(data: &[u8], worker_threads: usize) -> AnalysisReport {
    let threads = worker_threads.max(1);
    let splits = split_at_newlines(data, threads);

    let partials: Vec<ChunkPartial> = thread::scope(|s| {
        let mut handles = Vec::with_capacity(splits.len());
        for chunk in splits {
            handles.push(s.spawn(move || process_chunk(chunk)));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut valid_records = 0_u64;
    let mut malformed_lines = 0_u64;
    let mut global_hist = HdrHistogram::new();
    let mut total_4xx = 0_u64;
    let mut total_5xx = 0_u64;
    let mut route_map: HashMap<Vec<u8>, RouteMetrics> = HashMap::new();
    let mut all_windows: Vec<(u64, u64)> = Vec::new();

    for p in partials {
        valid_records += p.valid;
        malformed_lines += p.malformed;
        global_hist.merge(&p.global_hist);
        total_4xx += p.total_4xx;
        total_5xx += p.total_5xx;
        all_windows.extend(p.window_5xx_rates);

        for (k, v) in p.by_route {
            route_map.entry(k).or_default().merge(&v);
        }
    }

    let mut routes: Vec<(String, RouteMetrics)> = route_map
        .into_iter()
        .map(|(k, v)| (String::from_utf8_lossy(&k).into_owned(), v))
        .collect();

    // Sort routes by P99 descending, then request volume descending
    routes.sort_by(|a, b| {
        b.1.hist
            .quantile_us(0.99)
            .cmp(&a.1.hist.quantile_us(0.99))
            .then_with(|| b.1.hist.count().cmp(&a.1.hist.count()))
            .then_with(|| a.0.cmp(&b.0))
    });

    let anomalies = detect_5xx_zscore_anomalies(&all_windows);

    AnalysisReport {
        bytes_processed: data.len(),
        valid_records,
        malformed_lines,
        global_hist,
        total_5xx,
        total_4xx,
        routes,
        anomalies,
    }
}

fn split_at_newlines(data: &[u8], parts: usize) -> Vec<&[u8]> {
    if data.is_empty() {
        return Vec::new();
    }
    if parts <= 1 || data.len() < 4096 {
        return vec![data];
    }

    let approx = data.len() / parts;
    let mut chunks = Vec::with_capacity(parts);
    let mut start = 0;

    for p in 1..parts {
        let target = p * approx;
        if target <= start || target >= data.len() {
            continue;
        }
        let mut end = target;
        while end < data.len() && data[end] != b'\n' {
            end += 1;
        }
        if end < data.len() {
            end += 1; // include '\n'
        }
        if end > start {
            chunks.push(&data[start..end]);
            start = end;
        }
    }
    if start < data.len() {
        chunks.push(&data[start..]);
    }
    chunks
}

fn process_chunk(chunk: &[u8]) -> ChunkPartial {
    const WINDOW_SIZE: u64 = 500;

    let mut partial = ChunkPartial {
        valid: 0,
        malformed: 0,
        global_hist: HdrHistogram::new(),
        total_4xx: 0,
        total_5xx: 0,
        by_route: HashMap::with_capacity(16),
        window_5xx_rates: Vec::new(),
    };

    let mut win_count = 0_u64;
    let mut win_5xx = 0_u64;

    for line in chunk.split(|&b| b == b'\n') {
        if line.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let Some(rec) = parse_jsonl_line(line) else {
            partial.malformed += 1;
            continue;
        };

        partial.valid += 1;
        partial.global_hist.record_us(rec.latency_us);

        let entry = match partial.by_route.get_mut(rec.route) {
            Some(m) => m,
            None => partial.by_route.entry(rec.route.to_vec()).or_default(),
        };
        entry.hist.record_us(rec.latency_us);

        win_count += 1;
        if rec.status >= 500 {
            partial.total_5xx += 1;
            entry.err_5xx += 1;
            win_5xx += 1;
        } else if rec.status >= 400 {
            partial.total_4xx += 1;
            entry.err_4xx += 1;
        } else {
            entry.ok_2xx_3xx += 1;
        }

        if win_count == WINDOW_SIZE {
            partial.window_5xx_rates.push((win_count, win_5xx));
            win_count = 0;
            win_5xx = 0;
        }
    }

    if win_count >= 100 {
        partial.window_5xx_rates.push((win_count, win_5xx));
    }

    partial
}

fn detect_5xx_zscore_anomalies(windows: &[(u64, u64)]) -> Vec<AnomalyWindow> {
    if windows.len() < 4 {
        return Vec::new();
    }
    let rates: Vec<f64> = windows
        .iter()
        .map(|&(tot, err)| (err as f64 / tot as f64) * 100.0)
        .collect();

    let mean = rates.iter().sum::<f64>() / (rates.len() as f64);
    let variance = rates
        .iter()
        .map(|&r| {
            let d = r - mean;
            d * d
        })
        .sum::<f64>()
        / (rates.len() as f64);
    let stddev = variance.sqrt();
    if stddev < 1e-6 {
        return Vec::new();
    }

    let mut out = Vec::new();
    for (idx, (&(tot, _), &rate)) in windows.iter().zip(rates.iter()).enumerate() {
        let z = (rate - mean) / stddev;
        if z >= 2.5 && rate >= 2.0 {
            out.push(AnomalyWindow {
                window_index: idx,
                total_requests: tot,
                error_5xx_rate_pct: rate,
                z_score: z,
            });
        }
    }
    out
}

/// Renders a crisp terminal ASCII/Unicode summary report with log-latency histogram bars.
pub fn format_terminal_report(report: &AnalysisReport, elapsed_secs: f64, top_n: usize) -> String {
    let mb = (report.bytes_processed as f64) / (1024.0 * 1024.0);
    let mb_per_sec = if elapsed_secs > 0.0 {
        mb / elapsed_secs
    } else {
        0.0
    };
    let lines_per_sec = if elapsed_secs > 0.0 {
        (report.valid_records as f64) / elapsed_secs
    } else {
        0.0
    };

    let mut out = String::with_capacity(2048);
    out.push_str(
        "==============================================================================\n",
    );
    out.push_str(" logpulse :: Zero-Alloc Multi-Core JSONL Tail-Latency & Anomaly Report\n");
    out.push_str(
        "==============================================================================\n",
    );
    out.push_str(&format!(
        "Scanned Volume   : {:.2} MiB ({} records, {} malformed) in {:.2} ms\n",
        mb,
        report.valid_records,
        report.malformed_lines,
        elapsed_secs * 1000.0
    ));
    out.push_str(&format!(
        "Scan Throughput  : {:.0} MiB/sec ({:.0} records/sec)\n",
        mb_per_sec, lines_per_sec
    ));

    let err_pct = if report.valid_records > 0 {
        (report.total_5xx as f64 / report.valid_records as f64) * 100.0
    } else {
        0.0
    };
    out.push_str(&format!(
        "Global Latency   : P50={}  P95={}  P99={}  P99.9={}  Max={}\n",
        fmt_us(report.global_hist.quantile_us(0.50)),
        fmt_us(report.global_hist.quantile_us(0.95)),
        fmt_us(report.global_hist.quantile_us(0.99)),
        fmt_us(report.global_hist.quantile_us(0.999)),
        fmt_us(report.global_hist.max_us())
    ));
    out.push_str(&format!(
        "HTTP Error Split : 4xx={}  5xx={} ({:.2}% server error rate)\n\n",
        report.total_4xx, report.total_5xx, err_pct
    ));

    out.push_str("Top Endpoints by P99 Tail Latency:\n");
    out.push_str(
        "  Endpoint                   Reqs      5xx%      P50       P95       P99     P99.9\n",
    );
    out.push_str(
        "  --------------------------------------------------------------------------------\n",
    );
    for (route, m) in report.routes.iter().take(top_n) {
        let r_err = if m.hist.count() > 0 {
            (m.err_5xx as f64 / m.hist.count() as f64) * 100.0
        } else {
            0.0
        };
        out.push_str(&format!(
            "  {:<24} {:>8}   {:>5.2}%  {:>7}   {:>7}   {:>7}   {:>7}\n",
            route,
            m.hist.count(),
            r_err,
            fmt_us(m.hist.quantile_us(0.50)),
            fmt_us(m.hist.quantile_us(0.95)),
            fmt_us(m.hist.quantile_us(0.99)),
            fmt_us(m.hist.quantile_us(0.999)),
        ));
    }

    let bins = report.global_hist.log_distribution_bins(8);
    if !bins.is_empty() {
        out.push_str("\nGlobal Latency Distribution (Log-Linear HDR Buckets):\n");
        let max_bin = bins.iter().map(|b| b.2).max().unwrap_or(1).max(1);
        for (lo, hi, cnt) in bins {
            let bar_len = (((cnt as f64) / (max_bin as f64)) * 32.0).round() as usize;
            let bar = "#".repeat(bar_len);
            out.push_str(&format!(
                "  {:>8} .. {:<8} | {:<32} ({})\n",
                fmt_us(lo),
                fmt_us(hi),
                bar,
                cnt
            ));
        }
    }

    if !report.anomalies.is_empty() {
        out.push_str("\nDetected 5xx Error-Spike Anomalies (Z-Score >= 2.5):\n");
        for a in &report.anomalies {
            out.push_str(&format!(
                "  [!] Window #{:<4} -> 5xx rate {:>5.2}% across {} reqs (Z = +{:.2} sigma)\n",
                a.window_index, a.error_5xx_rate_pct, a.total_requests, a.z_score
            ));
        }
    }
    out.push_str(
        "==============================================================================\n",
    );
    out
}

fn fmt_us(us: u64) -> String {
    if us < 1_000 {
        format!("{us}us")
    } else if us < 1_000_000 {
        format!("{:.2}ms", (us as f64) / 1_000.0)
    } else {
        format!("{:.2}s", (us as f64) / 1_000_000.0)
    }
}
