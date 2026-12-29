use grant::{Capability, Grant};

struct Read;
struct Write;
struct Audit;

impl Capability for Read {
    const NAME: &'static str = "read";
}

impl Capability for Write {
    const NAME: &'static str = "write";
}

impl Capability for Audit {
    const NAME: &'static str = "audit";
}

mod authority {
    pub struct Authority(());

    impl grant::Brand for Authority {}

    pub fn minter() -> grant::Minter<Authority> {
        grant::Minter::new(Authority(()))
    }
}

fn main() {
    let both: Grant<(Read, Write), &str, (), authority::Authority> =
        authority::minter().mint("alice", ());
    let _audit: Grant<Audit, _, _, _> = both.weaken();
}