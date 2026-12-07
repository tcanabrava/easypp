//! Resolves cluster dependencies and runs programs in Slurm allocations.

mod environment;
mod hpc;
pub mod slurm;

pub use hpc::{record, resolve};
