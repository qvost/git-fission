use std::{collections::BTreeSet, num::NonZeroUsize};

use anyhow::Result;
use clap::{Args, ValueEnum};
use serde::Serialize;

use crate::{
    check::{Checks, Evidence, Role, Verdict},
    groups::Groups,
    tree::{Builder, Selection, complement},
};

#[derive(Clone, Copy, Default, Serialize, ValueEnum, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    #[default]
    Auto,
    Exact,
    Guided,
}

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    pub checks: Checks,
    /// Maximum number of candidate partitions to evaluate, excluding preflight.
    #[arg(long, default_value = "512")]
    pub budget: NonZeroUsize,
    /// Auto uses exact search up to nine units and guided search above that.
    #[arg(long, value_enum, default_value = "auto")]
    pub strategy: Strategy,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Verified,
    Unsplittable,
    Rejected,
    InvalidChecks,
    Inconclusive,
}

impl Status {
    pub fn exit(&self) -> u8 {
        match self {
            Self::Verified => 0,
            Self::Unsplittable | Self::Rejected => 1,
            Self::InvalidChecks => 2,
            Self::Inconclusive => 3,
        }
    }
}

#[derive(Serialize)]
pub struct Trial {
    units: Selection,
    feature_tree: String,
    remainder_tree: Option<String>,
    result: String,
}

#[derive(Serialize, Default)]
pub struct Trace {
    pub trials: Vec<Trial>,
    pub checks: Evidence,
    pub strategy: Strategy,
    pub groups: Option<Groups>,
    pub minimum_proven: bool,
    pub one_minimal: bool,
}

pub struct Outcome {
    pub status: Status,
    pub reason: String,
    pub selected: Option<Selection>,
}

impl Outcome {
    fn failure(status: Status, reason: impl Into<String>) -> Self {
        Self {
            status,
            reason: reason.into(),
            selected: None,
        }
    }
}

// Lexicographic combinations by increasing cardinality. No bit width limit or
// exponential allocation. Neither empty side is an eligible partition.
fn candidates(n: usize) -> impl Iterator<Item = Selection> {
    (1..n).flat_map(move |k| {
        std::iter::successors(Some((1..=k).collect::<Vec<_>>()), move |prev| {
            let pivot = (0..k).rev().find(|&i| prev[i] < n - k + i + 1)?;
            let mut next = prev[..pivot].to_vec();
            next.extend((prev[pivot] + 1..).take(k - pivot));
            Some(next)
        })
        .map(|ids| ids.into_iter().collect())
    })
}

impl Trace {
    fn attempt(
        &mut self,
        builder: &Builder,
        checks: &Checks,
        units: &Selection,
    ) -> Result<Verdict> {
        let tree = builder.tree(units)?;
        let mut verdict = checks.evaluate(builder.store, &mut self.checks, &tree, Role::Feature)?;
        let mut remainder_tree = None;
        let mut side = "feature";
        if matches!(verdict, Verdict::Pass) {
            let other = builder.tree(&complement(builder.diff.unit_count, units))?;
            verdict = checks.evaluate(builder.store, &mut self.checks, &other, Role::Remainder)?;
            remainder_tree = Some(other);
            side = "remainder";
        }
        let result = match &verdict {
            Verdict::Pass => "accepted".into(),
            Verdict::Reject(reason) | Verdict::Stop(reason) => format!("{side}: {reason}"),
        };
        self.trials.push(Trial {
            units: units.clone(),
            feature_tree: tree,
            remainder_tree,
            result,
        });
        Ok(verdict)
    }

    fn preflight(&mut self, builder: &Builder, checks: &Checks) -> Result<Option<Outcome>> {
        let store = builder.store;
        let base = &builder.diff.base_tree;
        let target = &builder.scoped_tree;
        store.check_modes(base)?;
        store.check_modes(target)?;
        checks.prepare()?;
        for (name, tree, role) in [("base", base, Role::Base), ("target", target, Role::Target)] {
            match checks.evaluate(store, &mut self.checks, tree, role)? {
                Verdict::Pass => (),
                Verdict::Reject(reason) => {
                    return Ok(Some(Outcome::failure(
                        Status::InvalidChecks,
                        format!("{name}: {reason}"),
                    )));
                }
                Verdict::Stop(reason) => {
                    return Ok(Some(Outcome::failure(
                        Status::Inconclusive,
                        format!("{name}: {reason}"),
                    )));
                }
            }
        }
        Ok(None)
    }

    pub fn verify(
        &mut self,
        builder: &Builder,
        checks: &Checks,
        units: &Selection,
    ) -> Result<Outcome> {
        if let Some(failure) = self.preflight(builder, checks)? {
            return Ok(failure);
        }
        Ok(match self.attempt(builder, checks, units)? {
            Verdict::Pass => Outcome {
                status: Status::Verified,
                reason: "both patches passed the supplied checks".into(),
                selected: Some(units.clone()),
            },
            Verdict::Reject(reason) => Outcome::failure(Status::Rejected, reason),
            Verdict::Stop(reason) => Outcome::failure(Status::Inconclusive, reason),
        })
    }

    pub fn search(&mut self, builder: &Builder, options: &Options) -> Result<Outcome> {
        let checks = &options.checks;
        let n = builder.diff.unit_count;
        self.strategy = match options.strategy {
            Strategy::Auto if n <= 9 => Strategy::Exact,
            Strategy::Auto => Strategy::Guided,
            strategy => strategy,
        };
        if let Some(failure) = self.preflight(builder, checks)? {
            return Ok(failure);
        }
        if self.strategy == Strategy::Guided {
            let groups = Groups::infer(builder)?;
            let outcome = self.guided(builder, options, &groups)?;
            self.groups = Some(groups);
            return Ok(outcome);
        }
        for units in candidates(n) {
            if self.trials.len() >= options.budget.get() {
                return Ok(Outcome::failure(
                    Status::Inconclusive,
                    "candidate budget exhausted",
                ));
            }
            match self.attempt(builder, checks, &units)? {
                Verdict::Pass => {
                    self.minimum_proven = true;
                    self.one_minimal = true;
                    return Ok(Outcome {
                        status: Status::Verified,
                        reason: "fewest feature units among valid partitions".into(),
                        selected: Some(units),
                    });
                }
                Verdict::Reject(_) => (),
                Verdict::Stop(reason) => return Ok(Outcome::failure(Status::Inconclusive, reason)),
            }
        }
        Ok(Outcome::failure(
            Status::Unsplittable,
            "all nonempty partitions rejected",
        ))
    }

    fn guided(&mut self, builder: &Builder, options: &Options, groups: &Groups) -> Result<Outcome> {
        let n = builder.diff.unit_count;
        let mut tried = BTreeSet::new();
        let singletons: Vec<_> = (1..=n).map(|i| Selection::from([i])).collect();
        let layers = [
            &groups.dependencies,
            &groups.syntax,
            &groups.files,
            &singletons,
        ];
        let seeds = layers.into_iter().flat_map(|layer| layer.iter().cloned());
        let unions = layers.into_iter().flat_map(|layer| {
            candidates(layer.len())
                .skip(layer.len())
                .take(options.budget.get())
                .map(|ids| {
                    ids.into_iter()
                        .flat_map(|i| layer[i - 1].iter().copied())
                        .collect()
                })
        });
        for start in seeds.chain(unions) {
            if start.len() == n {
                continue;
            }
            for units in [start.clone(), complement(n, &start)] {
                if !tried.insert(units.clone()) {
                    continue;
                }
                if self.trials.len() >= options.budget.get() {
                    return Ok(Outcome::failure(
                        Status::Inconclusive,
                        "candidate budget exhausted",
                    ));
                }
                match self.attempt(builder, &options.checks, &units)? {
                    Verdict::Reject(_) => (),
                    Verdict::Stop(reason) => {
                        return Ok(Outcome::failure(Status::Inconclusive, reason));
                    }
                    Verdict::Pass => return self.minimize(builder, options, units, tried),
                }
            }
        }
        Ok(Outcome::failure(
            Status::Inconclusive,
            "guided search found no valid partition",
        ))
    }

    // Remove chunks, then individual units. Every proposal must still satisfy
    // both sides. Restart after a successful move because tests can be nonmonotone.
    fn minimize(
        &mut self,
        builder: &Builder,
        options: &Options,
        mut best: Selection,
        mut tried: BTreeSet<Selection>,
    ) -> Result<Outcome> {
        let mut width = best.len() / 2;
        'shrink: while width > 0 {
            let ids: Vec<_> = best.iter().copied().collect();
            for chunk in ids.chunks(width) {
                let mut smaller = best.clone();
                for id in chunk {
                    smaller.remove(id);
                }
                if !tried.insert(smaller.clone()) {
                    continue;
                }
                if self.trials.len() >= options.budget.get() {
                    return Ok(Outcome {
                        status: Status::Verified,
                        selected: Some(best),
                        reason: "verified, budget exhausted during minimization".into(),
                    });
                }
                match self.attempt(builder, &options.checks, &smaller)? {
                    Verdict::Pass => {
                        best = smaller;
                        width = best.len() / 2;
                        continue 'shrink;
                    }
                    Verdict::Reject(_) => (),
                    Verdict::Stop(reason) => {
                        return Ok(Outcome::failure(Status::Inconclusive, reason));
                    }
                }
            }
            width /= 2;
        }
        self.one_minimal = true;
        Ok(Outcome {
            status: Status::Verified,
            selected: Some(best),
            reason: "no single feature unit can move to the remainder".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visits_every_proper_nonempty_subset_once_in_size_order() {
        for n in 1..9 {
            let sets: Vec<_> = candidates(n).collect();
            assert_eq!(sets.len(), (1 << n) - 2);
            assert!(
                sets.windows(2)
                    .all(|s| (s[0].len(), &s[0]) < (s[1].len(), &s[1]))
            );
            assert!(
                sets.iter()
                    .all(|s| !s.is_empty() && s.len() < n && *s.last().unwrap() <= n)
            );
        }
        assert_eq!(candidates(1000).nth(200).unwrap(), Selection::from([201]));
    }
}
