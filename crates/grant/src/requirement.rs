//! What a principal must hold, and how a held set answers for it.

use std::{collections::BTreeSet, fmt, marker::PhantomData};

/// A permission or capability, as a type.
///
/// `NAME` is how a [`Holds`] set is asked about the capability, so every
/// capability in a program needs a distinct name.
pub trait Capability: 'static {
    /// The name asked of a [`Holds`] set, such as `"devices:manage"`.
    const NAME: &'static str;
}

/// A principal's granted set, as the core sees it.
pub trait Holds {
    /// Whether the set grants the capability called `capability`.
    fn holds(&self, capability: &'static str) -> bool;
}

impl Holds for BTreeSet<&'static str> {
    fn holds(&self, capability: &'static str) -> bool {
        self.contains(&capability)
    }
}

/// What a route or operation demands, checked against a [`Holds`] set.
///
/// Every [`Capability`] is a requirement. A tuple requires all of its members,
/// and nested tuples work. [`AnyOf`] requires one of its capabilities.
pub trait Requirement: 'static {
    /// Checks the requirement against a held set. Every missing capability is
    /// reported, not only the first.
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied>;

    /// The capability names this requirement mentions, for docs and OpenAPI.
    fn describe() -> Vec<&'static str>;
}

impl<C: Capability> Requirement for C {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        if held.holds(C::NAME) {
            Ok(())
        } else {
            Err(Denied::lacking(C::NAME))
        }
    }

    fn describe() -> Vec<&'static str> {
        vec![C::NAME]
    }
}

impl<A: Requirement> Requirement for (A,) {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        all([A::check(held)])
    }

    fn describe() -> Vec<&'static str> {
        A::describe()
    }
}

impl<A: Requirement, B: Requirement> Requirement for (A, B) {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        all([A::check(held), B::check(held)])
    }

    fn describe() -> Vec<&'static str> {
        [A::describe(), B::describe()].concat()
    }
}

impl<A: Requirement, B: Requirement, C: Requirement> Requirement for (A, B, C) {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        all([A::check(held), B::check(held), C::check(held)])
    }

    fn describe() -> Vec<&'static str> {
        [A::describe(), B::describe(), C::describe()].concat()
    }
}

impl<A: Requirement, B: Requirement, C: Requirement, D: Requirement> Requirement for (A, B, C, D) {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        all([
            A::check(held),
            B::check(held),
            C::check(held),
            D::check(held),
        ])
    }

    fn describe() -> Vec<&'static str> {
        [A::describe(), B::describe(), C::describe(), D::describe()].concat()
    }
}

/// Requires at least one of the capabilities in the tuple `T`.
pub struct AnyOf<T>(PhantomData<fn() -> T>);

impl<A: Capability, B: Capability> Requirement for AnyOf<(A, B)> {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        any([A::NAME, B::NAME], held)
    }

    fn describe() -> Vec<&'static str> {
        vec![A::NAME, B::NAME]
    }
}

impl<A: Capability, B: Capability, C: Capability> Requirement for AnyOf<(A, B, C)> {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        any([A::NAME, B::NAME, C::NAME], held)
    }

    fn describe() -> Vec<&'static str> {
        vec![A::NAME, B::NAME, C::NAME]
    }
}

impl<A: Capability, B: Capability, C: Capability, D: Capability> Requirement
    for AnyOf<(A, B, C, D)>
{
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        any([A::NAME, B::NAME, C::NAME, D::NAME], held)
    }

    fn describe() -> Vec<&'static str> {
        vec![A::NAME, B::NAME, C::NAME, D::NAME]
    }
}

/// Why a requirement isn't met: capabilities that are missing outright, and
/// alternative groups where none of the capabilities is held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    missing: Vec<&'static str>,
    any_of: Vec<Vec<&'static str>>,
}

impl Denied {
    /// The capabilities a requirement needs and the held set lacks, in the
    /// order the requirement names them.
    pub fn missing(&self) -> &[&'static str] {
        &self.missing
    }

    /// Groups where one capability was needed and none was held. Each group
    /// lists the alternatives.
    pub fn any_of(&self) -> &[Vec<&'static str>] {
        &self.any_of
    }

    fn lacking(name: &'static str) -> Self {
        Self {
            missing: vec![name],
            any_of: Vec::new(),
        }
    }

    fn lacking_any(names: Vec<&'static str>) -> Self {
        Self {
            missing: Vec::new(),
            any_of: vec![names],
        }
    }

    fn absorb(&mut self, other: Self) {
        self.missing.extend(other.missing);
        self.any_of.extend(other.any_of);
    }
}

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if !self.missing.is_empty() {
            parts.push(format!("missing {}", self.missing.join(", ")));
        }
        for group in &self.any_of {
            parts.push(format!("needs one of {}", group.join(", ")));
        }
        f.write_str(&parts.join("; "))
    }
}

impl std::error::Error for Denied {}

fn all<const N: usize>(results: [Result<(), Denied>; N]) -> Result<(), Denied> {
    let mut denied: Option<Denied> = None;
    for result in results {
        if let Err(next) = result {
            match denied.as_mut() {
                Some(so_far) => so_far.absorb(next),
                None => denied = Some(next),
            }
        }
    }
    denied.map_or(Ok(()), Err)
}

/// Checks that `held` has at least one of `names`. Custom requirements use it
/// for alternatives that don't fit an [`AnyOf`] impl.
pub fn require_any<H: Holds + ?Sized>(names: &[&'static str], held: &H) -> Result<(), Denied> {
    if names.iter().any(|&name| held.holds(name)) {
        Ok(())
    } else {
        Err(Denied::lacking_any(names.to_vec()))
    }
}

fn any<const N: usize, H: Holds + ?Sized>(
    names: [&'static str; N],
    held: &H,
) -> Result<(), Denied> {
    require_any(&names, held)
}
