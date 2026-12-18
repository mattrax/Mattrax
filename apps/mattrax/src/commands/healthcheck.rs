use super::{Command, env_value, print_command_help};
use crate::error::{Error, Usage};
use lexopt::prelude::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
pub const COMMAND: Command = Command {
    name: "healthcheck",
    about: "Check that a running server is healthy",
    usage: "mattrax healthcheck [--listen <addr>]",
    run,
};
fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut listen = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_command_help(&COMMAND);
                println!();
                println!(
                    "The listen address can also be set with MATTRAX_LISTEN_ADDR (default 0.0.0.0:9005)."
                );
                return Ok(());
            }
            Long("listen") => {
                let value = parser.value()?.string()?;
                if value.trim().is_empty() {
                    return Err(Usage::new(
                        "--listen needs an address and port, e.g. '0.0.0.0:9005'",
                    )
                    .into());
                }
                listen = Some(value);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let listen = listen
        .or_else(|| env_value("MATTRAX_LISTEN_ADDR"))
        .unwrap_or_else(|| "0.0.0.0:9005".to_owned());
    probe(&listen)
}
fn probe(listen: &str) -> Result<(), Error> {
    let (host, port) = split_listen_addr(listen)?;
    let connect_host = match host {
        "" | "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        host => host,
    };
    let bracketed = connect_host.contains(':');
    let target = if bracketed {
        format!("[{connect_host}]:{port}")
    } else {
        format!("{connect_host}:{port}")
    };
    let timeout = Duration::from_secs(5);
    let addrs = target
        .to_socket_addrs()
        .map_err(|error| format!("could not resolve '{target}': {error}"))?;
    let mut last_error = None;
    let mut stream = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        let reason = last_error
            .map(|error| error.to_string())
            .unwrap_or_else(|| "no addresses resolved".to_owned());
        format!("could not connect to Mattrax at {target}: {reason}")
    })?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let host_header = if bracketed {
        format!("[{connect_host}]")
    } else {
        connect_host.to_owned()
    };
    write!(
        stream,
        "GET /api/v1/health HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    let mut status_line = String::new();
    BufReader::new(stream).read_line(&mut status_line)?;
    let status = status_line.trim_end();
    match status
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok())
    {
        Some(code) if (200..300).contains(&code) => Ok(()),
        Some(_) => Err(format!("health check failed: {status}").into()),
        None => Err(format!("unexpected response from Mattrax: '{status}'").into()),
    }
}
fn split_listen_addr(listen: &str) -> Result<(&str, u16), Error> {
    let Some((host, port)) = listen.rsplit_once(':') else {
        return Err(format!("listen address must be host:port, got '{listen}'").into());
    };
    let port: u16 = port
        .parse()
        .map_err(|_| format!("invalid port in listen address '{listen}'"))?;
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    Ok((host, port))
}
