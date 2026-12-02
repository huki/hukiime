//! Quick latency/throughput baseline for the engine hot path.
//! Run: cargo run --release -p ime-core --example bench

use ime_core::ImeEngine;
use std::time::Instant;

fn main() {
    let cin = include_str!("../tests/data/dayi3.cin");
    let toml = include_str!("../../sidecar/tests/data/dayi3.toml");

    // ── Parse + trie build (daemon startup / hot reload cost) ──
    let mut best_parse = f64::MAX;
    let mut table = cin_parser::CinTable::default();
    for _ in 0..10 {
        let t = Instant::now();
        table = cin_parser::parse(cin).unwrap();
        best_parse = best_parse.min(t.elapsed().as_secs_f64());
    }
    println!("cin parse+build      : {:.2} ms (best of 10)", best_parse * 1e3);

    let config = sidecar::parse(toml).unwrap();
    let entries = {
        let mut n = 0usize;
        fn walk(node: &cin_parser::TrieNode, n: &mut usize) {
            *n += node.candidates.len();
            for c in node.children.values() {
                walk(c, n);
            }
        }
        walk(&table.trie, &mut n);
        n
    };
    println!("table entries        : {}", entries);

    // ── process_key latency (the per-keystroke hot path) ──
    let mut e = ime_core::TableEngine::new(table.clone(), config.clone());
    let seq: Vec<char> = "=\"'=-abcu3po,.//;:a;=a`1234567890".chars().collect();
    let iters = 200_000;
    let t = Instant::now();
    for _ in 0..iters {
        for &k in &seq {
            e.process_key(k);
            e.reset();
        }
    }
    let keys = iters * seq.len();
    let per_key = t.elapsed().as_nanos() as f64 / keys as f64;
    println!("process_key          : {:.0} ns/key  ({} keys)", per_key, keys);

    // ── preedit/candidates clone cost (output path) ──
    let t = Instant::now();
    for _ in 0..iters {
        let _ = e.preedit();
        let _ = e.candidates().to_vec();
    }
    println!("preedit+clone        : {:.0} ns/call", t.elapsed().as_nanos() as f64 / iters as f64);

    // ── clone_box (per-connection cost, B20) ──
    let t = Instant::now();
    for _ in 0..2000 {
        let _ = ime_core::ImeEngine::clone_box(&e);
    }
    println!("clone_box            : {:.1} us/connect", t.elapsed().as_micros() as f64 / 2000.0);
}
