//! The steps behind a preview, waiting for its Run button.
//!
//! A preview is built on a worker thread and can take minutes, so the user
//! may go back and start another one meanwhile. Each preview gets a ticket;
//! only the newest one may show its result or leave steps to run.

use std::sync::{Arc, Mutex, MutexGuard};

use ngplus_core::job::{Preview, Step, space_preview};
use slint::ModelRc;

use super::util::{model, section};
use crate::PreviewSection;

type Steps = Vec<Box<dyn Step>>;

#[derive(Default)]
struct Slot {
    newest: u64,
    steps: Steps,
}

#[derive(Clone, Default)]
pub struct Pending(Arc<Mutex<Slot>>);

/// Which preview a result belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(u64);

impl Pending {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts a new preview. Steps left by an earlier one are dropped, so
    /// Run can never do something other than what is shown.
    pub fn begin(&self) -> Ticket {
        let mut slot = self.slot();
        slot.newest += 1;
        slot.steps = Vec::new();
        Ticket(slot.newest)
    }

    pub fn is_newest(&self, ticket: Ticket) -> bool {
        self.slot().newest == ticket.0
    }

    /// Leaves `steps` for Run, unless a newer preview was started.
    fn fill(&self, ticket: Ticket, steps: Steps) {
        let mut slot = self.slot();
        if slot.newest == ticket.0 {
            slot.steps = steps;
        }
    }

    /// The steps to run; empty when the preview failed or already ran.
    pub fn take(&self) -> Steps {
        std::mem::take(&mut self.slot().steps)
    }
}

/// What a finished preview shows.
pub struct Shown {
    sections: Vec<(String, Result<Preview, String>)>,
    /// At least one step can run.
    pub can_run: bool,
}

impl Shown {
    pub fn sections(&self) -> ModelRc<PreviewSection> {
        model(self.sections.iter().map(|(t, r)| section(t, r)).collect())
    }
}

/// Builds the steps and previews each (worker thread). `name` heads the
/// error when they can't be built. The steps go to `pending`.
pub fn build(
    pending: &Pending,
    ticket: Ticket,
    name: &str,
    steps: impl FnOnce() -> ngplus_core::Result<Steps>,
) -> Shown {
    let mut sections = Vec::new();
    let mut can_run = false;
    match steps() {
        Ok(mut steps) => {
            for step in &mut steps {
                let result = step.preview().map_err(|e| e.to_string());
                can_run |= result.is_ok();
                sections.push((step.title(), result));
            }
            // A drive too full for the job: say so before it starts.
            if let Some(p) = space_preview(steps.iter().map(|s| s.as_ref())) {
                sections.insert(0, ("Free space".to_string(), Ok(p)));
            }
            if can_run {
                pending.fill(ticket, steps);
            }
        }
        Err(e) => sections.push((name.to_string(), Err(e.to_string()))),
    }
    Shown { sections, can_run }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngplus_core::error::Error;
    use ngplus_core::job::{StepContext, StepReport};

    struct Fake(&'static str, bool);

    impl Step for Fake {
        fn title(&self) -> String {
            self.0.into()
        }
        fn preview(&mut self) -> ngplus_core::Result<Preview> {
            if self.1 {
                Ok(Preview::default())
            } else {
                Err(Error::msg("no"))
            }
        }
        fn run(&mut self, _: &StepContext) -> ngplus_core::Result<StepReport> {
            Ok(StepReport::new("done"))
        }
    }

    fn one(name: &'static str, ok: bool) -> ngplus_core::Result<Steps> {
        Ok(vec![Box::new(Fake(name, ok))])
    }

    fn titles(steps: Steps) -> Vec<String> {
        steps.iter().map(|s| s.title()).collect()
    }

    #[test]
    fn a_slow_older_preview_never_replaces_the_newer_one() {
        let pending = Pending::default();
        let old = pending.begin();
        let new = pending.begin();
        assert!(build(&pending, new, "x", || one("new", true)).can_run);
        // The older one finishes last.
        build(&pending, old, "x", || one("old", true));
        assert!(!pending.is_newest(old) && pending.is_newest(new));
        assert_eq!(titles(pending.take()), ["new"]);
        assert!(pending.take().is_empty(), "a preview runs once");
    }

    #[test]
    fn a_failed_preview_leaves_nothing_to_run() {
        let pending = Pending::default();
        let first = pending.begin();
        build(&pending, first, "x", || one("first", true));

        let second = pending.begin();
        let shown = build(&pending, second, "x", || Err(Error::msg("broken")));
        assert!(!shown.can_run);
        assert_eq!(shown.sections.len(), 1, "the error is shown");
        assert!(pending.take().is_empty(), "not the steps of the first one");

        let third = pending.begin();
        assert!(!build(&pending, third, "x", || one("bad", false)).can_run);
        assert!(pending.take().is_empty());
    }
}
