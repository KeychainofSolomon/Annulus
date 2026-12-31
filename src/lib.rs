//! Annulus runs untrusted agents under a fixed constitution (see `CONSTITUTION.md`).
//!
//! `core` decides and acts; everything else can only ask it, or restrict it further.

pub mod agents;
pub mod commands;
pub mod core;
pub mod hours;
pub mod jobs;
pub mod key;
pub mod lang;
pub mod model;
pub mod store;
