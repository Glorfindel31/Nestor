//! Stateful/concurrent nesting engine: NfpCache, GA, placement, rayon dispatch,
//! progress events.

pub mod audit;
pub mod banded;
pub mod benchmark_log;
pub mod cache;
pub mod cache_key;
pub mod consolidation;
pub mod dispatch;
pub mod fill;
pub mod ga;
pub mod placement;
pub mod profile;
pub mod repack;
pub mod spread;
