//! The social pack (PLAN §3 steps 9-10, ADR 0004): per-network texts the host agent writes and
//! zapframe validates, a reach strategy, the labelling rule, a cover frame, the hook report, and
//! local pages for assisted (never automated) uploads.

pub mod copy;
pub mod hook;
pub mod networks;
pub mod pack;
pub mod publish;
pub mod strategy;
