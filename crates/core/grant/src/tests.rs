use std::collections::BTreeSet;

use crate::{AnyOf, Capability, Denied, Implies, Requirement};

struct A;
struct B;
struct C;
struct D;

impl Capability for A {
    const NAME: &'static str = "a";
}

impl Capability for B {
    const NAME: &'static str = "b";
}

impl Capability for C {
    const NAME: &'static str = "c";
}

impl Capability for D {
    const NAME: &'static str = "d";
}

type Held = BTreeSet<&'static str>;

fn holding(a: bool, b: bool, c: bool, d: bool) -> Held {
    [(A::NAME, a), (B::NAME, b), (C::NAME, c), (D::NAME, d)]
        .into_iter()
        .filter_map(|(name, granted)| granted.then_some(name))
        .collect()
}

fn check<R: Requirement>(held: &Held) -> Result<(), Denied> {
    R::check(held)
}

fn passes<R: Requirement>(held: &Held) -> bool {
    check::<R>(held).is_ok()
}

type Implication = fn(&Held) -> bool;

fn implication<R: Implies<Q, I> + Requirement, Q: Requirement, I>(held: &Held) -> bool {
    !passes::<R>(held) || passes::<Q>(held)
}

fn implications() -> Vec<(&'static str, Implication)> {
    vec![
        ("a => a", implication::<A, A, _> as Implication),
        ("(a,) => a", implication::<(A,), A, _> as Implication),
        ("(a, b) => a", implication::<(A, B), A, _> as Implication),
        ("(a, b) => b", implication::<(A, B), B, _> as Implication),
        (
            "(a, b) => (a, b)",
            implication::<(A, B), (A, B), _> as Implication,
        ),
        (
            "(a, b, c) => a",
            implication::<(A, B, C), A, _> as Implication,
        ),
        (
            "(a, b, c) => b",
            implication::<(A, B, C), B, _> as Implication,
        ),
        (
            "(a, b, c) => c",
            implication::<(A, B, C), C, _> as Implication,
        ),
        (
            "(a, b, c, d) => a",
            implication::<(A, B, C, D), A, _> as Implication,
        ),
        (
            "(a, b, c, d) => b",
            implication::<(A, B, C, D), B, _> as Implication,
        ),
        (
            "(a, b, c, d) => c",
            implication::<(A, B, C, D), C, _> as Implication,
        ),
        (
            "(a, b, c, d) => d",
            implication::<(A, B, C, D), D, _> as Implication,
        ),
    ]
}

#[tear_pbt::test]
fn all_of_passes_exactly_when_every_member_passes(a: bool, b: bool, c: bool, d: bool) {
    let held = holding(a, b, c, d);
    assert_eq!(
        passes::<(A, B)>(&held),
        passes::<A>(&held) && passes::<B>(&held)
    );
    assert_eq!(
        passes::<(A, B, C, D)>(&held),
        passes::<A>(&held) && passes::<B>(&held) && passes::<C>(&held) && passes::<D>(&held)
    );
}

#[tear_pbt::test]
fn all_of_denies_exactly_the_members_not_held(a: bool, b: bool, c: bool, d: bool) {
    let held = holding(a, b, c, d);
    let missing = check::<(A, B, C, D)>(&held)
        .err()
        .map(|denied| denied.missing().to_vec())
        .unwrap_or_default();
    let expected: Vec<&'static str> = [(A::NAME, a), (B::NAME, b), (C::NAME, c), (D::NAME, d)]
        .into_iter()
        .filter_map(|(name, granted)| (!granted).then_some(name))
        .collect();
    assert_eq!(missing, expected);
}

#[tear_pbt::test]
fn any_of_passes_exactly_when_either_member_passes(a: bool, b: bool, c: bool, d: bool) {
    let held = holding(a, b, c, d);
    assert_eq!(
        passes::<AnyOf<(A, B)>>(&held),
        passes::<A>(&held) || passes::<B>(&held)
    );
    assert_eq!(
        passes::<AnyOf<(A, B, C, D)>>(&held),
        passes::<A>(&held) || passes::<B>(&held) || passes::<C>(&held) || passes::<D>(&held)
    );
}

#[tear_pbt::test]
fn any_of_denial_names_every_alternative(a: bool, b: bool, c: bool, d: bool) {
    let held = holding(a, b, c, d);
    if let Err(denied) = check::<AnyOf<(A, B, C, D)>>(&held) {
        assert_eq!(denied.any_of(), [vec!["a", "b", "c", "d"]]);
        assert!(denied.missing().is_empty());
    }
}

#[tear_pbt::test]
fn every_declared_implication_holds_for_every_held_set(a: bool, b: bool, c: bool, d: bool) {
    let held = holding(a, b, c, d);
    for (name, holds) in implications() {
        assert!(holds(&held), "{name} fails for {held:?}");
    }
}
