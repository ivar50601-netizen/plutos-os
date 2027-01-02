//! The pure parts of the lock screen, shared by the `pikko-lock` program and
//! its tests: how an agentd answer becomes a lock card, the "While you slept"
//! cards, the `lock-since` file, and the question to the shell.

pub mod a11y;
pub mod ask;
pub mod cards;
pub mod shellinfo;
pub mod since;
pub mod slept;
