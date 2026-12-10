//! Resolves cluster dependencies and runs programs in Slurm allocations.

mod config;
mod discovery;
mod easybuild;
mod environment;
mod hpc;
mod progress;
pub mod slurm;

pub use discovery::probe_headers;
pub use hpc::{record, resolve};
