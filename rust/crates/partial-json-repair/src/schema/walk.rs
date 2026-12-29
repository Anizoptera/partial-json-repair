//! The walk every schema read shares: where a value departs from the shape, which union branch it
//! fits, and the nodes that apply at a position (TypeScript `walkOf`, `src/schema.ts`).
//!
//! Values and schemas nest as deep as the caller likes and a union test checks a whole subtree, so
//! nothing here recurses: one task stack drives both, because a host stack frame per level aborts
//! the process on deep input. A branch verdict is cached per (branch, container) for one walk: the
//! value does not move while a walk reads it, so a container's address names one position, and with
//! it one cut state (a caller that moves containers calls `forget`). Without the cache `members` re-tested a union at every level, re-checking the
//! subtree below each time: O(depth²) on nested unions. Path steps are linked and borrow their keys,
//! so a step costs O(1); an owned path is built only for a reported departure, and a union trial,
//! which only asks whether anything departs, counts departures and records no path at all.

use super::fit::Fitting;
use super::{
    AzaJsonDeparture, AzaJsonDepartureKind, AzaJsonSchema, Checks, Node, Open, below_index,
    below_key, is_prefix_of_any, same, type_bits,
};
use crate::report::{AzaJsonPathStep, AzaJsonSourcePath};
use crate::value::{AzaJson, AzaJsonObject, AzaJsonString};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

#[derive(Clone)]
enum Step<'v> {
    Key(AzaJsonString<'v>),
    Index(usize),
}

/// One run's output: the caller's departures, and the linked path steps they are built from. Local
/// to a run, so a walk holds no borrow of the value between runs and can outlive a change to it.
struct Out<'v, 'o> {
    issues: &'o mut Vec<AzaJsonDeparture>,
    steps: Vec<(Option<usize>, Step<'v>)>,
}

/// Where a check reports: the caller's departure list (`None`), or a union trial's counter.
type Sink = Option<usize>;

enum Task<'s, 'o, 'v> {
    Visit {
        node: usize,
        value: AzaJson<'v>,
        path: Option<usize>,
        open: Open<'o>,
        sink: Sink,
    },
    Union(Union<'s, 'o, 'v>),
}

/// A node's union test, run after its other checks: `anyOf`, then `oneOf`, a branch at a time.
struct Union<'s, 'o, 'v> {
    checks: &'s Checks,
    value: AzaJson<'v>,
    path: Option<usize>,
    open: Open<'o>,
    sink: Sink,
    one: bool,
    next: usize,
    fit: usize,
    /// The counter of the branch being tried; `None` between trials.
    trial: Option<usize>,
}

/// Walks against one schema. Verdicts are keyed by container address, so they stay valid only
/// while no container moves: a caller that changes the value calls `forget` after any change that
/// can move a container, and every other read reuses what earlier runs learned.
pub(super) struct Walk<'s> {
    schema: &'s AzaJsonSchema,
    /// What the switched-on `schema-*` repairs would fix, so a branch is chosen by what the value
    /// fits after them (`fit.rs`); partials and departures pass none.
    forgive: Option<Fitting>,
    verdicts: BTreeMap<(usize, usize), bool>,
    trials: Vec<usize>,
}

impl AzaJsonSchema {
    /// The nodes that apply at `node`: itself, what `$ref` and `allOf` add, and the branch `choose`
    /// picks of each `anyOf` and `oneOf`. Finite because compile cuts loops.
    fn composed<'s>(
        &'s self,
        node: usize,
        mut choose: impl FnMut(&'s [usize]) -> Option<&'s usize>,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        let mut pending = alloc::vec![node];
        while let Some(at) = pending.pop() {
            if out.contains(&at) {
                continue;
            }
            out.push(at);
            let Some(checks) = self.checks(at) else {
                continue;
            };
            pending.extend(checks.reference);
            pending.extend(checks.all_of.iter().rev());
            for branches in [&checks.any_of, &checks.one_of] {
                pending.extend(choose(branches));
            }
        }
        out
    }

    /// The nodes that apply at `node` whatever its value holds, or `None` where the value decides.
    pub(super) fn always(&self, node: usize) -> Option<Vec<usize>> {
        let mut decides = false;
        let nodes = self.composed(node, |branches| {
            decides |= !branches.is_empty();
            None
        });
        (!decides).then_some(nodes)
    }
}

impl<'s> Walk<'s> {
    pub(super) const fn new(schema: &'s AzaJsonSchema, forgive: Option<Fitting>) -> Self {
        Self {
            schema,
            forgive,
            verdicts: BTreeMap::new(),
            trials: Vec::new(),
        }
    }

    /// Collects where `value` departs from the shape at `node` into `out`. `open` is the rest of
    /// the cut path when `value` is still being written, `None` when the input finished it.
    pub(super) fn check<'v, 'o>(
        &mut self,
        node: usize,
        value: AzaJson<'v>,
        open: Open<'o>,
        out: &mut Vec<AzaJsonDeparture>,
    ) {
        let task = Task::Visit {
            node,
            value,
            path: None,
            open,
            sink: None,
        };
        self.run(task, out);
    }

    /// The nodes that apply to `value` at `node`: itself, what `$ref` and `allOf` add, and for
    /// `anyOf`/`oneOf` the first branch the value can still fit. Finite because compile cuts loops.
    pub(super) fn members<'v, 'o>(
        &mut self,
        node: usize,
        value: AzaJson<'v>,
        open: Open<'o>,
    ) -> Vec<usize> {
        self.schema.composed(node, |branches| {
            (branches.iter()).find(|&&branch| self.fits(branch, value.clone(), open))
        })
    }

    /// Whether `value` fits `branch`, from the cache when this walk tried that pair before.
    fn fits<'v, 'o>(&mut self, branch: usize, value: AzaJson<'v>, open: Open<'o>) -> bool {
        if let Some(fit) = self.known(branch, &value) {
            return fit;
        }
        let trial = self.open_trial();
        let task = Task::Visit {
            node: branch,
            value: value.clone(),
            path: None,
            open,
            sink: Some(trial),
        };
        self.run(task, &mut Vec::new());
        let fit = self.close_trial(trial);
        self.learn(branch, &value, fit);
        fit
    }

    fn run<'v, 'o>(&mut self, task: Task<'s, 'o, 'v>, issues: &mut Vec<AzaJsonDeparture>) {
        let out = &mut Out {
            issues,
            steps: Vec::new(),
        };
        let mut stack = alloc::vec![task];
        while let Some(task) = stack.pop() {
            match task {
                Task::Visit {
                    node,
                    value,
                    path,
                    open,
                    sink,
                } => self.visit(node, value, path, open, sink, &mut stack, out),
                Task::Union(union) => self.decide(union, &mut stack, out),
            }
        }
    }

    /// Checks `value` at `node`, then queues what looks below it, in the order it reports.
    #[expect(
        clippy::too_many_arguments,
        reason = "one task's fields plus the walk's two outputs"
    )]
    fn visit<'v, 'o>(
        &mut self,
        node: usize,
        value: AzaJson<'v>,
        path: Option<usize>,
        open: Open<'o>,
        sink: Sink,
        stack: &mut Vec<Task<'s, 'o, 'v>>,
        out: &mut Out<'v, '_>,
    ) {
        let schema = self.schema;
        let checks = match schema.nodes.get(node) {
            Some(Node::Bool(true)) | None => return,
            Some(Node::Bool(false)) => {
                return self.report(sink, path, AzaJsonDepartureKind::NotAllowed, out);
            }
            Some(Node::Checks(checks)) => checks,
        };
        if let Some(types) = checks.types
            && type_bits(&value) & types == 0
        {
            // A wrong type makes every other keyword here meaningless, so it is the one departure,
            // unless the switched-on cast would turn this string into the number wanted.
            let casts = self.forgive.is_some_and(|how| {
                how.number_cast
                    && matches!(&value, AzaJson::String(text)
                        if schema.cast(&[node], text, how.exact_numbers).is_some())
            });
            if !casts {
                self.report(sink, path, AzaJsonDepartureKind::Type, out);
            }
            return;
        }
        let at_cut = open.is_some_and(<[_]>::is_empty);
        if at_cut
            && !matches!(
                value,
                AzaJson::String(_) | AzaJson::Array(_) | AzaJson::Object(_)
            )
        {
            // A number the input ends inside may still gain digits, so nothing but its type is known.
            return;
        }
        if let Some(options) = &checks.enumeration
            && let AzaJson::Array(options) = options.root()
            && !options.iter().any(|option| same(&option, &value))
            && !(at_cut && is_prefix_of_any(&value, options.iter()))
        {
            self.report(sink, path, AzaJsonDepartureKind::Enum, out);
        }
        if let Some(constant) = &checks.constant
            && !same(&constant.root(), &value)
            && !(at_cut && is_prefix_of_any(&value, core::iter::once(constant.root())))
        {
            self.report(sink, path, AzaJsonDepartureKind::Const, out);
        }
        let mut later = Vec::new();
        match &value {
            AzaJson::Object(entries) => {
                self.object(checks, entries, path, open, sink, &mut later, out);
            }
            AzaJson::Array(items) => {
                for (at, item) in items.iter().enumerate() {
                    let Some(child) = checks.prefix.get(at).copied().or(checks.items) else {
                        continue;
                    };
                    later.push(Task::Visit {
                        node: child,
                        value: item,
                        path: step(out, path, sink, Step::Index(at)),
                        open: below_index(open, at),
                        sink,
                    });
                }
            }
            _ => {}
        }
        let same_value = |node| Task::Visit {
            node,
            value: value.clone(),
            path,
            open,
            sink,
        };
        later.extend(checks.reference.map(same_value));
        later.extend(checks.all_of.iter().map(|&branch| same_value(branch)));
        if !checks.any_of.is_empty() || !checks.one_of.is_empty() {
            later.push(Task::Union(Union {
                checks,
                value,
                path,
                open,
                sink,
                one: checks.any_of.is_empty(),
                next: 0,
                fit: 0,
                trial: None,
            }));
        }
        // Reversed onto the stack, so the first queued check runs (and reports) first.
        stack.extend(later.into_iter().rev());
    }

    /// An object's own departures (missing required members) and a visit per member that has a
    /// schema here.
    #[expect(
        clippy::too_many_arguments,
        reason = "one task's fields plus the walk's two outputs"
    )]
    fn object<'v, 'o>(
        &mut self,
        checks: &'s Checks,
        entries: &AzaJsonObject<'v>,
        path: Option<usize>,
        open: Open<'o>,
        sink: Sink,
        later: &mut Vec<Task<'s, 'o, 'v>>,
        out: &mut Out<'v, '_>,
    ) {
        // `forgive`: keys the alias repair would rename, so the field they fill is present, not
        // missing (TypeScript `Forgive`). Names both declared and required count once, or one
        // field would read as two ambiguous candidates.
        let mut renamed: Vec<(AzaJsonString<'_>, &AzaJsonString<'static>)> = Vec::new();
        if let Some(how) = self.forgive {
            let mut declared: Vec<(&AzaJsonString<'static>, Option<usize>)> = Vec::new();
            let names = checks
                .properties
                .iter()
                .map(|(name, _)| name)
                .chain(&checks.required);
            for name in names {
                if !declared.iter().any(|(known, _)| *known == name) {
                    declared.push((name, None));
                }
            }
            let spelled: Vec<bool> = declared
                .iter()
                .map(|(name, _)| {
                    entries
                        .members()
                        .any(|(key, _)| key.bytes() == name.bytes())
                })
                .collect();
            for (key, _) in entries.members() {
                if declared.iter().any(|(name, _)| key.bytes() == name.bytes()) {
                    continue;
                }
                if let Some((target, _)) = super::fit::alias(&key, &declared, &spelled, how) {
                    renamed.push((key, target));
                }
            }
        }
        if open.is_none() {
            for key in &checks.required {
                let filled = renamed
                    .iter()
                    .any(|(_, target)| target.bytes() == key.bytes());
                if !filled && !entries.members().any(|(k, _)| k.bytes() == key.bytes()) {
                    // The key is the schema's, so it is appended to the reported path, not linked.
                    if sink.is_none() {
                        let mut at = path_of(&out.steps, path);
                        at.push(AzaJsonPathStep::Key(key.clone()));
                        out.issues.push(AzaJsonDeparture {
                            path: at,
                            kind: AzaJsonDepartureKind::Missing,
                            value_index: 0,
                        });
                    } else {
                        self.report(sink, path, AzaJsonDepartureKind::Missing, out);
                    }
                }
            }
        }
        for (key, member) in entries.members() {
            let name = renamed
                .iter()
                .find(|(from, _)| from.bytes() == key.bytes())
                .map_or_else(|| key.clone(), |(_, target)| (*target).clone());
            let declared = checks
                .properties
                .iter()
                .find(|(known, _)| known.bytes() == name.bytes())
                .map(|(_, node)| *node);
            let Some(child) = declared.or(checks.additional) else {
                continue;
            };
            // An undeclared member of a closed object is what the extra-key repair drops.
            if declared.is_none()
                && self.forgive.is_some_and(|how| how.extra_key)
                && matches!(self.schema.nodes.get(child), Some(Node::Bool(false)))
            {
                continue;
            }
            later.push(Task::Visit {
                node: child,
                value: member,
                path: step(out, path, sink, Step::Key(key.clone())),
                open: below_key(open, &key),
                sink,
            });
        }
    }

    /// Advances a union test by cached verdicts until it needs a branch tried, or is decided.
    fn decide<'v, 'o>(
        &mut self,
        mut union: Union<'s, 'o, 'v>,
        stack: &mut Vec<Task<'s, 'o, 'v>>,
        out: &mut Out<'v, '_>,
    ) {
        loop {
            let checks = union.checks;
            let branches = if union.one {
                &checks.one_of
            } else {
                &checks.any_of
            };
            if !union.one && (union.fit > 0 || union.next == branches.len()) {
                if union.fit == 0 {
                    self.report(union.sink, union.path, AzaJsonDepartureKind::NoBranch, out);
                }
                union.one = true;
                union.next = 0;
                union.fit = 0;
                continue;
            }
            if union.one && (union.fit == 2 || union.next == branches.len()) {
                // While a value arrives, several branches may still fit; only the end decides.
                let kind = if branches.is_empty() {
                    None
                } else if union.fit == 0 {
                    Some(AzaJsonDepartureKind::NoBranch)
                } else if union.fit > 1 && union.open.is_none() {
                    Some(AzaJsonDepartureKind::SeveralBranches)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    self.report(union.sink, union.path, kind, out);
                }
                return;
            }
            let Some(&branch) = branches.get(union.next) else {
                return;
            };
            let fit = match union.trial.take() {
                Some(trial) => {
                    let fit = self.close_trial(trial);
                    self.learn(branch, &union.value, fit);
                    Some(fit)
                }
                None => self.known(branch, &union.value),
            };
            let Some(fit) = fit else {
                let trial = self.open_trial();
                union.trial = Some(trial);
                let (value, open) = (union.value.clone(), union.open);
                stack.push(Task::Union(union));
                stack.push(Task::Visit {
                    node: branch,
                    value,
                    path: None,
                    open,
                    sink: Some(trial),
                });
                return;
            };
            union.next += 1;
            if fit {
                union.fit += 1;
            }
        }
    }

    fn report(
        &mut self,
        sink: Sink,
        path: Option<usize>,
        kind: AzaJsonDepartureKind,
        out: &mut Out<'_, '_>,
    ) {
        match sink {
            Some(trial) => {
                if let Some(count) = self.trials.get_mut(trial) {
                    *count = count.saturating_add(1);
                }
            }
            None => out.issues.push(AzaJsonDeparture {
                path: path_of(&out.steps, path),
                kind,
                value_index: 0,
            }),
        }
    }

    fn open_trial(&mut self) -> usize {
        self.trials.push(0);
        self.trials.len().saturating_sub(1)
    }

    /// Whether the trial found nothing; trials nest, so this one is the newest still open.
    fn close_trial(&mut self, trial: usize) -> bool {
        let fit = self.trials.get(trial) == Some(&0);
        self.trials.truncate(trial);
        fit
    }

    fn known(&self, branch: usize, value: &AzaJson<'_>) -> Option<bool> {
        self.verdicts.get(&container(branch, value)?).copied()
    }

    fn learn(&mut self, branch: usize, value: &AzaJson<'_>, fit: bool) {
        if let Some(key) = container(branch, value) {
            self.verdicts.insert(key, fit);
        }
    }
}

/// Links a child step, only for a check whose departures carry paths (a trial has none).
fn step<'v>(out: &mut Out<'v, '_>, up: Option<usize>, sink: Sink, step: Step<'v>) -> Option<usize> {
    if sink.is_some() {
        return None;
    }
    out.steps.push((up, step));
    Some(out.steps.len().saturating_sub(1))
}

fn path_of(
    steps: &[(Option<usize>, Step<'_>)],
    mut at: Option<usize>,
) -> AzaJsonSourcePath<'static> {
    let mut path = Vec::new();
    while let Some(&(up, ref step)) = at.and_then(|at| steps.get(at)) {
        path.push(match step {
            Step::Key(key) => AzaJsonPathStep::Key(key.clone().into_owned()),
            Step::Index(index) => AzaJsonPathStep::Index(*index),
        });
        at = up;
    }
    path.reverse();
    path
}

/// The cache key of a container: a leaf is cheap to re-test and has no stable identity.
fn container(branch: usize, value: &AzaJson<'_>) -> Option<(usize, usize)> {
    value.identity().map(|identity| (branch, identity))
}
