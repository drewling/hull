//! Runs the portable Inbox acceptance cases separately from Unix integration fixtures.
#![cfg(windows)]

#[path = "integration/hull_lead_acceptance.rs"]
mod hull_lead_acceptance;
