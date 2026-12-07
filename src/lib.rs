//! Local coverage analysis and model-assisted source inspection.
//!
//! [`analysis::analyze`] locates the requested component while collecting
//! coverage. The [`coverage`] index reconciles line records across reports.
//! [`selection`] samples a measured function and [`report`] validates the
//! explanation against the selected lines and cited source ranges.

#![warn(missing_docs)]

pub mod analysis;
pub mod collection;
pub mod config;
mod config_file;
pub mod contract;
pub mod coverage;
pub mod functions;
pub mod model;
pub mod project;
pub mod report;
pub mod selection;
pub mod source;
