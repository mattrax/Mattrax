use crate::{Cx, Machine, Next};

/// How a parent machine runs a child machine as part of its own state.
///
/// The parent maps the child's effects and errors into its own. It stores the
/// child's state inside its own state variant, and maps the child's events in
/// its own [`Machine::step`].
pub trait Embed<Child: Machine>: Machine {
    /// Maps a child effect into the parent's effects.
    fn lift_effect(effect: Child::Effect) -> Self::Effect;

    /// Maps a child refusal into the parent's refusals.
    fn lift_error(error: Child::Error) -> Self::Error;
}

/// What a child step produced, with its effects already in the parent's type.
/// The parent stores `state` in its own state and returns `effects`.
pub struct Embedded<Child: Machine, Parent: Machine> {
    /// The child's new state, or `None` if the child is finished.
    pub state: Option<Child::State>,
    /// The child's effects, lifted into the parent.
    pub effects: Vec<Parent::Effect>,
}

/// Steps `Child` from `state` on `event` and lifts the result into `Parent`.
///
/// # Errors
///
/// Returns the child's refusal, lifted into the parent's error type.
pub fn embed<Parent, Child>(
    state: Option<&Child::State>,
    event: Child::Event,
    cx: &Cx<'_>,
) -> Result<Embedded<Child, Parent>, Parent::Error>
where
    Parent: Embed<Child>,
    Child: Machine,
{
    let Next { state, effects } = Child::step(state, event, cx).map_err(Parent::lift_error)?;
    Ok(Embedded {
        state,
        effects: effects.into_iter().map(Parent::lift_effect).collect(),
    })
}
