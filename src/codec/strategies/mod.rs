mod generic;
mod periodic;

pub(crate) use generic::{Step, step, tuning};
pub(crate) use periodic::{PERIOD_PROBE_INTERVAL, detect as periodic_detect, emit as periodic_emit};

pub(crate) const MATCH_TAG: u32 = 0x8000_0000;
pub(crate) const SKIP_AFTER: u32 = 64;
