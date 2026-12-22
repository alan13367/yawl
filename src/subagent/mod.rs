//! Parallel subagents that work on delegated tasks.

mod manager;
mod names;
pub(crate) mod presets;
mod reports;
mod types;

pub(crate) use manager::{SubagentManager, format_duration};
pub(crate) use presets::AgentPreset;
#[cfg(test)]
pub(crate) use types::{LiveTool, SubagentId};
pub(crate) use types::{
    QueuedSubagentMessage, RunOrigin, RunOutcome, SubagentSnapshot, SubagentStatus,
    SubagentTranscriptItem, sanitize_preview, summary_line,
};
