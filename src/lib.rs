//! rm1-llm: ask a local vision LLM about the reMarkable 1 screen.
//! Hardware-free logic lives here so it can be tested on the dev machine; `device` holds the
//! thin Linux/tablet layer.

pub mod capture;
pub mod config;
pub mod http;
pub mod llm;
pub mod sse;
pub mod app;
pub mod panel;
pub mod text;
pub mod touch;
pub mod gesture;
pub mod viewer;
pub mod ink;
pub mod store;
pub mod wiki;
pub mod drawing;
pub mod reader;
pub mod web;
pub mod wifi;
pub mod mac;
pub mod device;
