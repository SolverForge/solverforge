use crate::builder::context::scalar_access::ScalarSlotRef;
use crate::stats::choice::Observe;
use solverforge_core::domain::PlanningSolution;

/// One pull. Latch a stop even inside a callback whose visitor cannot break.
pub(super) struct Scan<'a, W> {
    work: &'a mut W,
    cancelled: bool,
}

impl<'a, W: Observe> Scan<'a, W> {
    pub(super) fn new(work: &'a mut W) -> Self {
        Self {
            work,
            cancelled: false,
        }
    }

    pub(super) fn check(&mut self) -> Option<()> {
        if !W::CAN_STOP {
            return Some(());
        }
        self.cancelled = self.cancelled || self.work.stopped();
        (!self.cancelled).then_some(())
    }

    pub(super) fn probe(&mut self) -> Option<()> {
        self.check()?;
        if let Some(cost) = self.work.meter() {
            cost.probes += 1;
        }
        Some(())
    }

    pub(super) fn read<T>(&mut self, f: impl FnOnce() -> T) -> Option<T> {
        self.probe()?;
        Some(f())
    }

    /// Charge the domain lookup even for an empty row, then only values
    /// actually delivered under the source limit.
    pub(super) fn domain<S: PlanningSolution>(
        &mut self,
        slot: ScalarSlotRef<'_, S>,
        solution: &S,
        entity: usize,
        limit: Option<usize>,
        mut visit: impl FnMut(usize),
    ) -> Option<()> {
        self.probe()?;
        slot.visit_candidate_values(solution, entity, limit, &mut |value| {
            if self.probe().is_some() {
                visit(value);
            }
        });
        self.check()
    }
}
