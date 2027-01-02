//! Wire types and validation shared by the gateway and MCP publisher.
pub mod model;

#[cfg(feature = "gateway")]
pub mod catalog;

#[cfg(feature = "cloud")]
pub mod dynamo;

#[cfg(feature = "cloud")]
pub mod proof;

#[cfg(feature = "cloud")]
pub mod manage;
