use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let filter = args.next().unwrap_or_default();
    let iterations: usize = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(100);
    let scenario = mattrax_perf::scenarios()
        .into_iter()
        .find(|scenario| format!("{}/{}", scenario.area, scenario.name) == filter)
        .unwrap_or_else(|| panic!("no scenario named {filter}"));
    let started = Instant::now();
    for _ in 0..iterations {
        (scenario.run)();
    }
    println!(
        "{} iterations={} mean_ms={:.3}",
        filter,
        iterations,
        started.elapsed().as_secs_f64() * 1e3 / iterations as f64
    );
}
