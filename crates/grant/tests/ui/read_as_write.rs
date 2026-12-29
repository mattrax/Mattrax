use grant::{Capability, Grant};

struct Read;
struct Write;

impl Capability for Read {
    const NAME: &'static str = "read";
}

impl Capability for Write {
    const NAME: &'static str = "write";
}

mod authority {
    pub struct Authority(());

    impl grant::Brand for Authority {}

    pub fn minter() -> grant::Minter<Authority> {
        grant::Minter::new(Authority(()))
    }
}

fn update(_grant: Grant<Write, &str, (), authority::Authority>) {}

fn main() {
    let read: Grant<Read, &str, (), authority::Authority> = authority::minter().mint("alice", ());
    update(read);
}