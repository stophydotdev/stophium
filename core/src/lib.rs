//! Browser-driving pieces that do no I/O of their own, so a blocking CLI and an async service
//! can both use them.

pub mod cdp;
pub mod challenge;
pub mod downloads;
pub mod screenshot;
