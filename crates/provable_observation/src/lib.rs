//! Readings of named resources (docs/design.md, Crates): each reads one, and changes none.
//!
//! - `admissions`: what the gates here answered of a commit, read from a state folder.
//! - `audit`: what this machine can act as, against what a flake declares and what was used.
//! - `building`: what Nix says while it builds, and what a build did.
//! - `channel`: what a target's channel names, offers and has named, and whose word that is.
//! - `costs`: where checks' time and resources go, read from recorded runs.
//! - `earlier`: an earlier run of the same tree, read from a state folder's runs.
//! - `events`: test events read from a step's recorded event log.
//! - `failed`: how a check's newest run ended, when it failed, read from a state folder.
//! - `keys`: how well checks' keys hold, read from rechecks and observed reads.
//! - `marks`: marked data planted where checks should not read, and scans of what a step
//!   left behind.
//! - `measured`: measurements of a step, read from its record and events and kept by key.
//! - `observer`: what the processes of a run's steps did, from an observer that is proven
//!   before it is believed.
//! - `reads`: what a check read of its inputs, kept to predict when a changed file was not read.
//! - `refs`: records kept on refs of a Git repository.
//! - `request`: what a gate asks other machines to prove.
//! - `sample`: reading a running or finished step, waiting on its events, and waking on silence.
//! - `signal`: when runs signal failure and where their time goes, read from recorded runs.
//! - `signed`: whether what provable says on a ref is signed as it must be.
//! - `store`: what the Nix store holds and a phase added to it, and what a collection deleted.
//! - `taken`: what a repository says of its takes of an input.
//! - `verified`: what a deployment says it proved.

pub mod admissions;
pub mod audit;
pub mod building;
pub mod channel;
pub mod costs;
pub mod differed;
pub mod earlier;
pub mod events;
pub mod failed;
pub mod keys;
pub mod marks;
pub mod measured;
pub mod observer;
pub mod reads;
pub mod refs;
pub mod request;
pub mod sample;
pub mod seen;
pub mod signal;
pub mod signed;
pub mod slowed;
pub mod store;
pub mod taken;
pub mod verified;

#[cfg(test)]
pub(crate) fn holds<S: proptest::strategy::Strategy>(
    inputs: &S,
    rule: impl Fn(S::Value) -> Result<(), proptest::test_runner::TestCaseError>,
) where
    S::Value: std::fmt::Debug,
{
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let config = Config {
        cases: 256,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    if let Err(broken) = runner.run(inputs, rule) {
        panic!("{broken}");
    }
}
