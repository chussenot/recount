//! Work, wait and unattributed time along one critical path.
//!
//! Every figure is a union of intervals clipped to the path's own span, so two
//! steps that overlap are counted once, and an instant is work, or wait, or
//! unattributed, never two of them. Work wins over wait: an instant inside a
//! step's own activity is work even if another step was waiting then. Wait is
//! only what a record supports: a lease wait (both ends in the ledger), or a
//! step whose work was released and not yet merged. Whatever no record
//! explains stays unattributed; a gap is never read as idle.

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::figure::{Figure, Kind};
use super::{CriticalPath, Interval, Run};

/// One step's timings, whatever the path was built from. `None` is unknown.
#[derive(Debug, Clone, Copy, Default)]
pub struct Step {
    /// When everything it depends on was available.
    pub ready: Option<DateTime<Utc>>,
    /// Its first observed activity.
    pub start: Option<DateTime<Utc>>,
    /// Its last observed activity of its own (the last release).
    pub work_end: Option<DateTime<Utc>>,
    /// When its work landed.
    pub available: Option<DateTime<Utc>>,
}

impl Step {
    fn end(&self) -> Option<DateTime<Utc>> {
        self.available.or(self.work_end)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Accounting {
    /// Earliest step start → latest step end (landing, else last activity).
    pub duration: Figure,
    /// Union of every step's first → last observed activity.
    pub work: Figure,
    /// Union of evidenced waits, less any instant already counted as work.
    pub wait: Figure,
    /// duration − work − wait.
    pub unattributed: Figure,
    /// Σ first activity − ready, over the steps that have both.
    pub start_delay: Figure,
    /// Σ landing − last release, over the steps that have both.
    pub merge_delay: Figure,
}

fn ms(a: DateTime<Utc>, b: DateTime<Utc>) -> i64 {
    (b - a).num_milliseconds()
}

fn secs(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

/// Length of the union of `v`, each interval clipped to `[lo, hi]`.
fn covered_ms(v: &[Interval], lo: DateTime<Utc>, hi: DateTime<Utc>) -> i64 {
    let clipped: Vec<Interval> = v
        .iter()
        .map(|(a, b)| ((*a).max(lo), (*b).min(hi)))
        .filter(|(a, b)| b > a)
        .collect();
    super::union(clipped).iter().map(|(a, b)| ms(*a, *b)).sum()
}

/// `kind` is the weakest evidence behind the path itself (an estimated path
/// makes every figure on it estimated); `waits` are the lease waits of the
/// path's own agents.
pub fn account(
    steps: &[Step],
    waits: &[Interval],
    kind: Kind,
    sources: &[&'static str],
) -> Accounting {
    let n = steps.len();
    let pop = "steps on the critical path";
    let fig = |v: Option<i64>| Figure::seconds(v.map(secs), kind, sources);

    let timed = steps
        .iter()
        .filter(|s| s.start.is_some() && s.end().is_some())
        .count();
    let span = (n > 0 && timed == n).then(|| {
        let lo = steps.iter().filter_map(|s| s.start).min().unwrap();
        let hi = steps.iter().filter_map(Step::end).max().unwrap();
        (lo, hi.max(lo))
    });
    let missing = "a step lacks its first activity or its end, so the path's span is unknown";

    let work_iv: Vec<Interval> = steps
        .iter()
        .filter_map(|s| s.start.zip(s.work_end))
        .collect();
    let mut evidenced: Vec<Interval> = waits.to_vec();
    evidenced.extend(steps.iter().filter_map(|s| s.work_end.zip(s.available)));
    let mut both = work_iv.clone();
    both.extend(evidenced.iter().copied());

    let (duration, work, wait, unattributed) = match span {
        Some((lo, hi)) => {
            let w = covered_ms(&work_iv, lo, hi);
            let any = covered_ms(&both, lo, hi);
            (
                Some(ms(lo, hi)),
                Some(w),
                Some(any - w),
                Some(ms(lo, hi) - any),
            )
        }
        None => (None, None, None, None),
    };
    let worked = steps
        .iter()
        .filter(|s| s.start.zip(s.work_end).is_some())
        .count();

    let delays = |f: fn(&Step) -> Option<Interval>| {
        let v: Vec<i64> = steps.iter().filter_map(f).map(|(a, b)| ms(a, b)).collect();
        let early = v.iter().filter(|d| **d < 0).count();
        let total = (!v.is_empty()).then(|| v.iter().map(|d| (*d).max(0)).sum());
        (total, v.len(), early)
    };
    let (start_total, start_n, early) = delays(|s| s.ready.zip(s.start));
    let (merge_total, merge_n, _) = delays(|s| s.work_end.zip(s.available));

    Accounting {
        duration: fig(duration).covering(timed, n, pop).limited_if(span.is_none(), missing),
        work: fig(work)
            .covering(worked, n, pop)
            .limited("bounds of each step's observed activity (first row to last release), not continuous work: an agent may have worked before its first row")
            .limited_if(span.is_none(), missing),
        wait: fig(wait)
            .covering(timed, n, pop)
            .limited("only lease waits and released-but-not-merged intervals count as evidence; any other wait is in unattributed")
            .limited_if(merge_n > 0, "released-but-not-merged includes the merge verification run (the integrator's work) and anything the worker did after its last release")
            .limited_if(span.is_none(), missing),
        unattributed: fig(unattributed)
            .covering(timed, n, pop)
            .limited("time no record explains: agent start-up, reading before the first lease, model time; never read as idle")
            .limited_if(span.is_none(), missing),
        start_delay: fig(start_total)
            .covering(start_n, n, pop)
            .limited("not a dispatch delay: nothing records when the agent was started; this time is inside unattributed unless a record covers it")
            .limited_if(start_n < n, "a step with no recorded dependency has no ready time")
            .limited_if(early > 0, format!("{early} step(s) started before their dependencies landed; counted as 0")),
        merge_delay: fig(merge_total)
            .covering(merge_n, n, pop)
            .limited("last release → landing; counted inside wait")
            .limited_if(merge_n < n, "a step without a release and a landing has no merge delay"),
    }
}

/// Where a run has no lease-wait path, take the plan's bead path instead,
/// provided every bead on it started and landed inside the run. The path is
/// reconstructed from the plan's dependency edges, not recorded by the run,
/// and says so in `basis` and `note`.
pub fn adopt_plan_path(
    runs: &mut [Run],
    plan: Option<&super::plan::PlanReport>,
    waits: &[super::ledger::Wait],
) {
    for run in runs.iter_mut().filter(|r| r.critical_path.basis.is_none()) {
        let Some(p) = plan.filter(|p| p.critical_path.len() > 1) else {
            if !run.critical_path.chain.is_empty() {
                run.critical_path
                    .note
                    .push_str("; no plan path with two or more beads to fall back on");
            }
            continue;
        };
        let inside = |t: Option<DateTime<Utc>>| t.is_some_and(|t| t >= run.start && t <= run.end);
        if !p
            .critical_path
            .iter()
            .all(|s| inside(s.start) && inside(s.available))
        {
            run.critical_path
                .note
                .push_str("; the plan's bead path does not lie inside this run, so it is not used");
            continue;
        }
        let rows: Vec<&super::plan::BeadRow> = p
            .critical_path
            .iter()
            .filter_map(|s| p.beads.iter().find(|b| b.bead == s.bead))
            .collect();
        let steps: Vec<Step> = rows
            .iter()
            .map(|b| Step {
                ready: b.ready,
                start: b.start,
                work_end: b.last_release,
                available: b.available,
            })
            .collect();
        let own: Vec<Interval> = waits
            .iter()
            .filter(|w| {
                rows.iter().any(|b| {
                    b.agents.contains(&w.waiter)
                        && b.start
                            .zip(b.last_release)
                            .is_some_and(|(s, e)| w.start >= s && w.start <= e)
                })
            })
            .map(|w| (w.start, w.end))
            .collect();
        run.critical_path = CriticalPath {
            status: "estimated",
            basis: Some("plan-edges"),
            chain: rows
                .iter()
                .map(|b| b.agents.first().cloned().unwrap_or_default())
                .collect(),
            beads: rows.iter().map(|b| b.bead.clone()).collect(),
            accounting: Some(account(
                &steps,
                &own,
                Kind::Estimated,
                &["ledger", "plan.json", "merged-row"],
            )),
            note: "reconstructed from the plan's dependency edges, not recorded by the run: no \
                   lease wait chains into the last finisher. It assumes the plan's edges were the \
                   real dependencies, and a cap on concurrent agents is invisible to it"
                .into(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_ts;

    fn t(m: u32, s: u32) -> DateTime<Utc> {
        parse_ts(&format!("2026-12-10T22:{m:02}:{s:02}Z")).unwrap()
    }
    fn step(
        ready: Option<(u32, u32)>,
        start: (u32, u32),
        end: (u32, u32),
        avail: Option<(u32, u32)>,
    ) -> Step {
        Step {
            ready: ready.map(|(m, s)| t(m, s)),
            start: Some(t(start.0, start.1)),
            work_end: Some(t(end.0, end.1)),
            available: avail.map(|(m, s)| t(m, s)),
        }
    }
    fn v(f: &Figure) -> Option<f64> {
        f.value.as_ref().and_then(|n| n.as_f64())
    }
    fn sums_to_duration(a: &Accounting) {
        assert_eq!(
            v(&a.work).unwrap() + v(&a.wait).unwrap() + v(&a.unattributed).unwrap(),
            v(&a.duration).unwrap(),
            "every instant is work, wait or unattributed exactly once"
        );
    }

    #[test]
    fn a_chain_with_no_waits_splits_into_work_merge_wait_and_unattributed() {
        // A: 0:00→1:00 work, merged 1:20. B ready 1:20, starts 1:30 → 3:00, merged 3:10.
        let s = [
            step(None, (0, 0), (1, 0), Some((1, 20))),
            step(Some((1, 20)), (1, 30), (3, 0), Some((3, 10))),
        ];
        let a = account(&s, &[], Kind::Estimated, &["ledger", "plan.json"]);
        assert_eq!(v(&a.duration), Some(190.0));
        assert_eq!(v(&a.work), Some(60.0 + 90.0));
        assert_eq!(v(&a.wait), Some(20.0 + 10.0), "the two merge delays");
        assert_eq!(
            v(&a.unattributed),
            Some(10.0),
            "B's start delay, which no record explains"
        );
        assert_eq!(v(&a.start_delay), Some(10.0));
        assert_eq!(v(&a.merge_delay), Some(30.0));
        assert_eq!(a.work.kind, Kind::Estimated);
        assert_eq!(a.work.sources, ["ledger", "plan.json"]);
        sums_to_duration(&a);
    }

    #[test]
    fn a_lease_wait_counts_as_wait_only_outside_work() {
        // One step, 0:00→2:00; a lease wait 1:30→2:30 overlaps its work by 30 s.
        let s = [step(None, (0, 0), (2, 0), Some((3, 0)))];
        let a = account(&s, &[(t(1, 30), t(2, 30))], Kind::Derived, &["ledger"]);
        assert_eq!(v(&a.work), Some(120.0));
        assert_eq!(
            v(&a.wait),
            Some(60.0),
            "2:00→3:00 once, though the lease wait and the merge delay overlap"
        );
        assert_eq!(v(&a.unattributed), Some(0.0));
        sums_to_duration(&a);
    }

    #[test]
    fn independent_overlapping_steps_are_not_double_counted() {
        // Two steps in parallel, 0:00→2:00 and 1:00→3:00: work is 3 minutes, not 4.
        let s = [
            step(None, (0, 0), (2, 0), None),
            step(None, (1, 0), (3, 0), None),
        ];
        let a = account(&s, &[], Kind::Estimated, &["ledger"]);
        assert_eq!(v(&a.duration), Some(180.0));
        assert_eq!(v(&a.work), Some(180.0));
        assert_eq!(v(&a.wait), Some(0.0));
        assert_eq!(
            v(&a.merge_delay),
            None,
            "no landing recorded: unknown, not zero"
        );
        sums_to_duration(&a);
    }

    #[test]
    fn a_successor_that_starts_before_its_predecessor_lands_is_not_counted_twice() {
        // A works 0:00→2:00, lands 2:40; B starts at 2:20 (early) and works to 4:00.
        let s = [
            step(None, (0, 0), (2, 0), Some((2, 40))),
            step(Some((2, 40)), (2, 20), (4, 0), Some((4, 0))),
        ];
        let a = account(&s, &[], Kind::Estimated, &["ledger"]);
        assert_eq!(v(&a.work), Some(120.0 + 100.0));
        assert_eq!(
            v(&a.wait),
            Some(20.0),
            "only A's 2:00→2:20 is wait; 2:20→2:40 is B's work"
        );
        assert_eq!(v(&a.start_delay), Some(0.0));
        assert!(a
            .start_delay
            .limitations
            .iter()
            .any(|l| l.contains("before their dependencies")));
        sums_to_duration(&a);
    }

    #[test]
    fn a_gap_between_steps_stays_unattributed_not_idle() {
        // A lands at 1:00; B's first row is at 5:00: four minutes nothing explains.
        let s = [
            step(None, (0, 0), (1, 0), Some((1, 0))),
            step(Some((1, 0)), (5, 0), (6, 0), Some((6, 0))),
        ];
        let a = account(&s, &[], Kind::Estimated, &["ledger"]);
        assert_eq!(v(&a.unattributed), Some(240.0));
        assert_eq!(v(&a.wait), Some(0.0));
        assert_eq!(
            v(&a.start_delay),
            Some(240.0),
            "reported apart, and still unattributed"
        );
        sums_to_duration(&a);
    }

    #[test]
    fn missing_timings_give_null_with_a_reason_never_zero() {
        let s = [
            step(None, (0, 0), (1, 0), Some((1, 10))),
            Step {
                ready: Some(t(1, 10)),
                ..Default::default()
            },
        ];
        let a = account(&s, &[], Kind::Estimated, &["ledger"]);
        for f in [&a.duration, &a.work, &a.wait, &a.unattributed] {
            assert_eq!(v(f), None);
            assert!(f.limitations.iter().any(|l| l.contains("span is unknown")));
        }
        assert_eq!(a.duration.coverage.as_ref().unwrap().observed, 1);
        assert_eq!(
            v(&a.merge_delay),
            Some(10.0),
            "known for the step that has it"
        );
        assert_eq!(v(&a.start_delay), None);
        assert_eq!(
            v(&account(&[], &[], Kind::Estimated, &["ledger"]).duration),
            None
        );
    }
}
