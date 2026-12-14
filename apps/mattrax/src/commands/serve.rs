//! `mattrax serve`: run the HTTP server against an S3-compatible bucket.

use lexopt::prelude::*;

use super::{Command, print_command_help, print_version};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "serve",
    about: "Serve the HTTP API backed by an S3-compatible bucket",
    usage: "mattrax serve <bucket-url>",
    run,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut bucket = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_command_help(&COMMAND);
                return Ok(());
            }
            Value(value) => {
                let value = value.into_string().map_err(|value| {
                    Usage::new(format!(
                        "bucket URL is not valid UTF-8: '{}'",
                        value.to_string_lossy()
                    ))
                })?;

                if bucket.is_some() {
                    return Err(Usage::new(format!("unexpected argument '{value}'")).into());
                }

                bucket = Some(value);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let Some(bucket) = bucket else {
        return Err(Usage::new("'serve' requires a bucket URL").into());
    };

    println!("hello, world!");
    print_version();
    println!("bucket: {bucket}");

    Ok(())
}
