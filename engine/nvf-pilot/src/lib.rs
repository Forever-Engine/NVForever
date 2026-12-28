//! Quest Pilot automation, batch runner, and frame controls.

pub mod pilot;
pub mod pilot_frame;
pub mod seams;

// Authored record builders for unit tests, shared with `fnv-game` and `nvforever`.
#[cfg(test)]
#[path = "../../../crates/fnv-game/tests/common/mod.rs"]
pub(crate) mod authored_test_records;
