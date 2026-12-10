use super::super::diff::DiffFile;
use super::parse_git_diff;
use std::fmt::Write;
use std::hint::black_box;
use std::time::{Duration, Instant};

fn fixture(files: usize, hunks: usize, lines: usize, content: &str) -> String {
    let mut diff = String::new();
    for file in 0..files {
        writeln!(diff, "diff --git a/src/file{file}.rs b/src/file{file}.rs").unwrap();
        writeln!(diff, "--- a/src/file{file}.rs\n+++ b/src/file{file}.rs").unwrap();
        for hunk in 0..hunks {
            let start = 1 + hunk * (lines + 10);
            writeln!(diff, "@@ -{start},{lines} +{start},{lines} @@").unwrap();
            for _ in 0..lines {
                writeln!(diff, "-{content}").unwrap();
                writeln!(diff, "+{content} changed").unwrap();
            }
        }
    }
    diff
}

fn measure<T>(name: &str, bytes: usize, mut parse: impl FnMut() -> T) {
    for _ in 0..3 {
        black_box(parse());
    }
    let mut samples = Vec::with_capacity(9);
    for _ in 0..9 {
        let started = Instant::now();
        let mut iterations = 0;
        while started.elapsed() < Duration::from_millis(100) {
            black_box(parse());
            iterations += 1;
        }
        samples.push(started.elapsed().as_secs_f64() / iterations as f64);
    }
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    println!(
        "{name:24} {bytes:9} bytes  {:9.3} ms  {:8.1} MiB/s",
        median * 1000.0,
        bytes as f64 / (1024.0 * 1024.0) / median
    );
}

#[test]
#[ignore = "manual timing: cargo test --release benchmark_diff_parsing -- --ignored --nocapture"]
fn benchmark_diff_parsing() {
    let cases = [
        ("small", fixture(1, 2, 10, "    let value = item();")),
        ("many_files", fixture(1000, 1, 8, "    let value = item();")),
        ("many_hunks", fixture(1, 5000, 2, "    let value = item();")),
        ("large", fixture(1, 1, 200_000, "    let value = item();")),
        ("tabs", fixture(1, 1, 100_000, "\tlet\tvalue = item();")),
        ("long_lines", fixture(1, 1, 200, &"日本語abc".repeat(2048))),
    ];
    for (name, input) in &cases {
        measure(name, input.len(), || parse_git_diff(black_box(input)));
        let patch = &input[input.find("@@").unwrap()..];
        if *name != "many_files" {
            measure(&format!("patch/{name}"), patch.len(), || {
                DiffFile::from_patch("src/file.rs", black_box(patch), "modified")
            });
        }
    }
    if let Some(path) = std::env::var_os("RUI_DIFF_BENCH_INPUT") {
        let input = std::fs::read_to_string(path).unwrap();
        measure("file", input.len(), || parse_git_diff(black_box(&input)));
    }
}
