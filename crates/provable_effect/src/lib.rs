//! What changes one named resource.
//!
//! - `service`: a deployment's service, each change an attempt (`provable_steps::service`): its
//!   beginning is recorded before the effect and its end once what came of it was seen, and one
//!   that was cut short is settled by whoever next has the resource's turn.
//! - `channel`: a target's channel and the branch a commit lands on, moved.
//! - `request`: other machines asked to prove a commit, and the asking withdrawn.
//! - `taken`: what a take came to, said where others can read it.
//! - `verified`: what a deployment proved, said for those who follow it.
//! - `refs` and `signing`: how each of those is written to its ref, and who signs it.

pub mod channel;
pub mod refs;
pub mod request;
pub mod service;
pub mod signing;
pub mod taken;
pub mod verified;
