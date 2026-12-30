use clap::Parser;
use logpulse::{analyze_jsonl_bytes, format_terminal_report};
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::thread;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "logpulse",
    version,
    about = "Zero-allocation multi-core JSONL access-log tail-latency (P50/P95/P99/P99.9) & anomaly analyzer"
)]
struct Cli {
    /// Path to a `.jsonl` structured log file (reads from stdin if omitted unless `--bench` is set)
    #[arg(value_name = "LOG_FILE")]
    file: Option<PathBuf>,

    /// Number of parallel worker threads (defaults to available logical CPU cores)
    #[arg(short = 'j', long, default_value_t = default_threads())]
    threads: usize,

    /// Maximum number of endpoints to display sorted by P99 latency
    #[arg(short = 'n', long, default_value_t = 10)]
    top: usize,

    /// Run built-in synthetic multi-core throughput & anomaly self-benchmark (500,000 JSONL lines)
    #[arg(long)]
    bench: bool,
}

fn default_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

fn generate_synthetic_corpus(lines: usize) -> Vec<u8> {
    let routes = [
        b"/v1/orders/checkout".as_slice(),
        b"/v1/auth/token".as_slice(),
        b"/v1/search/query".as_slice(),
        b"/v1/media/transcode".as_slice(),
    ];
    let mut buf = Vec::with_capacity(lines * 76);

    for i in 0..lines {
        let route = routes[i % routes.len()];
        // Inject a realistic 5xx incident burst around window #30 (lines 15,000..15,500)
        let in_incident = (15_000..15_500).contains(&i);
        let status: u16 = if in_incident && (i % 4 != 0) {
            503
        } else if i % 250 == 0 {
            500
        } else if i % 40 == 0 {
            429
        } else {
            200
        };

        let base_us: u64 = match i % 4 {
            0 => 1_800 + ((i as u64 * 37) % 4_500),
            1 => 420 + ((i as u64 * 19) % 900),
            2 => 2_500 + ((i as u64 * 53) % 9_000),
            _ => 18_000 + ((i as u64 * 97) % 65_000),
        };
        let latency_us = if i % 100 == 99 { base_us * 12 } else { base_us };

        buf.extend_from_slice(b"{\"route\":\"");
        buf.extend_from_slice(route);
        buf.extend_from_slice(b"\",\"status\":");
        buf.extend_from_slice(status.to_string().as_bytes());
        buf.extend_from_slice(b",\"latency_us\":");
        buf.extend_from_slice(latency_us.to_string().as_bytes());
        buf.extend_from_slice(b"}\n");
    }
    buf
}

fn main() -> io::Result<()> {
    let cli = Cli::parse();

    let raw_bytes = if cli.bench {
        generate_synthetic_corpus(500_000)
    } else if let Some(path) = cli.file {
        fs::read(path)?
    } else {
        let mut stdin_buf = Vec::new();
        io::stdin().read_to_end(&mut stdin_buf)?;
        stdin_buf
    };

    let t0 = Instant::now();
    let report = analyze_jsonl_bytes(&raw_bytes, cli.threads);
    let elapsed = t0.elapsed().as_secs_f64();

    print!("{}", format_terminal_report(&report, elapsed, cli.top));
    Ok(())
}
