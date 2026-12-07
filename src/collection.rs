//! Model-directed collection of independently verifiable line reports.

mod execution;
mod inventory;
mod plan;
mod task;
mod workflow;

pub use task::{Report, Step, Task};
pub use workflow::{Collection, collect};
