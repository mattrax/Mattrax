use std::error::Error as StdError;
use std::fmt;
use std::process::ExitCode;
use lexopt::Arg;
pub type Error = Box<dyn StdError + Send + Sync + 'static>;
pub fn msg(message: impl Into<String>) -> Error {
    Box::new(Reported(message.into()))
}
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
#[derive(Debug)]
pub struct Reported(pub String);
impl fmt::Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl StdError for Reported {}
pub fn client(error: mttx_client::Error) -> Error {
    match error {
        mttx_client::Error::Config(diagnostics) => Reported(diagnostics.render()).into(),
        other => other.into(),
    }
}
pub fn not_implemented(command: &str) -> Error {
    format!("'{command}' is not implemented yet").into()
}
pub fn is_usage(error: &Error) -> bool {
    error.is::<Usage>() || error.is::<lexopt::Error>()
}
pub fn report(error: &Error) -> ExitCode {
    if let Some(reported) = error.downcast_ref::<Reported>() {
        eprintln!("{}", reported.0);
        return ExitCode::FAILURE;
    }
    eprintln!("error: {error}");
    if is_usage(error) {
        eprintln!();
        eprintln!("Run '{} --help' for usage.", env!("CARGO_PKG_NAME"));
        ExitCode::from(2)
    } else {
        ExitCode::FAILURE
    }
}
