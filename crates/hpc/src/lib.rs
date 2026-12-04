//! Resolves cluster dependencies and runs programs in Slurm allocations.

mod hpc;
pub mod slurm;

pub use hpc::{record, resolve};
