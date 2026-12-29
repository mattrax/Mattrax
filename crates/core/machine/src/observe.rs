//! Observes every transition [`run`](crate::run) builds, so a test world can
//! check that each one is a row of its machine's table. Nothing is observed
//! unless a test installs a hook on its thread.

use std::cell::RefCell;

use crate::{Kind, Row, Table};

/// One transition a machine's `step` produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observed {
    /// The machine's type name.
    pub machine: &'static str,
    /// The move, by variant names.
    pub row: Row,
    /// Whether the move is a row of the machine's `transitions!` table.
    pub legal: bool,
}

type Hook = Box<dyn FnMut(Observed)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Removes the hook when dropped.
#[derive(Debug)]
pub struct Installed(());

impl Drop for Installed {
    fn drop(&mut self) {
        HOOK.with(|hook| {
            if let Ok(mut hook) = hook.try_borrow_mut() {
                *hook = None;
            }
        });
    }
}

/// Calls `hook` for every transition built on this thread until the returned
/// guard is dropped.
pub fn install(hook: impl FnMut(Observed) + 'static) -> Installed {
    HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    Installed(())
}

pub(crate) fn record<M>(from: &'static str, event: &'static str, to: &'static str)
where
    M: Table,
    M::State: Kind,
    M::Event: Kind,
{
    HOOK.with(|hook| {
        let Ok(mut hook) = hook.try_borrow_mut() else {
            return;
        };
        if let Some(hook) = hook.as_mut() {
            let row = Row::new(from, event, to);
            hook(Observed {
                machine: std::any::type_name::<M>(),
                row,
                legal: M::TRANSITIONS.contains(&row),
            });
        }
    });
}
