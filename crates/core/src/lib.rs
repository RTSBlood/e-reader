//! Core of e-reader: documents, reading engine and persistent models.
//!
//! This crate has no user-interface dependency; everything that can be
//! tested without a window lives here.
#![forbid(unsafe_code)]

pub mod cache;
pub mod document;
pub mod filters;
pub mod fingerprint;
pub mod geometry;
pub mod library;
pub mod natural_sort;
pub mod scan;
pub mod settings;
pub mod storage;
#[cfg(feature = "testkit")]
pub mod testkit;
pub mod view;
pub mod worker;
