use super::{Choice, Delivery, Driver, Model, Offer, World};

/// One recorded choice. Labels name the choice, so replay finds it without
/// depending on any global counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// An offer was taken. A delivery records its fate.
    Offer {
        /// The offer's label.
        label: String,
        /// The fate, for a delivery.
        fate: Option<Delivery>,
    },
    /// A scheduler picked one of several ready actions inside a step.
    Pick {
        /// What was being scheduled.
        label: String,
        /// The index picked.
        index: usize,
    },
}

/// Everything a run chose, from its seed. Replays exactly, and shrinks by
/// dropping steps.
#[derive(Clone, Debug, PartialEq, Eq)]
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

    /// Replays the next scheduler pick, which must be labelled `label`.
    ///
    /// # Errors
    ///
    /// Returns an error if the next step isn't a matching pick, or if the index is out of range.
    pub fn pick(&mut self, label: &str, ready: usize) -> Result<usize, String> {
        match self.steps.get(self.at) {
            Some(Step::Pick {
                label: recorded,
                index,
            }) if recorded == label => {
                if *index >= ready {
                    return Err(format!(
                        "pick {label:?} recorded index {index} but only {ready} are ready"
                    ));
                }
                self.at += 1;
                Ok(*index)
            }
            _ => Err(format!(
                "trace has no pick for {label:?} at step {}",
                self.at
            )),
        }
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
        let Step::Offer { label, fate } = step else {
            return Err(format!(
                "step {} is a scheduler pick that wasn't replayed",
                self.at
            ));
        };
        self.at += 1;
        let matches: Vec<usize> = offers
            .iter()
            .enumerate()
            .filter(|(_, offer)| offer.label == *label)
            .map(|(index, _)| index)
            .collect();
        match matches.as_slice() {
            [index] => Ok(Some(Choice {
                index: *index,
                fate: fate.clone(),
            })),
            [] => Err(format!("trace label {label:?} is not on offer")),
            _ => Err(format!(
                "trace label {label:?} matches {} offers",
                matches.len()
            )),
        }
    }
}
