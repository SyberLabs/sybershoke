//! Sybershoke: shock a system, then check what happened.
//!
//! * **A seed is a bug report.** [`rng::Rng`] is `SplitMix64`, so a seed gives the same scenario on
//!   every machine.
//! * **Running is separate from checking.** A run writes a `shoke-history/v1` file
//!   ([`history`]); invariants ([`check`]) read only that file, so a real system can be checked.
//! * **Failures shrink** ([`shrink`]): faults are removed, then made shorter and earlier.
//!
//! The first target ([`sim`]) is a *model* of the Jev/Kev decision path, written from the project
//! documents. It is not the RISE Worker and never calls Jev or Kev; findings are about the
//! structure it reproduces.

pub mod campaign;
pub mod check;
pub mod faults;
pub mod history;
pub mod provider;
pub mod report;
pub mod rng;
pub mod shrink;
pub mod sim;
pub mod text;
pub mod workload;
