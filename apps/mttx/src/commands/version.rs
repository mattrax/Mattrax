//! `mttx version`, also behind `--version`.

use lexopt::prelude::*;

use super::{Kind, Node, print_help};
use crate::error::{Error, Usage};

pub const COMMAND: Node = Node {
    name: "version",
    about: "Print the CLI version",
    usage: "mttx version",
    kind: Kind::Leaf(run),
};

fn run(parser: &mut lexopt::Parser, node: &'static Node) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_help(node);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => {
            print_version();
            Ok(())
        }
    }
}

pub fn print_version() {
    println!("{} {}", env!("CARGO_PKG_NAME"), mttx_version::version!());
}
