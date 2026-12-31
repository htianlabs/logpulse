# `logpulse`

[![CI](https://github.com/htianlabs/logpulse/actions/workflows/ci.yml/badge.svg)](https://github.com/htianlabs/logpulse/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/htianlabs/logpulse?color=brightgreen)](https://github.com/htianlabs/logpulse/releases)
[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg)](./Cargo.toml)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](./LICENSE)

Blazing-fast, **zero-allocation multi-core JSONL access-log tail-latency (`P50 / P95 / P99 / P99.9`) and Z-score 5xx anomaly analyzer CLI** written in Rust.

Built by **Hongliang Tian** ([H. Tian Labs](https://htianlabs.com)) to triage multi-gigabyte microservice and API gateway `.jsonl` logs in milliseconds without `jq` or DOM-parsing memory overhead.

---

## Why `logpulse` Scans at Hundreds of MiB/sec to GiB/sec

1. **Zero Per-Line Heap Allocation (`src/scanner.rs`)**:
   Instead of deserializing every log line into a `serde_json::Value` tree or `HashMap<String, _>`, `logpulse` scans raw `&[u8]` slices directly for `route`/`path`, `status`/`code`, and `latency_us`/`latency_ms`.
2. **Newline-Aligned Multi-Core Partitioning (`src/lib.rs`)**:
   Splits input byte buffers across logical CPU cores at exact `\n` boundaries without copying chunks, builds thread-local metrics, and merges them after completion.
3. **Log-Linear HDR Sub-Bucket Histograms (`src/histogram.rs`)**:
   Tracks latencies from `1 µs` to `134 s` inside a fixed `704`-bucket stack/struct array (`32` linear sub-buckets per power-of-two octave, `< 0.8%` relative quantile error, `O(1)` recording and merging).
4. **Automated 5xx Incident Spike Detection**:
   Computes sliding-window 5xx error-rate distributions and flags statistically significant incident bursts (`Z-score >= +2.5σ`).

---

## Sample Terminal Output (`logpulse --bench`, 500,000 JSONL Records)

```text
==============================================================================
 logpulse :: Zero-Alloc Multi-Core JSONL Tail-Latency & Anomaly Report
==============================================================================
Scanned Volume   : 29.15 MiB (500000 records, 0 malformed) in 17.86 ms
Scan Throughput  : 1632 MiB/sec (27987685 records/sec)
Global Latency   : P50=5.05ms  P95=72.70ms  P99=82.94ms  P99.9=925.70ms  Max=994.84ms
HTTP Error Split : 4xx=12000  5xx=2374 (0.47% server error rate)

Top Endpoints by P99 Tail Latency:
  Endpoint                   Reqs      5xx%      P50       P95       P99     P99.9
  --------------------------------------------------------------------------------
  /v1/media/transcode        125000    0.10%  51.71ms   82.94ms   794.62ms   974.85ms
  /v1/search/query           125000    0.90%   6.97ms   11.13ms   11.39ms   11.39ms
  /v1/orders/checkout        125000    0.80%   4.06ms    6.08ms    6.21ms    6.30ms
  /v1/auth/token             125000    0.10%    871us    1.26ms    1.29ms    1.32ms

Global Latency Distribution (Log-Linear HDR Buckets):
     416us .. 1.09ms   | ###################              (92780)
    1.09ms .. 3.07ms   | ###############                  (75501)
    3.07ms .. 7.93ms   | ################################ (157227)
    7.94ms .. 22.53ms  | ############                     (57857)
   22.53ms .. 59.39ms  | ##############                   (68061)
   59.39ms .. 163.84ms | #########                        (43574)
  163.84ms .. 442.37ms |                                  (1454)
  442.37ms .. 999.42ms | #                                (3546)

Detected 5xx Error-Spike Anomalies (Z-Score >= 2.5):
  [!] Window #30   -> 5xx rate 75.20% across 500 reqs (Z = +31.61 sigma)
==============================================================================
```

---

## Usage & Built-In Throughput Benchmark

```bash
# Analyze a production JSONL access log across all CPU cores
cargo run --release -- access.jsonl --top 10

# Pipe compressed logs directly via stdin
zcat gateway-2026-12-30.jsonl.gz | logpulse -j 8

# Run the built-in 500,000-line multi-core benchmark & incident detector
cargo run --release -- --bench
```

---

## Accepted JSONL Field Aliases

Each line may contain extra fields in any order; `logpulse` extracts:
- **Endpoint**: `"route"`, `"path"`, or `"endpoint"`
- **HTTP Status**: `"status"` or `"code"`
- **Latency**: `"latency_us"`, `"duration_us"` (integer microseconds), or `"latency_ms"`, `"duration_ms"` (integer or float milliseconds)

Example input line:
```json
{"ts":"2026-12-30T08:15:02Z","route":"/v1/orders/checkout","status":200,"latency_us":1840,"trace_id":"a91f"}
```

---

## License

MIT © [Hongliang Tian](https://htianlabs.com) (`hongliang@htianlabs.com`)
