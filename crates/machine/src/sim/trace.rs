use super::{Choice, Delivery, Driver, Model, Offer, Part, World};

/// One recorded choice. Labels name the choice, so replay finds it without
/// depending on any global counter.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    /// An offer was taken. A delivery records its fate, an input its payload.
    Offer {
        /// The offer's label.
        label: String,
        /// The fate, for a delivery.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fate: Option<Delivery>,
        /// The payload, for an input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<String>,
        /// The other offers taken in the same concurrent step.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        with: Vec<RoundPart>,
    },
    /// A scheduler picked one of several ready actions inside a step.
    Pick {
        /// What was being scheduled.
        label: String,
        /// The index picked.
        index: usize,
    },
}

/// Another offer taken in a concurrent step.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoundPart {
    /// The offer's label.
    pub label: String,
    /// The fate, for a delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fate: Option<Delivery>,
    /// The payload, for an input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
}

/// The index of the one offer labelled `label`.
///
/// # Errors
///
/// Returns why the label names no offer or more than one.
pub(crate) fn find_offer<N, I>(offers: &[Offer<N, I>], label: &str) -> Result<usize, String> {
    let matches: Vec<usize> = offers
        .iter()
        .enumerate()
        .filter(|(_, offer)| offer.label == label)
        .map(|(index, _)| index)
        .collect();
    match matches.as_slice() {
        [index] => Ok(*index),
        [] => Err(format!("trace label {label:?} is not on offer")),
        _ => Err(format!(
            "trace label {label:?} matches {} offers",
            matches.len()
        )),
    }
}

/// Everything a run chose, from its seed. Replays exactly, and shrinks by
/// dropping steps.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Trace {
    /// The seed the run was built from.
    pub seed: u64,
    /// The choices, in order.
    pub steps: Vec<Step>,
}

/// A driver that follows a recorded trace. A label that isn't on offer, or that
/// matches more than one offer, fails loudly and names the label.
#[derive(Debug)]
pub struct Replay<'a> {
    steps: &'a [Step],
    at: usize,
}

impl<'a> Replay<'a> {
    /// Replays `trace` from its first step.
    pub fn new(trace: &'a Trace) -> Self {
        Self {
            steps: &trace.steps,
            at: 0,
        }
    }

    /// Whether every recorded step has been replayed.
    pub fn is_done(&self) -> bool {
        self.at == self.steps.len()
    }
}

impl<M: Model> Driver<M> for Replay<'_> {
    fn choose(
        &mut self,
        _world: &World<M>,
        offers: &[Offer<M::Node, M::Input>],
    ) -> Result<Option<Choice>, String> {
        let Some(step) = self.steps.get(self.at) else {
            return Ok(None);
        };
        let Step::Offer {
            label,
            fate,
            payload,
            with,
        } = step
        else {
            return Err(format!(
                "step {} is a scheduler pick that wasn't replayed",
                self.at
            ));
        };
        self.at += 1;
        let mut picks = Vec::new();
        while let Some(Step::Pick { label, index }) = self.steps.get(self.at) {
            picks.push((label.clone(), *index));
            self.at += 1;
        }
        let index = find_offer(offers, label)?;
        let with = with
            .iter()
            .map(|part| {
                Ok(Part {
                    index: find_offer(offers, &part.label)?,
                    fate: part.fate.clone(),
                    payload: part.payload.clone(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Some(Choice {
            index,
            fate: fate.clone(),
            payload: payload.clone(),
            picks,
            with,
        }))
    }
}
