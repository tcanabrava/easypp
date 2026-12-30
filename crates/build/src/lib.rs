//! Discovers project targets and compiles and links them incrementally.

pub mod builder;
mod cache;
pub mod cuda;
mod hints;
pub mod hip;
mod modules;
pub mod project;
pub mod report;
pub mod unity;
