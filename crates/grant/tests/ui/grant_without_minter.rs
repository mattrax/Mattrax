use std::marker::PhantomData;

use grant::{Capability, Grant};

struct Read;

impl Capability for Read {
    const NAME: &'static str = "read";
}

struct Authority(());

impl grant::Brand for Authority {}

fn main() {
    let _forged: Grant<Read, &str, (), Authority> = Grant {
        principal: "alice",
        scope: (),
        _marker: PhantomData,
    };
}