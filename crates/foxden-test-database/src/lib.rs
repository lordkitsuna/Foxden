//! A fresh migrated PostgreSQL database for each test (tests only).
//!
//! `#[foxden_test_database::test]` replaces `#[sqlx::test]`: the migrations
//! run once per migration set into a template database, and each test
//! gets a copy (`CREATE DATABASE ... TEMPLATE`) with its own pool. sqlx's
//! harness migrates a new database per test and puts every test's
//! connections under one 20-connection cap; under load its setups queued
//! past the 30-second acquire timeout (`PoolTimedOut`).

mod test_database;

pub use foxden_test_database_macros::test;
pub use test_database::run;
