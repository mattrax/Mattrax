use lexopt::Arg;
use std::error::Error as StdError;
use std::fmt;
use std::process::ExitCode;
pub type Error = Box<dyn StdError + Send + Sync + 'static>;
#[derive(Debug)]
pub struct Usage(String);
impl Usage {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
    pub fn unexpected(arg: Arg<'_>) -> Self {
        let found = match arg {
            Arg::Short(value) => format!("-{value}"),
            Arg::Long(value) => format!("--{value}"),
            Arg::Value(value) => value.to_string_lossy().into_owned(),
        };
        Self::new(format!("unexpected argument '{found}'"))
    }
}
impl fmt::Display for Usage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl StdError for Usage {}
pub fn is_usage(error: &Error) -> bool {
    error.is::<Usage>() || error.is::<lexopt::Error>()
}
pub fn report(error: &Error) -> ExitCode {
    eprintln!("error: {error}");
    if is_usage(error) {
        eprintln!();
        eprintln!("Run '{} --help' for usage.", env!("CARGO_PKG_NAME"));
        ExitCode::from(2)
    } else {
        ExitCode::FAILURE
    }
}
