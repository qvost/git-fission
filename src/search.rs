use std::num::NonZeroUsize;

use anyhow::Result;
use clap::Args;
use serde::Serialize;

use crate::{
    check::{Checks, Evidence, Role, Verdict},
    tree::{Builder, Selection, complement},
};

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    pub checks: Checks,
    /// Maximum number of candidate partitions to evaluate, excluding preflight.
    #[arg(long, default_value = "512")]
    pub budget: NonZeroUsize,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Verified,
    Unsplittable,
    InvalidChecks,
    Inconclusive,
}

impl Status {
    pub fn exit(&self) -> u8 {
        match self {
            Self::Verified => 0,
            Self::Unsplittable => 1,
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

    pub fn search(&mut self, builder: &Builder, options: &Options) -> Result<Outcome> {
        let checks = &options.checks;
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
                    return Ok(Outcome::failure(
                        Status::InvalidChecks,
                        format!("{name}: {reason}"),
                    ));
                }
                Verdict::Stop(reason) => {
                    return Ok(Outcome::failure(
                        Status::Inconclusive,
                        format!("{name}: {reason}"),
                    ));
                }
            }
        }
        for units in candidates(builder.diff.unit_count) {
            if self.trials.len() >= options.budget.get() {
                return Ok(Outcome::failure(
                    Status::Inconclusive,
                    "candidate budget exhausted",
                ));
            }
            match self.attempt(builder, checks, &units)? {
                Verdict::Pass => {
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
