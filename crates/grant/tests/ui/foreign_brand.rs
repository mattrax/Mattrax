mod authority {
    pub struct Authority(());

    impl grant::Brand for Authority {}
}

fn main() {
    let _minter = grant::Minter::new(authority::Authority(()));
}