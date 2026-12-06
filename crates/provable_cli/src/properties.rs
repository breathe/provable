//! A rule held over many inputs, for tests: `holds(inputs, rule)` tries the rule on inputs
//! drawn from a strategy and, when one breaks it, fails with the smallest input found that
//! still does.
//!
//! The inputs are the same on every run. A check's pass is reused until something it read
//! changes, so a test must do the same thing each time it runs: inputs drawn afresh would
//! make a pass mean "it held for the inputs of that run", and a failure something a rerun
//! might not show. Nothing is written beside the source when a rule fails: an input worth
//! keeping is written into a test of its own, by name.
//!
//! A rule over a function's inputs is tested this way. A sequence of events (a race, a run
//! read while another starts) is tested as that sequence, and a rule of the design is
//! stated in the proofs.

use proptest::strategy::Strategy;
use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};

/// How many inputs a rule is tried on.
const CASES: u32 = 256;

/// Try `rule` on inputs drawn from `inputs`, the same ones each time; panic on the first
/// that breaks it, saying the smallest such input.
pub fn holds<S: Strategy>(inputs: &S, rule: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: std::fmt::Debug,
{
    let config = Config {
        cases: CASES,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    if let Err(broken) = runner.run(inputs, rule) {
        panic!("{broken}");
    }
}
