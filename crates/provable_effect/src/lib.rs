//! What changes one named resource, each change a transaction (`provable_steps::transaction`):
//! its beginning is recorded before the effect and its end once what came of it was seen, and
//! one that was cut short is settled by whoever next has the resource's turn.

pub mod service;
