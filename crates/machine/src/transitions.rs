/// Declares a machine's transition table next to its `step`.
///
/// Each row is `from : event => to`, where `from` and `to` are state variant
/// names or `_` for none, and `event` is an event variant name. The macro
/// implements [`Table`](crate::Table) for the machine, so it gets `allowed`
/// and `mermaid`, and a test can check every step against the rows.
///
/// ```ignore
/// transitions! {
///     Approval {
///         _ : start => Pending,
///         Pending : sign_in => SignedIn,
///         SignedIn : approve => Approved,
///         Pending : deny => _,
///     }
/// }
/// ```
#[macro_export]
macro_rules! transitions {
    ($machine:ident { $( $from:tt : $event:ident => $to:tt ),* $(,)? }) => {
        impl $crate::Table for $machine {
            const TRANSITIONS: &'static [$crate::Row] = &[
                $( $crate::Row {
                    from: ::core::stringify!($from),
                    event: ::core::stringify!($event),
                    to: ::core::stringify!($to),
                }, )*
            ];
        }
    };
}

/// The rows of a transition table written as [`transitions!`] writes them,
/// as a slice for a flow's `TRANSITIONS` constant.
#[macro_export]
macro_rules! rows {
    ($( $from:tt : $event:ident => $to:tt ),* $(,)?) => {
        &[ $( $crate::Row {
            from: ::core::stringify!($from),
            event: ::core::stringify!($event),
            to: ::core::stringify!($to),
        }, )* ]
    };
}
