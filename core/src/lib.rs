//! Shared logic of the Signiff desktop app and `signiff-mcp`.

pub mod actions;
pub mod db;
pub mod diff;
pub mod feedback;
pub mod git;
pub mod github;
pub mod notify;
pub mod onboarding;
pub mod paths;
pub mod pr;
pub mod publish;
pub mod repos;
pub mod retention;
pub mod reviews;
pub mod rewrite;
pub mod settings;
pub mod source;
pub mod verify;
pub mod view;
pub mod worktrees;

#[cfg(test)]
mod testing;
