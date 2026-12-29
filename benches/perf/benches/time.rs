use criterion::{Criterion, criterion_group, criterion_main};
use mattrax_perf::scenarios;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn time(c: &mut Criterion) {
    for scenario in scenarios() {
        let id = format!("{}/{}", scenario.area, scenario.name);
        let run = scenario.run;
        c.bench_function(&id, |b| b.iter(&run));
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(20).warm_up_time(std::time::Duration::from_secs(1)).measurement_time(std::time::Duration::from_secs(5));
    targets = time
}
criterion_main!(benches);
