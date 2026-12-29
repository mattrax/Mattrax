use mattrax_perf::alloc::{Counting, measure};
use mattrax_perf::scenarios;

#[global_allocator]
static GLOBAL: Counting = Counting;

fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(3);
    println!("| area | scenario | allocs/op | bytes/op | peak live delta |");
    println!("| --- | --- | ---: | ---: | ---: |");
    for scenario in scenarios() {
        (scenario.run)();
        let mut total = mattrax_perf::alloc::Stats::default();
        for _ in 0..runs {
            let stats = measure(|| (scenario.run)());
            total.allocs += stats.allocs;
            total.bytes += stats.bytes;
            total.peak_live_delta = total.peak_live_delta.max(stats.peak_live_delta);
        }
        println!(
            "| {} | {} | {} | {} | {} |",
            scenario.area,
            scenario.name,
            total.allocs / runs,
            total.bytes / runs,
            total.peak_live_delta
        );
    }
}
