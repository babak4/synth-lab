//! Undo/redo (ports `src/core/history.ts`, plan T5.4): a command stack that is independent of
//! what it edits.
//!
//! A `History<S>` does not own the state. Callers pass `&mut S` to `execute`, `undo` and `redo`.
//! Each entry is a `Command` that knows how to undo and redo itself. Continuous gestures
//! (dragging a knob or a note) coalesce into one entry, so one Cmd+Z undoes the whole drag.
//!
//! The TS `subscribe` listeners become `revision()`, a counter that changes whenever the stacks
//! do, and the TS `onApply` callback becomes the `Applied` value that `undo` and `redo` return.

use std::fmt;
use std::time::Instant;

/// Most entries kept by default; the oldest are dropped.
pub const DEFAULT_LIMIT: usize = 200;
/// Same-key commands closer together than this (in milliseconds) merge by default.
pub const DEFAULT_COALESCE_MS: f64 = 600.0;

/// One reversible change to `S`.
pub trait Edit<S> {
    fn undo(&self, state: &mut S);
    fn redo(&self, state: &mut S);
}

/// An `Edit` built from two closures.
struct FnEdit<U, R> {
    undo: U,
    redo: R,
}

impl<S, U: Fn(&mut S), R: Fn(&mut S)> Edit<S> for FnEdit<U, R> {
    fn undo(&self, state: &mut S) {
        (self.undo)(state);
    }
    fn redo(&self, state: &mut S) {
        (self.redo)(state);
    }
}

/// An undoable step: a label, optional coalescing key and target, and the edits it runs.
///
/// Merged and grouped commands keep their parts as a list of edits: redo runs them in order,
/// undo in reverse.
pub struct Command<S> {
    label: String,
    coalesce_key: Option<String>,
    target: Option<String>,
    edits: Vec<Box<dyn Edit<S>>>,
}

impl<S> Command<S> {
    /// A command that runs `edit`.
    pub fn new(label: impl Into<String>, edit: impl Edit<S> + 'static) -> Self {
        Self { label: label.into(), coalesce_key: None, target: None, edits: vec![Box::new(edit)] }
    }

    /// A command from an undo closure and a redo closure.
    pub fn from_fns(
        label: impl Into<String>,
        undo: impl Fn(&mut S) + 'static,
        redo: impl Fn(&mut S) + 'static,
    ) -> Self {
        Self::new(label, FnEdit { undo, redo })
    }

    /// Commands with the same key, recorded within the coalescing window, merge into one entry.
    #[must_use]
    pub fn coalesce(mut self, key: impl Into<String>) -> Self {
        self.coalesce_key = Some(key.into());
        self
    }

    /// Opaque tag for what the command touches (the app uses a track id).
    #[must_use]
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn coalesce_key(&self) -> Option<&str> {
        self.coalesce_key.as_deref()
    }

    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    fn undo(&self, state: &mut S) {
        self.edits.iter().rev().for_each(|e| e.undo(state));
    }

    fn redo(&self, state: &mut S) {
        self.edits.iter().for_each(|e| e.redo(state));
    }

    /// Two same-key commands in a row act as one: undo reverses both, redo repeats both.
    fn merge(&mut self, next: Self) {
        self.label = next.label;
        self.target = next.target.or(self.target.take());
        self.edits.extend(next.edits);
    }
}

impl<S> fmt::Debug for Command<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("label", &self.label)
            .field("coalesce_key", &self.coalesce_key)
            .field("target", &self.target)
            .field("edits", &self.edits.len())
            .finish()
    }
}

/// Which way an `undo` or `redo` went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Undo,
    Redo,
}

/// What an `undo` or `redo` just ran (the TS `onApply` callback's arguments).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied<'a> {
    pub label: &'a str,
    pub target: Option<&'a str>,
    pub direction: Direction,
}

/// What the Undo and Redo menu items need to show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistorySnapshot {
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
    /// Entries available to undo.
    pub undo_depth: usize,
    /// Entries available to redo.
    pub redo_depth: usize,
}

/// Tuning for a `History`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryOptions {
    /// Most entries kept; the oldest are dropped.
    pub limit: usize,
    /// Same-key commands closer together than this (milliseconds) merge.
    pub coalesce_ms: f64,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self { limit: DEFAULT_LIMIT, coalesce_ms: DEFAULT_COALESCE_MS }
    }
}

/// A clock in milliseconds, used only to decide whether commands coalesce.
pub type Clock = Box<dyn Fn() -> f64>;

struct Entry<S> {
    cmd: Command<S>,
    at: f64,
}

/// The undo and redo stacks for one slice of document state.
pub struct History<S> {
    undo_stack: Vec<Entry<S>>,
    redo_stack: Vec<Entry<S>>,
    group_depth: usize,
    grouped: Vec<Command<S>>,
    group_label: String,
    sealed: bool,
    revision: u64,
    opts: HistoryOptions,
    now: Clock,
}

impl<S> Default for History<S> {
    fn default() -> Self {
        Self::new(HistoryOptions::default())
    }
}

impl<S> fmt::Debug for History<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("History")
            .field("snapshot", &self.snapshot())
            .field("group_depth", &self.group_depth)
            .field("sealed", &self.sealed)
            .field("opts", &self.opts)
            .finish_non_exhaustive()
    }
}

impl<S> History<S> {
    /// A history timed by the wall clock.
    pub fn new(opts: HistoryOptions) -> Self {
        let start = Instant::now();
        Self::with_clock(opts, Box::new(move || start.elapsed().as_secs_f64() * 1000.0))
    }

    /// A history timed by `now` (milliseconds); tests pass a controllable clock.
    pub fn with_clock(opts: HistoryOptions, now: Clock) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            group_depth: 0,
            grouped: Vec::new(),
            group_label: String::new(),
            sealed: false,
            revision: 0,
            opts,
            now,
        }
    }

    // Recording.

    /// Apply `cmd` to the state, and record it.
    pub fn execute(&mut self, state: &mut S, cmd: Command<S>) {
        cmd.redo(state);
        self.record(cmd);
    }

    /// Record a change that has already been applied (for example by a drag in progress).
    pub fn record(&mut self, cmd: Command<S>) {
        if self.group_depth > 0 {
            self.grouped.push(cmd);
            return;
        }
        self.redo_stack.clear();
        let t = (self.now)();
        let coalesce_ms = self.opts.coalesce_ms;
        let sealed = self.sealed;
        match self.undo_stack.last_mut() {
            Some(top)
                if !sealed
                    && cmd.coalesce_key.is_some()
                    && top.cmd.coalesce_key == cmd.coalesce_key
                    && t - top.at <= coalesce_ms =>
            {
                top.cmd.merge(cmd);
                top.at = t;
            }
            _ => {
                self.undo_stack.push(Entry { cmd, at: t });
                if self.undo_stack.len() > self.opts.limit {
                    let excess = self.undo_stack.len() - self.opts.limit;
                    self.undo_stack.drain(..excess);
                }
            }
        }
        self.sealed = false;
        self.changed();
    }

    /// Start a group: every command recorded until the matching `end_group` becomes ONE undo
    /// step called `label`. Nested groups collapse into the outermost one.
    pub fn begin_group(&mut self, label: impl Into<String>) {
        if self.group_depth == 0 {
            self.grouped.clear();
            self.group_label = label.into();
        }
        self.group_depth += 1;
    }

    /// Close a group opened by `begin_group`. An empty group records nothing.
    pub fn end_group(&mut self) {
        debug_assert!(self.group_depth > 0, "end_group without begin_group");
        self.group_depth = self.group_depth.saturating_sub(1);
        if self.group_depth > 0 || self.grouped.is_empty() {
            return;
        }
        let cmds = std::mem::take(&mut self.grouped);
        let target = cmds.iter().find_map(|c| c.target.clone());
        let edits = cmds.into_iter().flat_map(|c| c.edits).collect();
        let label = std::mem::take(&mut self.group_label);
        self.record(Command { label, coalesce_key: None, target, edits });
    }

    /// Run `f`; every command recorded inside becomes ONE undo step called `label`. What was
    /// recorded is kept even when `f` returns an error part-way.
    pub fn group<R>(&mut self, label: impl Into<String>, f: impl FnOnce(&mut Self) -> R) -> R {
        self.begin_group(label);
        let out = f(self);
        self.end_group();
        out
    }

    /// End the current gesture: the next command starts a new entry even if it would have merged.
    pub fn end_gesture(&mut self) {
        self.sealed = true;
    }

    // Undo and redo.

    /// Undo the latest entry. `None` when there is nothing to undo.
    pub fn undo(&mut self, state: &mut S) -> Option<Applied<'_>> {
        let entry = self.undo_stack.pop()?;
        entry.cmd.undo(state);
        self.redo_stack.push(entry);
        self.after_apply(Direction::Undo)
    }

    /// Redo the latest undone entry. `None` when there is nothing to redo.
    pub fn redo(&mut self, state: &mut S) -> Option<Applied<'_>> {
        let entry = self.redo_stack.pop()?;
        entry.cmd.redo(state);
        self.undo_stack.push(entry);
        self.after_apply(Direction::Redo)
    }

    fn after_apply(&mut self, direction: Direction) -> Option<Applied<'_>> {
        self.sealed = true;
        self.changed();
        let moved_to = match direction {
            Direction::Undo => &self.redo_stack,
            Direction::Redo => &self.undo_stack,
        };
        moved_to.last().map(|e| Applied { label: &e.cmd.label, target: e.cmd.target(), direction })
    }

    /// Drop every entry (undo and redo) whose command matches `pred`, keeping the order of the
    /// rest. Used when what a step belongs to no longer exists (a removed track).
    pub fn remove_where(&mut self, mut pred: impl FnMut(&Command<S>) -> bool) {
        let before = self.undo_stack.len() + self.redo_stack.len();
        self.undo_stack.retain(|e| !pred(&e.cmd));
        self.redo_stack.retain(|e| !pred(&e.cmd));
        if self.undo_stack.len() + self.redo_stack.len() == before {
            return;
        }
        self.sealed = true;
        self.changed();
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.sealed = false;
        self.changed();
    }

    // Inspection.

    pub fn snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            can_undo: !self.undo_stack.is_empty(),
            can_redo: !self.redo_stack.is_empty(),
            undo_label: self.undo_stack.last().map(|e| e.cmd.label.clone()),
            redo_label: self.redo_stack.last().map(|e| e.cmd.label.clone()),
            undo_depth: self.undo_stack.len(),
            redo_depth: self.redo_stack.len(),
        }
    }

    /// Changes whenever the stacks change (the TS listeners fire at the same points).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    type S = BTreeMap<&'static str, i64>;

    /// A History with a controllable clock, and the handle that moves the clock.
    fn make(opts: HistoryOptions) -> (History<S>, Rc<Cell<f64>>) {
        let clock = Rc::new(Cell::new(0.0));
        let c = Rc::clone(&clock);
        (History::with_clock(opts, Box::new(move || c.get())), clock)
    }

    fn tick(clock: &Cell<f64>, ms: f64) {
        clock.set(clock.get() + ms);
    }

    fn state(pairs: &[(&'static str, i64)]) -> S {
        pairs.iter().copied().collect()
    }

    fn ab() -> S {
        state(&[("a", 0), ("b", 0)])
    }

    fn set_to(key: &'static str, from: i64, to: i64, coalesce: bool) -> Command<S> {
        let cmd = Command::from_fns(
            format!("Set {key}"),
            move |s: &mut S| {
                s.insert(key, from);
            },
            move |s: &mut S| {
                s.insert(key, to);
            },
        );
        if coalesce { cmd.coalesce(format!("p:{key}")) } else { cmd }
    }

    // History basics.

    #[test]
    fn execute_applies_undo_reverts_redo_reapplies() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 5, true));
        assert_eq!(s["a"], 5);
        assert!(h.undo(&mut s).is_some());
        assert_eq!(s["a"], 0);
        assert!(h.redo(&mut s).is_some());
        assert_eq!(s["a"], 5);
    }

    #[test]
    fn undo_and_redo_with_nothing_to_do_change_nothing() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        assert!(h.undo(&mut s).is_none());
        assert!(h.redo(&mut s).is_none());
        assert_eq!(s, ab());
    }

    #[test]
    fn a_new_edit_after_an_undo_discards_the_redo_history() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, false));
        h.execute(&mut s, set_to("a", 1, 2, false));
        h.undo(&mut s);
        assert!(h.snapshot().can_redo);
        h.execute(&mut s, set_to("b", 0, 9, false));
        assert!(!h.snapshot().can_redo);
        assert_eq!(h.snapshot().undo_depth, 2);
    }

    #[test]
    fn reports_labels_for_the_next_undo_and_redo() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        assert!(!h.snapshot().can_undo);
        assert_eq!(h.snapshot().undo_label, None);
        let mut cmd = set_to("a", 0, 1, false);
        cmd.label = "Change Cutoff".into();
        h.execute(&mut s, cmd);
        assert_eq!(h.snapshot().undo_label.as_deref(), Some("Change Cutoff"));
        h.undo(&mut s);
        let snap = h.snapshot();
        assert!(!snap.can_undo);
        assert!(snap.can_redo);
        assert_eq!(snap.redo_label.as_deref(), Some("Change Cutoff"));
    }

    #[test]
    fn record_logs_a_change_without_applying_it_again() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        let rev = h.revision();
        // Simulate a drag that already changed the state.
        h.record(set_to("a", 0, 7, false));
        assert_ne!(h.revision(), rev);
        assert_eq!(s["a"], 0); // record() does not touch state
        h.undo(&mut s);
        assert_eq!(s["a"], 0);
    }

    #[test]
    fn clear_forgets_everything() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, false));
        h.clear();
        let snap = h.snapshot();
        assert!(!snap.can_undo && !snap.can_redo);
    }

    // Coalescing a drag into one entry.

    #[test]
    fn same_key_edits_close_together_are_one_undo_step() {
        let (mut h, clock) = make(HistoryOptions::default());
        let mut s = ab();
        for v in 1..=20 {
            h.execute(&mut s, set_to("a", v - 1, v, true));
            tick(&clock, 16.0); // a pointer move every frame
        }
        assert_eq!(h.snapshot().undo_depth, 1);
        assert_eq!(s["a"], 20);
        h.undo(&mut s);
        assert_eq!(s["a"], 0); // the whole drag, in one step
        h.redo(&mut s);
        assert_eq!(s["a"], 20);
    }

    #[test]
    fn a_pause_longer_than_the_window_starts_a_new_entry() {
        let (mut h, clock) = make(HistoryOptions { coalesce_ms: 500.0, ..HistoryOptions::default() });
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, true));
        tick(&clock, 900.0);
        h.execute(&mut s, set_to("a", 1, 2, true));
        assert_eq!(h.snapshot().undo_depth, 2);
    }

    #[test]
    fn different_keys_never_merge() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, true));
        h.execute(&mut s, set_to("b", 0, 1, true));
        assert_eq!(h.snapshot().undo_depth, 2);
    }

    #[test]
    fn commands_without_a_key_never_merge() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, false));
        h.execute(&mut s, set_to("a", 1, 2, false));
        assert_eq!(h.snapshot().undo_depth, 2);
    }

    #[test]
    fn end_gesture_splits_otherwise_mergeable_edits() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, true));
        h.end_gesture();
        h.execute(&mut s, set_to("a", 1, 2, true));
        assert_eq!(h.snapshot().undo_depth, 2);
    }

    #[test]
    fn an_edit_right_after_an_undo_does_not_merge_into_the_undone_entry() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.execute(&mut s, set_to("a", 0, 1, true));
        h.execute(&mut s, set_to("b", 0, 1, true));
        h.undo(&mut s);
        h.execute(&mut s, set_to("b", 0, 5, true));
        h.undo(&mut s);
        assert_eq!(s, state(&[("a", 1), ("b", 0)]));
    }

    // Groups: several commands as one step.

    #[test]
    fn a_group_undoes_and_redoes_as_a_unit_in_the_right_order() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.group("Load preset", |h| {
            h.execute(&mut s, set_to("a", 0, 1, false));
            h.execute(&mut s, set_to("b", 0, 2, false));
            h.execute(&mut s, set_to("a", 1, 3, false));
        });
        assert_eq!(h.snapshot().undo_depth, 1);
        assert_eq!(h.snapshot().undo_label.as_deref(), Some("Load preset"));
        assert_eq!(s, state(&[("a", 3), ("b", 2)]));
        h.undo(&mut s);
        assert_eq!(s, ab());
        h.redo(&mut s);
        assert_eq!(s, state(&[("a", 3), ("b", 2)]));
    }

    #[test]
    fn nested_groups_collapse_into_the_outer_one_and_an_empty_group_records_nothing() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        h.group("outer", |h| {
            h.group("inner", |h| h.execute(&mut s, set_to("a", 0, 1, false)));
            h.execute(&mut s, set_to("b", 0, 1, false));
        });
        assert_eq!(h.snapshot().undo_depth, 1);
        assert_eq!(h.snapshot().undo_label.as_deref(), Some("outer"));
        h.group("nothing", |_| {});
        assert_eq!(h.snapshot().undo_depth, 1);
    }

    #[test]
    fn a_group_still_records_if_the_body_fails_part_way() {
        let (mut h, _) = make(HistoryOptions::default());
        let mut s = ab();
        let out: Result<(), &str> = h.group("boom", |h| {
            h.execute(&mut s, set_to("a", 0, 4, false));
            Err("x")
        });
        assert_eq!(out, Err("x"));
        h.undo(&mut s);
        assert_eq!(s["a"], 0);
    }

    // Limit.

    #[test]
    fn keeps_only_the_most_recent_entries() {
        let (mut h, _) = make(HistoryOptions { limit: 200, ..HistoryOptions::default() });
        let mut s = ab();
        for i in 1..=250 {
            h.execute(&mut s, set_to("a", i - 1, i, false));
        }
        assert_eq!(h.snapshot().undo_depth, 200);
        while h.undo(&mut s).is_some() {}
        assert_eq!(s["a"], 50); // the first 50 edits can no longer be undone
    }

    // Targets and what undo reports (ports `history-target.test.ts`).

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct N(i64);

    fn add(by: i64) -> Command<N> {
        Command::from_fns(format!("add {by}"), move |s: &mut N| s.0 -= by, move |s: &mut N| s.0 += by)
    }

    fn make_n() -> History<N> {
        let t = Cell::new(0.0);
        History::with_clock(
            HistoryOptions::default(),
            Box::new(move || {
                t.set(t.get() + 10.0);
                t.get()
            }),
        )
    }

    #[test]
    fn undo_and_redo_report_the_command_and_direction() {
        let mut h = make_n();
        let mut s = N(0);
        h.execute(&mut s, add(5).with_target("trk_a"));
        let a = h.undo(&mut s).unwrap();
        assert_eq!((a.target, a.direction), (Some("trk_a"), Direction::Undo));
        assert_eq!(s, N(0));
        let a = h.redo(&mut s).unwrap();
        assert_eq!((a.target, a.direction), (Some("trk_a"), Direction::Redo));
    }

    #[test]
    fn a_group_keeps_the_first_target_and_a_merged_step_keeps_the_latest() {
        let mut h = make_n();
        let mut s = N(0);
        h.group("two", |h| {
            h.execute(&mut s, add(1));
            h.execute(&mut s, add(2).with_target("trk_b"));
            h.execute(&mut s, add(3).with_target("trk_c"));
        });
        let a = h.undo(&mut s).unwrap();
        assert_eq!((a.label, a.target), ("two", Some("trk_b")));
        assert_eq!(s, N(0));

        h.execute(&mut s, add(1).coalesce("k").with_target("trk_a"));
        h.execute(&mut s, add(1).coalesce("k").with_target("trk_c"));
        h.execute(&mut s, add(1).coalesce("k"));
        assert_eq!(h.snapshot().undo_depth, 1);
        let a = h.undo(&mut s).unwrap();
        assert_eq!(a.target, Some("trk_c"));
        assert_eq!(s, N(0));
    }

    #[test]
    fn remove_where_drops_matches_from_both_stacks_and_keeps_order() {
        let mut h = make_n();
        let mut s = N(0);
        for (by, target) in [(1, "a"), (10, "b"), (100, "a"), (1000, "b")] {
            h.execute(&mut s, add(by).with_target(target));
            h.end_gesture();
        }
        h.undo(&mut s); // the 1000 step is now redoable
        h.remove_where(|c| c.target() == Some("b"));
        let snap = h.snapshot();
        assert_eq!((snap.undo_depth, snap.redo_depth), (2, 0));
        assert_eq!(snap.undo_label.as_deref(), Some("add 100"));
        // The a-steps undo only their own effect; the b step's effect stays (the caller owns it).
        h.undo(&mut s);
        assert_eq!(s, N(11));
        h.undo(&mut s);
        h.redo(&mut s);
        h.redo(&mut s);
        assert_eq!(s, N(111));
    }

    #[test]
    fn remove_where_does_nothing_and_does_not_notify_when_nothing_matches() {
        let mut h = make_n();
        let mut s = N(0);
        h.execute(&mut s, add(1).with_target("a"));
        let rev = h.revision();
        h.remove_where(|c| c.target() == Some("zzz"));
        assert_eq!(h.revision(), rev);
        assert_eq!(h.snapshot().undo_depth, 1);
    }

    // Property: any edit sequence can be fully undone to the start and redone to the end.

    mod property {
        use super::*;
        use proptest::prelude::*;

        type St = [i64; 4];

        #[derive(Debug, Clone)]
        enum Op {
            Set { key: usize, to: i64, coalesce: bool },
            Group(Vec<(usize, i64)>),
            EndGesture,
            Undo,
            Redo,
        }

        fn op() -> impl Strategy<Value = Op> {
            prop_oneof![
                6 => (0..4usize, 0..100i64, prop::bool::weighted(0.7))
                    .prop_map(|(key, to, coalesce)| Op::Set { key, to, coalesce }),
                1 => prop::collection::vec((0..4usize, 0..100i64), 0..4).prop_map(Op::Group),
                1 => Just(Op::EndGesture),
                1 => Just(Op::Undo),
                1 => Just(Op::Redo),
            ]
        }

        fn set(s: &St, key: usize, to: i64, coalesce: bool) -> Command<St> {
            let from = s[key];
            let cmd =
                Command::from_fns("set", move |s: &mut St| s[key] = from, move |s: &mut St| s[key] = to);
            if coalesce { cmd.coalesce(format!("k{key}")) } else { cmd }
        }

        proptest! {
            #[test]
            fn random_edits_then_full_undo_returns_the_start_state(
                steps in prop::collection::vec((op(), prop::bool::ANY), 0..300),
            ) {
                let clock = Rc::new(Cell::new(0.0));
                let c = Rc::clone(&clock);
                let opts = HistoryOptions { limit: 10_000, coalesce_ms: 100.0 };
                let mut h: History<St> = History::with_clock(opts, Box::new(move || c.get()));
                let start: St = [0; 4];
                let mut s = start;
                for (op, short_pause) in steps {
                    tick(&clock, if short_pause { 10.0 } else { 300.0 });
                    match op {
                        Op::Set { key, to, coalesce } => {
                            let cmd = set(&s, key, to, coalesce);
                            h.execute(&mut s, cmd);
                        }
                        Op::Group(edits) => h.group("multi", |h| {
                            for (key, to) in edits {
                                let cmd = set(&s, key, to, false);
                                h.execute(&mut s, cmd);
                            }
                        }),
                        Op::EndGesture => h.end_gesture(),
                        Op::Undo => { h.undo(&mut s); }
                        Op::Redo => { h.redo(&mut s); }
                    }
                }
                while h.redo(&mut s).is_some() {}
                let end = s;
                while h.undo(&mut s).is_some() {}
                prop_assert_eq!(s, start);
                while h.redo(&mut s).is_some() {}
                prop_assert_eq!(s, end);
            }
        }
    }
}
