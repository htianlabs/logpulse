use logpulse::analyze_jsonl_bytes;
use logpulse::histogram::HdrHistogram;
use logpulse::scanner::parse_jsonl_line;

#[test]
fn zero_alloc_scanner_handles_us_and_ms_and_malformed_lines() {
    let r1 = parse_jsonl_line(br#"{"route":"/v1/users","status":200,"latency_us":850}"#).unwrap();
    assert_eq!(r1.route, b"/v1/users");
    assert_eq!(r1.status, 200);
    assert_eq!(r1.latency_us, 850);

    let r2 = parse_jsonl_line(br#"  {"path": "/v1/upload", "code": 502, "duration_ms": 12.5} "#)
        .unwrap();
    assert_eq!(r2.route, b"/v1/upload");
    assert_eq!(r2.status, 502);
    assert_eq!(r2.latency_us, 12_500);

    assert!(parse_jsonl_line(br#"not-json-at-all"#).is_none());
}

#[test]
fn hdr_histogram_quantiles_and_multithreaded_merge_accuracy() {
    let mut h1 = HdrHistogram::new();
    let mut h2 = HdrHistogram::new();
    for v in 1..=5_000_u64 {
        h1.record_us(v);
    }
    for v in 5_001..=10_000_u64 {
        h2.record_us(v);
    }
    h1.merge(&h2);

    assert_eq!(h1.count(), 10_000);
    assert_eq!(h1.min_us(), 1);
    assert_eq!(h1.max_us(), 10_000);

    let p50 = h1.quantile_us(0.50);
    let p99 = h1.quantile_us(0.99);
    assert!(
        (4_850..=5_150).contains(&p50),
        "p50={p50} out of <3% HDR tolerance"
    );
    assert!(
        (9_600..=10_000).contains(&p99),
        "p99={p99} out of <4% HDR tolerance"
    );
}

#[test]
fn parallel_chunk_partitioner_matches_single_thread_and_detects_5xx_spike() {
    let mut data = Vec::new();
    for i in 0..4_000_usize {
        let status = if (1_500..2_000).contains(&i) {
            503
        } else {
            200
        };
        let line = format!(
            "{{\"route\":\"/api/v1/item\",\"status\":{status},\"latency_us\":{}}}\n",
            1000 + (i % 500)
        );
        data.extend_from_slice(line.as_bytes());
    }
    data.extend_from_slice(b"corrupted_line_without_braces\n");

    let single = analyze_jsonl_bytes(&data, 1);
    let multi = analyze_jsonl_bytes(&data, 4);

    assert_eq!(single.valid_records, 4_000);
    assert_eq!(multi.valid_records, 4_000);
    assert_eq!(single.malformed_lines, 1);
    assert_eq!(multi.malformed_lines, 1);
    assert_eq!(single.total_5xx, 500);
    assert_eq!(multi.total_5xx, 500);
    assert_eq!(
        single.global_hist.quantile_us(0.99),
        multi.global_hist.quantile_us(0.99)
    );
    assert!(
        !multi.anomalies.is_empty(),
        "5xx burst window must trigger Z-score anomaly"
    );
}
