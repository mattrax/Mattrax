//! The embedded JavaScript runtime for `typescript` scripts.
//!
//! A TypeScript body is compiled to JavaScript when it is saved, so the agent
//! never carries a TypeScript parser. The daemon runs the compiled body in a
//! short-lived child process of itself (`mattraxd agent js`) rather than in
//! the daemon: the existing timeout, signal, output-cap and run-as machinery
//! then applies unchanged, and a runtime panic or memory fault cannot take the
//! daemon down with it.
//!
//! The host surface is intentionally small:
//!
//! - `console.log/info/debug` write to stdout, `console.warn/error` to stderr;
//! - `mattrax.env` is a read-only copy of the script environment (entries the
//!   operator configured plus `MATTRAX_TRIGGER_TYPE`, `MATTRAX_SCRIPT_ID`
//!   and `MATTRAX_RUN_AS`);
//! - `mattrax.scriptId`, `mattrax.trigger` and `mattrax.runAs` describe the
//!   run;
//! - `mattrax.exit(code)` stops the script with that exit code.
//!
//! There is no filesystem, network, process, timer or module API. The runtime
//! is bounded by a loop-iteration limit and the parent's wall-clock timeout.

use boa_engine::{
    js_string, object::ObjectInitializer, property::Attribute, Context, JsNativeError, JsResult,
    JsString, JsValue, NativeFunction, Source,
};
use std::cell::RefCell;
use std::io::Read;

/// A device profile carries a bounded body; this is a defensive cap on input.
pub const MAX_SOURCE_BYTES: usize = 256 * 1024;

/// A backstop for a runaway loop. The parent process deadline is the real
/// timeout; this keeps a CPU-only loop from reaching it in simple cases.
pub const LOOP_ITERATION_LIMIT: u64 = 50_000_000;

#[derive(Clone, Debug, Default)]
struct Capture {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

thread_local! {
    static CAPTURE: RefCell<Capture> = RefCell::new(Capture::default());
}

fn append(stderr: bool, text: &str) {
    CAPTURE.with(|capture| {
        let mut capture = capture.borrow_mut();
        let stream = if stderr {
            &mut capture.stderr
        } else {
            &mut capture.stdout
        };
        let remaining = crate::OUTPUT_LIMIT.saturating_sub(stream.len());

        if remaining == 0 {
            // The parent re-caps and adds its own marker; recording it here as
            // well keeps a dropped line from looking like a clean stream.
            if !stream.ends_with(crate::OUTPUT_TRUNCATED_MARKER) {
                stream.push_str(crate::OUTPUT_TRUNCATED_MARKER);
            }

            return;
        }

        if text.len() <= remaining {
            stream.push_str(text);
            return;
        }

        let mut cut = remaining;

        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }

        stream.push_str(&text[..cut]);
        stream.push_str(crate::OUTPUT_TRUNCATED_MARKER);
    });
}

fn format_value(value: &JsValue, context: &mut Context) -> String {
    if value.is_object() {
        if let Ok(Some(json)) = value.to_json(context) {
            if let Ok(encoded) = serde_json::to_string(&json) {
                return encoded;
            }
        }
    }

    value
        .to_string(context)
        .map(|text| text.to_std_string_escaped())
        .unwrap_or_else(|_| "[unprintable]".into())
}

fn console(arguments: &[JsValue], context: &mut Context, stderr: bool) -> JsResult<JsValue> {
    let parts: Vec<String> = arguments
        .iter()
        .map(|value| format_value(value, context))
        .collect();

    append(stderr, &parts.join(" "));
    append(stderr, "\n");

    Ok(JsValue::undefined())
}

fn exit(_this: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let number = arguments
        .first()
        .map(|value| value.to_number(context))
        .transpose()?
        .unwrap_or(0.0);

    let code = if number.is_finite() {
        (number.trunc() as i64) & 0xff
    } else {
        0
    };

    CAPTURE.with(|capture| capture.borrow_mut().exit_code = Some(code as i32));

    // Unwind the evaluation. The captured exit code wins over this error, so a
    // script cannot turn `exit` into a caught and ignored exception.
    Err(JsNativeError::error().with_message("mattrax.exit").into())
}

fn environment_value<'a>(environment: &'a [(String, String)], name: &str) -> &'a str {
    environment
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .unwrap_or_default()
}

fn install(context: &mut Context, environment: &[(String, String)]) -> JsResult<()> {
    let console_object = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(|_, arguments, context| console(arguments, context, false)),
            js_string!("log"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(|_, arguments, context| console(arguments, context, false)),
            js_string!("info"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(|_, arguments, context| console(arguments, context, false)),
            js_string!("debug"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(|_, arguments, context| console(arguments, context, true)),
            js_string!("warn"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(|_, arguments, context| console(arguments, context, true)),
            js_string!("error"),
            0,
        )
        .build();

    context.register_global_property(js_string!("console"), console_object, Attribute::READONLY)?;

    let mut environment_object = ObjectInitializer::new(context);

    for (name, value) in environment {
        environment_object.property(
            JsString::from(name.as_str()),
            JsString::from(value.as_str()),
            Attribute::READONLY,
        );
    }

    let environment_object = environment_object.build();

    let host = ObjectInitializer::new(context)
        .property(js_string!("env"), environment_object, Attribute::READONLY)
        .property(
            js_string!("scriptId"),
            JsString::from(environment_value(environment, "MATTRAX_SCRIPT_ID")),
            Attribute::READONLY,
        )
        .property(
            js_string!("trigger"),
            JsString::from(environment_value(environment, "MATTRAX_TRIGGER_TYPE")),
            Attribute::READONLY,
        )
        .property(
            js_string!("runAs"),
            JsString::from(
                if environment_value(environment, "MATTRAX_RUN_AS").is_empty() {
                    "user"
                } else {
                    environment_value(environment, "MATTRAX_RUN_AS")
                },
            ),
            Attribute::READONLY,
        )
        .function(NativeFunction::from_fn_ptr(exit), js_string!("exit"), 1)
        .build();

    context.register_global_property(js_string!("mattrax"), host, Attribute::READONLY)?;

    Ok(())
}

/// Evaluate a compiled body. The caller is a short-lived process, so the
/// thread-local capture is reset first and read once at the end.
pub fn run(source: &str) -> Outcome {
    run_with_environment(source, &std::env::vars().collect::<Vec<_>>())
}

/// Testable form of [`run`]: the environment is supplied by the caller.
pub fn run_with_environment(source: &str, environment: &[(String, String)]) -> Outcome {
    CAPTURE.with(|capture| *capture.borrow_mut() = Capture::default());

    let mut context = Context::default();

    context
        .runtime_limits_mut()
        .set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
    context.runtime_limits_mut().set_recursion_limit(256);
    context.runtime_limits_mut().set_stack_size_limit(10 * 1024);

    let evaluated = install(&mut context, environment)
        .and_then(|_| context.eval(Source::from_bytes(source)))
        .and_then(|value| {
            // Drain promise jobs so `Promise.resolve().then(...)` runs before
            // the run is reported. The parent deadline still bounds a chain.
            context.run_jobs()?;

            Ok(value)
        });

    if let Err(error) = &evaluated {
        let exited = CAPTURE.with(|capture| capture.borrow().exit_code.is_some());

        if !exited {
            append(true, &format!("Uncaught {error}\n"));
        }
    }

    CAPTURE.with(|capture| {
        let capture = capture.borrow();

        Outcome {
            stdout: capture.stdout.clone(),
            stderr: capture.stderr.clone(),
            exit_code: capture
                .exit_code
                .unwrap_or(if evaluated.is_ok() { 0 } else { 1 }),
        }
    })
}

/// Read a compiled body from stdin (the daemon passes it that way so it never
/// appears in a process listing) and print the captured streams.
pub fn run_from_stdin() -> i32 {
    let mut source = String::new();

    if let Err(error) = std::io::stdin()
        .take(MAX_SOURCE_BYTES as u64 + 1)
        .read_to_string(&mut source)
    {
        eprintln!("mattraxd: could not read the script body: {error}");
        return 1;
    }

    if source.len() > MAX_SOURCE_BYTES {
        eprintln!("mattraxd: the script body is larger than {MAX_SOURCE_BYTES} bytes");
        return 1;
    }

    let outcome = run(&source);

    use std::io::Write;
    let _ = std::io::stdout().write_all(outcome.stdout.as_bytes());
    let _ = std::io::stderr().write_all(outcome.stderr.as_bytes());

    outcome.exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_writes_to_the_expected_stream() {
        let outcome = run(r#"console.log("out", 1); console.warn("err", true);"#);

        assert_eq!(outcome.stdout, "out 1\n");
        assert_eq!(outcome.stderr, "err true\n");
        assert_eq!(outcome.exit_code, 0);
    }

    #[test]
    fn objects_are_json_encoded_and_exit_sets_the_code() {
        let outcome = run(r#"console.log({ answer: 42 }); mattrax.exit(7);"#);

        assert_eq!(outcome.stdout, "{\"answer\":42}\n");
        assert_eq!(outcome.exit_code, 7);
        assert!(outcome.stderr.is_empty());
    }

    #[test]
    fn the_environment_and_run_metadata_are_visible() {
        let environment = [
            ("MATTRAX_SCRIPT_ID".to_owned(), "script-1".to_owned()),
            ("MATTRAX_TRIGGER_TYPE".to_owned(), "manual".to_owned()),
            ("MATTRAX_RUN_AS".to_owned(), "root".to_owned()),
            ("MATTRAX_TEST_SECRET".to_owned(), "value".to_owned()),
        ];

        let outcome = run_with_environment(
            r#"mattrax.exit(mattrax.env.MATTRAX_TEST_SECRET === "value" && mattrax.scriptId === "script-1" && mattrax.trigger === "manual" && mattrax.runAs === "root" ? 0 : 9);"#,
            &environment,
        );

        assert_eq!(outcome.exit_code, 0);
    }

    #[test]
    fn promise_jobs_run_before_the_result_is_reported() {
        let outcome = run("Promise.resolve().then(() => console.log(\"tick\"));");

        assert_eq!(outcome.stdout, "tick\n");
        assert_eq!(outcome.exit_code, 0);
    }

    #[test]
    fn the_host_bindings_are_read_only() {
        let environment = [("MATTRAX_TEST".to_owned(), "value".to_owned())];
        let outcome = run_with_environment(
            r#"console.log(
              String(Object.getOwnPropertyDescriptor(globalThis, "console").writable),
              String(Object.getOwnPropertyDescriptor(globalThis, "mattrax").writable),
              String(Object.getOwnPropertyDescriptor(mattrax.env, "MATTRAX_TEST").writable),
            );"#,
            &environment,
        );

        assert_eq!(outcome.stdout, "false false false\n");
    }

    #[test]
    fn an_uncaught_error_fails_the_run() {
        let outcome = run("throw new Error('boom');");

        assert_eq!(outcome.exit_code, 1);
        assert!(outcome.stderr.contains("boom"));
    }

    #[test]
    fn output_is_capped_with_the_daemon_marker() {
        let outcome = run(r#"for (let i = 0; i < 100000; i++) console.log("xxxxxxxxxxxxxxxx");"#);

        assert!(outcome.stdout.ends_with(crate::OUTPUT_TRUNCATED_MARKER));
        assert!(outcome.stdout.len() <= crate::OUTPUT_LIMIT + crate::OUTPUT_TRUNCATED_MARKER.len());
    }

    #[test]
    fn an_infinite_loop_stops_at_the_iteration_limit() {
        let outcome = run("while (true) {}");

        assert_eq!(outcome.exit_code, 1);
        assert!(!outcome.stderr.is_empty());
    }
}
