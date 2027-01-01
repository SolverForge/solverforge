use crate::builder::context::ProviderStorage;
use crate::phase::localsearch::CursorResources;
use crate::runtime::compiler::RepairDeclarations;
use crate::stats::PhaseStats;

use super::{ProviderExecutionState, ProviderPhase, StepSnapshots};

impl<S, V, DM, IDM> ProviderPhase<'_, S, V, DM, IDM> {
    pub(crate) fn reborrow<'a>(
        &'a mut self,
        storage: &'a mut StepSnapshots,
    ) -> ProviderPhase<'a, S, V, DM, IDM> {
        ProviderPhase {
            providers: self.providers,
            declarations: self.declarations,
            reason_arena: self.reason_arena,
            conflict_repair: self.conflict_repair,
            pillars: storage.pillars.writer(),
            groups: storage.groups.writer(),
        }
    }
}

impl ProviderExecutionState {
    pub(crate) fn bind<'a, S, V, DM, IDM>(
        &'a mut self,
        providers: &'a ProviderStorage<S, V, DM, IDM>,
        declarations: RepairDeclarations<'a>,
    ) -> ProviderPhase<'a, S, V, DM, IDM> {
        ProviderPhase {
            providers,
            reason_arena: &mut self.reason_arena,
            conflict_repair: &mut self.conflict_repair,
            pillars: self.standalone.pillars.writer(),
            groups: self.standalone.groups.writer(),
            declarations,
        }
    }
}

impl<S, V, DM: Sync, IDM: Sync> CursorResources for ProviderPhase<'_, S, V, DM, IDM> {
    fn flush_step_telemetry(&mut self, stats: &mut PhaseStats) {
        self.conflict_repair.flush_into(stats);
    }
}
