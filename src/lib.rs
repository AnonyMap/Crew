//! Crew: a Grok-Bot-style team of always-on bots on top of Hermes Agent.
//!
//! Each bot is a Hermes profile. Crew is the team layer: roster, chats and group chats,
//! handoffs between bots (via an MCP bridge Hermes calls), routines, approvals with Auto-review
//! rules, and a desktop app.

pub mod avatar;
pub mod bridge;
pub mod character;
pub mod config;
pub mod engine;
#[cfg(feature = "gui")]
pub mod gui;
pub mod hermes;
pub mod org;
pub mod pets;
pub mod prompt;
pub mod provider;
pub mod router;
pub mod rules;
pub mod schedule;
pub mod store;
pub mod templates;
