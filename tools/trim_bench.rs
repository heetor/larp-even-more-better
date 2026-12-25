//! CPU-only eviction selector benchmark. Build with
//! `rustc --edition=2024 -O tools/trim_bench.rs` at each revision.
//! Compare runs on the same host, alternating the two binaries.
#![allow(dead_code)]

use std::{hint::black_box, time::Instant};

// Only referenced by the budget helper. The benchmark calls choose directly.
const MARGIN_LEAST: u64 = 256 << 20;
#[path = "../crates/larp-gpu/src/cardmem/trim"]
mod trim {
    pub mod rules;
}
use trim::rules::{Candidate, Kind, Tier, choose};

fn main() {
    for n in [32, 256, 1024, 8192, 32768] {
        for order in ["shuffled", "sorted", "tied"] {
            let mut seed = 127_u64;
            let offered: Vec<_> = (0..n)
                .map(|i| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let time = match order {
                        "sorted" => i,
                        "tied" => 100,
                        _ => (seed >> 32) % 2048,
                    };
                    Candidate {
                        kind: Kind::ALL[(i % 3) as usize],
                        key: [i, 0],
                        used: (time << 32) | time,
                        bytes: (if order == "tied" { 1 } else { 1 + ((seed >> 17) % 8) }) << 16,
                        held: i % 17 == 0,
                        back: i % 11 == 0,
                    }
                })
                .collect();
            let mut samples = [0; 31];
            let reps = (16000 / n).max(3);
            for sample in &mut samples {
                let start = Instant::now();
                for _ in 0..reps {
                    black_box(choose(black_box(&offered), u64::MAX, Tier::Critical, 1, 256 << 20));
                }
                *sample = start.elapsed().as_nanos() / u128::from(reps);
            }
            samples.sort_unstable();
            println!("{n} {order} median_ns={} p95_ns={}", samples[15], samples[29]);
        }
    }
}
