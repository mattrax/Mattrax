//! Requirement implication, with the implied member's position as a type.

use std::marker::PhantomData;

/// Position of the first member of a tuple, or of the only member of a
/// single-member requirement.
pub struct Here;

/// Position one member after `I`.
pub struct There<I>(PhantomData<fn() -> I>);

/// `Self` being satisfied proves `Q` is satisfied: every held set that
/// satisfies `Self` also satisfies `Q`.
///
/// `I` names the member position the implication comes from. A tuple
/// `(A, B)` implies both `A` and `B`, and those two impls would conflict under
/// coherence if they shared a single parameter. Downstream impls can leave
/// `I` out: `impl Implies<Enroll> for DevicesManage {}` means
/// `Implies<Enroll, Here>`.
///
/// Nothing checks an impl. Writing one is a promise that the implication holds
/// for the requirement's `check`.
pub trait Implies<Q: ?Sized, I = Here> {}

impl<T: ?Sized> Implies<T, Here> for T {}

impl<A> Implies<A, Here> for (A,) {}

impl<A, B> Implies<A, Here> for (A, B) {}
impl<A, B> Implies<B, There<Here>> for (A, B) {}

impl<A, B, C> Implies<A, Here> for (A, B, C) {}
impl<A, B, C> Implies<B, There<Here>> for (A, B, C) {}
impl<A, B, C> Implies<C, There<There<Here>>> for (A, B, C) {}

impl<A, B, C, D> Implies<A, Here> for (A, B, C, D) {}
impl<A, B, C, D> Implies<B, There<Here>> for (A, B, C, D) {}
impl<A, B, C, D> Implies<C, There<There<Here>>> for (A, B, C, D) {}
impl<A, B, C, D> Implies<D, There<There<There<Here>>>> for (A, B, C, D) {}
