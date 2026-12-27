use super::{Action, Choice, Delivery, Driver, Failure, Model, Offer, World, run};

/// The bounds of an exhaustive search.
#[derive(Clone, Debug)]
pub struct Exhaust {
    /// The most runs to make before giving up. A search that reaches it is
    /// reported as incomplete.
    pub max_runs: usize,
    /// The delivery fates to try for every message offered for delivery.
    pub fates: Vec<Delivery>,
    /// Whether to search every step limit from 0 up to the given one, so the
    /// first failure found is the shortest.
    pub deepen: bool,
}

impl Default for Exhaust {
    fn default() -> Self {
        Self {
            max_runs: 100_000,
            fates: vec![Delivery::default()],
            deepen: true,
        }
    }
}

/// What an exhaustive search covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhausted {
    /// Runs made.
    pub runs: usize,
    /// Whether every choice was tried, rather than stopping at `max_runs`.
    pub complete: bool,
}

struct Prefix<'a> {
    path: &'a [usize],
    fates: &'a [Delivery],
    widths: Vec<usize>,
    taken: Vec<usize>,
}

impl Prefix<'_> {
    fn options<N, I>(&self, offer: &Offer<N, I>) -> usize {
        if matches!(offer.action, Action::Deliver(_)) {
            self.fates.len()
        } else {
            1
        }
    }
}

impl<M: Model> Driver<M> for Prefix<'_> {
    fn choose(
        &mut self,
        _world: &World<M>,
        offers: &[Offer<M::Node, M::Input>],
    ) -> Result<Option<Choice>, String> {
        let width: usize = offers.iter().map(|offer| self.options(offer)).sum();
        let at = self.taken.len();
        let pick = self.path.get(at).copied().unwrap_or(0);
        if pick >= width {
            return Err(format!("offers changed on replay at step {at}"));
        }
        self.widths.push(width);
        self.taken.push(pick);

        let mut rest = pick;
        for (index, offer) in offers.iter().enumerate() {
            let options = self.options(offer);
            if rest < options {
                let fate =
                    matches!(offer.action, Action::Deliver(_)).then(|| self.fates[rest].clone());
                return Ok(Some(Choice {
                    index,
                    fate,
                    ..Choice::default()
                }));
            }
            rest -= options;
        }
        Err("no offer".to_owned())
    }
}

/// Tries every choice a run can make, up to `step_limit` steps, and returns
/// the first failure found.
///
/// Each run rebuilds the world and replays a prefix of choice indices, then
/// takes the first option after it. Backtracking moves to the deepest choice
/// with an untried option. Every run ends at the step limit, where healing is
/// forced, so a search at limit `n` covers every interleaving of `n` steps.
///
/// `make(limit)` must build a fresh world whose `Config::step_limit` is
/// `limit`. Runs are only comparable when the world is built the same way every
/// time.
///
/// # Errors
///
/// Returns the first failed run, with its trace.
pub fn exhaust<M: Model>(
    mut make: impl FnMut(u64) -> World<M>,
    step_limit: u64,
    limits: &Exhaust,
) -> Result<Exhausted, Box<Failure>> {
    let first = if limits.deepen { 0 } else { step_limit };
    let mut runs = 0;
    for limit in first..=step_limit {
        let mut path: Vec<usize> = Vec::new();
        loop {
            if runs == limits.max_runs {
                return Ok(Exhausted {
                    runs,
                    complete: false,
                });
            }
            runs += 1;
            let mut world = make(limit);
            let (widths, taken) = {
                let mut driver = Prefix {
                    path: &path,
                    fates: &limits.fates,
                    widths: Vec::new(),
                    taken: Vec::new(),
                };
                if let Err(failure) = run(&mut world, &mut driver) {
                    return Err(Box::new(failure));
                }
                (driver.widths, driver.taken)
            };
            let Some(depth) = (0..taken.len()).rev().find(|&i| taken[i] + 1 < widths[i]) else {
                break;
            };
            path = taken[..depth].to_vec();
            path.push(taken[depth] + 1);
        }
    }
    Ok(Exhausted {
        runs,
        complete: true,
    })
}
