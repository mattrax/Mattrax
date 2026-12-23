//! The tear host for the Mattrax world: `tear test --host <this binary> --test mattrax`.

fn main() -> std::io::Result<()> {
    mttx_sim::tear::serve()
}
