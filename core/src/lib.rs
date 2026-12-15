//! Shared logic of the Signiff desktop app and `signiff-mcp`.

pub mod db;
pub mod diff;
pub mod git;
pub mod notify;
pub mod paths;
pub mod publish;
pub mod repos;
pub mod reviews;
pub mod settings;
pub mod source;
pub mod view;

#[cfg(test)]
mod testing;
