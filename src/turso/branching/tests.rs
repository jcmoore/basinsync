//! Branches of Flows, of each other too, beside commits, compactions and restarts,
//! against a model that only ever scans.
use super::{super::deep::World, *};
use crate::{cleanup, compaction as rounds, event, timeline::State};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

const LATER: &str = "9999-01-01T00:00:00Z";
const FLOWS: usize = 6;
fn name(n: usize) -> String {
    format!("f{n}")
}
fn viewpoint(n: usize) -> Viewpoint {
    Viewpoint::parse(&n.to_string()).unwrap()
}

#[derive(Clone, Debug)]
enum Step {
    /// Commit markers in one batch that cover these many events.
    Commit(usize, Vec<u8>),
    /// Whether what is asked for, or what is found instead, is in a BulkOrder.
    Branch {
        destination: usize,
        source: usize,
        milestone: Option<u8>,
        found: Option<u8>,
    },
    Compact(usize, usize),
    /// Take the next steps of a Flow's rounds.
    Round(usize, usize),
    Restart,
}

#[derive(Clone, Debug, Default)]
struct Flow {
    covers: Vec<u8>,
    /// The source, the Viewpoint of its marker, and the Milestone.
    origin: Option<(usize, usize, u8)>,
    asked: usize,
    begun: usize,
    finished: usize,
}
impl Flow {
    /// Only its first marker ends a branch's lock.
    fn locked(&self) -> bool {
        self.origin.is_some() && self.covers.is_empty()
    }
}
struct Model {
    world: World,
    flows: BTreeMap<usize, Flow>,
}
impl Model {
    fn locks(&self, source: usize) -> Vec<(usize, usize, u8)> {
        let locks = self.flows.iter().filter(|(_, flow)| flow.locked());
        let locks = locks.map(|(&id, flow)| (flow.origin.unwrap(), id));
        let locks = locks.filter(|((from, ..), _)| *from == source);
        let mut locks: Vec<_> = locks.map(|((_, vp, m), id)| (vp, id, m)).collect();
        locks.sort();
        locks
    }
    fn goal(&self, id: usize) -> usize {
        let lowest = self.locks(id).first().map(|(vp, ..)| *vp);
        self.flows[&id].asked.min(lowest.unwrap_or(usize::MAX))
    }
    fn commit(&mut self, id: usize, covers: &[u8]) -> Result<()> {
        // A branch exists before it has a marker.
        let new = Flow::default();
        let Some(flow) = self.flows.get(&id).or((id < 2).then_some(&new)) else {
            return Ok(());
        };
        let before = flow.covers.last().copied().unwrap_or(0);
        let first = flow.origin.is_some() && flow.covers.is_empty();
        let allowed = before <= covers[0] && covers.is_sorted() && (!first || covers[0] == 0);
        let next = flow.covers.len() + 1;
        let commands = covers.iter().enumerate().map(|(n, covers)| {
            let marker = event::Marker {
                covers: covers.to_string(),
                context: Default::default(),
                edges: Default::default(),
                verified: Default::default(),
                viewpoint: viewpoint(next + n).decimal(),
                sha384: event::digest(&[]),
                blob: vec![],
            };
            event::FlowCommand {
                markers: [(name(id), marker)].into(),
            }
        });
        let prefix = self.world.writer.prefix();
        match self.world.writer.prepare(commands.collect()) {
            Ok(prepared) => {
                assert!(allowed, "{id} {covers:?}");
                self.world.apply(prepared)?;
                let flow = self.flows.entry(id).or_default();
                flow.covers.extend(covers);
            }
            Err(error) => {
                assert!(!allowed, "{error:#}");
                assert_eq!(self.world.writer.prefix(), prefix);
            }
        }
        Ok(())
    }
    /// The last marker that covers no more than that.
    fn base(&self, source: &Flow, milestone: u8) -> usize {
        if source.covers.is_empty() && source.origin.is_some() {
            return 1;
        }
        source
            .covers
            .iter()
            .take_while(|covers| **covers <= milestone)
            .count()
    }
    fn branch(
        &mut self,
        (destination, source): (usize, usize),
        milestone: Option<u8>,
        found: Option<u8>,
    ) -> Result<()> {
        // Only events that a Flow has are ever found.
        let found = match milestone {
            Some(_) => milestone.filter(|_| found.is_some()),
            None => found,
        };
        let command = Command {
            destination: name(destination),
            source: name(source),
            milestone: milestone.map(Into::into),
            found: found.map(Into::into),
            at: cleanup::now()?,
        };
        let expected = if self.flows.contains_key(&destination) {
            Err(Refusal::Exists)
        } else if let Some(from) = self.flows.get(&source) {
            let last = from.covers.last().copied();
            let milestone = milestone.unwrap_or(last.max(found).unwrap_or(0));
            let base = self.base(from, milestone);
            let covers = if base == 0 {
                0
            } else {
                from.covers.get(base - 1).copied().unwrap_or(0)
            };
            if base < from.begun {
                Err(Refusal::Compacted)
            } else if covers != milestone && found != Some(milestone) {
                Err(Refusal::NoMilestone)
            } else {
                Ok((source, base, milestone))
            }
        } else {
            Err(Refusal::NoSource)
        };
        match self.world.writer.prepare_branch(&command)? {
            Ok((prepared, _)) => {
                let flow = Flow {
                    origin: Some(expected.unwrap()),
                    ..Default::default()
                };
                self.flows.insert(destination, flow);
                self.world.apply(prepared)
            }
            Err(refusal) => {
                assert_eq!(expected, Err(refusal), "{command:?}");
                Ok(())
            }
        }
    }
    fn compaction(&mut self, id: usize, step: rounds::Step) -> Result<bool> {
        let command = rounds::Command {
            flow: name(id),
            step,
            at: cleanup::now()?,
            edge_limit: 8,
        };
        let prepared = self.world.writer.prepare_compaction(&command)?;
        let applied = prepared.is_some();
        if let Some(prepared) = prepared {
            self.world.apply(prepared)?;
        }
        Ok(applied)
    }
    fn compact(&mut self, id: usize, asked: usize) -> Result<()> {
        let count = self.flows.get(&id).map_or(0, |flow| flow.covers.len());
        if count == 0 {
            return Ok(());
        }
        let asked = 1 + asked % count;
        let step = rounds::Step::Ask {
            viewpoint: viewpoint(asked),
            recheck: LATER.into(),
        };
        if self.compaction(id, step)? {
            self.flows.get_mut(&id).unwrap().asked = asked;
        }
        Ok(())
    }
    /// When a Flow's task is due, or `None` while it waits, if it has one.
    fn task(&self, id: usize) -> Result<Option<Option<String>>> {
        let sql = "SELECT coalesce(prioritized,'') FROM compaction_tasks WHERE flow=?1";
        let found = strings(self.world.db().connection(), sql, &[&name(id)])?;
        Ok(found
            .into_iter()
            .next()
            .map(|due| Some(due).filter(|due| !due.is_empty())))
    }
    /// Take whatever step applies, and tell whether any did.
    fn round(&mut self, id: usize) -> Result<bool> {
        if !self.flows.contains_key(&id) {
            return Ok(false);
        }
        let goal = self.goal(id);
        let begin = rounds::Step::Begin {
            viewpoint: viewpoint(goal),
            strength: None,
        };
        // One that passes a lock, or stops short, is not taken.
        for other in [goal + 1, goal.saturating_sub(1)] {
            let viewpoint = viewpoint(other);
            let strength = None;
            assert!(
                other == goal
                    || !self.compaction(
                        id,
                        rounds::Step::Begin {
                            viewpoint,
                            strength
                        }
                    )?
            );
        }
        if self.compaction(id, begin)? {
            self.flows.get_mut(&id).unwrap().begun = goal;
            return Ok(true);
        }
        let through = viewpoint(self.flows[&id].begun.saturating_sub(1));
        let recheck = LATER.into();
        if self.compaction(id, rounds::Step::Markers { through })? {
            return Ok(true);
        }
        if self.compaction(id, rounds::Step::Finish { recheck })? {
            let flow = self.flows.get_mut(&id).unwrap();
            flow.finished = flow.begun;
            return Ok(true);
        }
        let Some(Some(prioritized)) = self.task(id)? else {
            return Ok(false);
        };
        let waits = rounds::Step::Wait {
            prioritized: prioritized.clone(),
        };
        if self.compaction(id, waits)? {
            assert_eq!(self.task(id)?, Some(None));
            return Ok(true);
        }
        if self.compaction(id, rounds::Step::Forget { prioritized })? {
            let flow = self.flows.get_mut(&id).unwrap();
            flow.asked = flow.finished;
            return Ok(true);
        }
        Ok(false)
    }
    fn step(&mut self, step: Step) -> Result<()> {
        match step {
            Step::Commit(id, covers) => self.commit(id, &covers)?,
            Step::Branch {
                destination,
                source,
                milestone,
                found,
            } => self.branch((destination, source), milestone, found)?,
            Step::Compact(id, asked) => self.compact(id, asked)?,
            Step::Round(id, steps) => {
                if self.world.snapshot.is_some() {
                    self.world.settle()?;
                    for _ in 0..steps {
                        self.round(id)?;
                        self.check()?;
                    }
                }
            }
            Step::Restart => self.world.restart()?,
        }
        self.check()
    }

    /// Follow a branch without a marker to what it was made from, as a client does.
    fn read(state: &State, branch: &str) -> Result<()> {
        let mut branch = branch.to_owned();
        while state.latest(&branch)?.is_none() {
            let Some(origin) = state.origin(&branch)? else {
                return Ok(());
            };
            let source = &origin.source;
            let compacted = state.compaction(source)?.viewpoint;
            assert!(origin.locked && compacted <= origin.viewpoint, "{branch}");
            if origin.viewpoint.is_none() || state.latest(source)?.is_some() {
                let marker = state.location(source, &origin.viewpoint)?;
                assert_eq!(marker.is_none(), origin.viewpoint.is_none());
                assert!(marker.is_none_or(|marker| marker.covers <= origin.milestone));
                return Ok(());
            }
            branch = origin.source;
        }
        Ok(())
    }
    fn check(&self) -> Result<()> {
        if self.world.snapshot.is_none() {
            return Ok(());
        }
        let state = &self.world.replay;
        let now = cleanup::now()?;
        let due = compaction::due(self.world.db().connection(), &now, 99, |_| true)?;
        let due: BTreeSet<_> = due.into_iter().map(|task| task.flow).collect();
        for (&id, flow) in &self.flows {
            let named = name(id);
            let origin = flow.origin.map(|(source, vp, milestone)| Origin {
                source: name(source),
                viewpoint: viewpoint(vp),
                milestone: milestone.into(),
                locked: flow.locked(),
            });
            assert_eq!(state.origin(&named)?, origin);
            if flow.locked() {
                Self::read(state, &named)?;
            }

            let (mut found, mut after) = (vec![], None::<String>);
            loop {
                let page = state.branch_locks(&named, after.as_deref(), 2)?;
                assert!(page.found.len() == 2 || page.next.is_none());
                found.extend(page.found);
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            let found: Vec<_> = (found.into_iter())
                .map(|lock| (lock.viewpoint, lock.destination, lock.milestone))
                .collect();
            let locks = self.locks(id).into_iter();
            let locks: Vec<_> = locks
                .map(|(vp, id, m)| (viewpoint(vp), name(id), m.into()))
                .collect();
            assert_eq!(found, locks);

            let progress = state.compaction(&named)?;
            let expected = rounds::Progress {
                requested: viewpoint(flow.asked),
                viewpoint: viewpoint(flow.begun),
                finished: viewpoint(flow.finished),
                locked: self.locks(id).first().map(|(vp, ..)| viewpoint(*vp)),
            };
            assert_eq!(progress, expected);
            // Whatever can go on is due, and nothing waits but for a lock.
            let ready = flow.begun != flow.finished || self.goal(id) > flow.finished;
            assert!(!ready || due.contains(&named), "{named} sleeps");
            if self.task(id)? == Some(None) {
                assert!(!ready && flow.asked > flow.finished, "{named} waits");
            }

            let peers = self.flows.iter().filter(|(peer, other)| {
                let point = |flow: &Flow| flow.origin.map(|(source, _, m)| (source, m));
                **peer != id
                    && other.origin.is_some()
                    && point(other) == point(flow)
                    && !other.covers.is_empty()
                    && other.begun <= 1
            });
            let peers: Vec<_> = peers
                .map(|(id, _)| name(*id))
                .filter(|id| id != "f3")
                .collect();
            let (mut found, mut after) = (vec![], None::<String>);
            loop {
                let page = state.peers(&named, after.as_deref(), 2, |id| id != "f3")?;
                found.extend(page.found);
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            assert_eq!(found, peers);
        }
        Ok(())
    }
    /// Once every branch has a marker, every round that was asked for ends.
    fn finish(mut self) -> Result<()> {
        if self.world.snapshot.is_none() {
            return Ok(());
        }
        for id in 0..FLOWS {
            if self.flows.get(&id).is_some_and(Flow::locked) {
                self.commit(id, &[0])?;
                self.check()?;
            }
        }
        self.world.settle()?;
        for id in self.flows.keys().copied().collect::<Vec<_>>() {
            for left in (0..100).rev() {
                if !self.round(id)? {
                    break;
                }
                assert!(left > 0, "rounds never end");
            }
            let flow = &self.flows[&id];
            assert_eq!((flow.asked, self.task(id)?), (flow.finished, None));
        }
        self.check()
    }
}

fn steps() -> impl Strategy<Value = Step> {
    let commit = (0..FLOWS, prop::collection::vec(0..6u8, 1..4)).prop_map(|(id, mut covers)| {
        // Most are in order.
        if covers[0] % 5 > 0 {
            covers.sort();
        }
        Step::Commit(id, covers)
    });
    let zeros = (2..FLOWS).prop_map(|id| Step::Commit(id, vec![0]));
    let numbers = || prop::option::weighted(0.8, 0..7u8);
    let branch = (2..FLOWS, 0..FLOWS, numbers(), numbers());
    let branch = branch.prop_map(|(destination, source, milestone, found)| Step::Branch {
        destination,
        source,
        milestone,
        found,
    });
    prop_oneof![
        5 => commit,
        2 => zeros,
        8 => branch,
        3 => (0..FLOWS, 0..8usize).prop_map(|(id, asked)| Step::Compact(id, asked)),
        5 => (0..FLOWS, 1..5usize).prop_map(|(id, steps)| Step::Round(id, steps)),
        1 => Just(Step::Restart),
    ]
}
/// The beginning of a case, most of which lead to where what follows matters most.
fn opening() -> impl Strategy<Value = Vec<Step>> {
    let branch = |destination, source, milestone| Step::Branch {
        destination,
        source,
        milestone,
        found: milestone,
    };
    // A round stops at a lock, which goes at any point in it.
    let steps = prop_oneof![2 => Just(2), 1 => 1..6usize];
    let held = (1..3u8, steps).prop_map(move |(milestone, steps)| {
        let last = Step::Commit(2, vec![0]);
        let branch = branch(2, 0, Some(milestone));
        vec![branch, Step::Compact(0, 2), Step::Round(0, steps), last]
    });
    // A branch is asked for while a round is under way.
    let late = (0..4u8, 1..4usize).prop_map(move |(milestone, steps)| {
        let round = Step::Round(0, steps);
        vec![Step::Compact(0, 2), round, branch(2, 0, Some(milestone))]
    });
    // Any of some branches of branches is the first to have a marker.
    let chain = (2..4usize, 2..5usize, 2..6usize).prop_map(move |(third, fourth, marked)| {
        let branches = [(2, 0), (3, 2), (4, third), (5, fourth)];
        let branches = branches.map(|(destination, source)| branch(destination, source, None));
        let marker = Step::Commit(marked, vec![0]);
        branches.into_iter().chain([marker]).collect()
    });
    prop_oneof![1 => Just(vec![]), 2 => held, 1 => late, 1 => chain]
}
proptest! {
    #![proptest_config(ProptestConfig::with_cases(std::env::var("PROPTEST_CASES").ok().and_then(|c| c.parse().ok()).unwrap_or(24)))]
    /// A branch without a marker can be read, whatever is compacted, as only its first marker
    /// ends its lock. A compaction goes as far as locks allow, and on once they are gone.
    #[test]
    fn locks_keep_what_branches_were_made_from(
        opening in opening(),
        steps in prop::collection::vec(steps(), 1..40),
    ) {
        let run = || {
            let mut model = Model { world: World::new(), flows: BTreeMap::new() };
            // Two that are no branches, one of which has a history.
            model.step(Step::Commit(0, vec![1, 3, 3]))?;
            model.step(Step::Commit(1, vec![2]))?;
            for step in opening.into_iter().chain(steps) {
                model.step(step)?;
            }
            model.finish()
        };
        run().unwrap();
    }
}
