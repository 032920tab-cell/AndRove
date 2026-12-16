//! the rust client pieces, plus the bridge to the pinned official luau vm.
extern crate self as headless_luau;
pub(crate) const EXECUTOR_NAME: &str = "rove";
pub(crate) const EXECUTOR_VERSION: &str = "1.00";
/// `request()`'s User-Agent, `Name/Version` as Luarmor's executor guide asks
/// (game:HttpGet sends Roblox's own, `Roblox/Darwin`).
pub const EXECUTOR_USER_AGENT: &str = "Rove/1.00";
pub mod account_auth;
pub mod allocation;
mod animation_queue;
pub mod asset_crypto;
pub mod bytecode_format;
pub mod capture_replay;
pub mod client_version;
mod codecs;
pub mod connection_probe;
pub mod dashboard;
mod decompiler;
pub mod engine_attributes;
pub mod executor_identity;
mod json_bounds;
pub mod session_control;
// Only the legacy C++ host installs callback tables. The Rust host calls the
// shared engine operations directly and must not link those old entry points.
pub mod animation_assets;
mod character_children;
mod character_contacts;
pub(crate) mod collision_world;
#[cfg(not(feature = "rust-host"))]
pub mod engine_bridge;
pub mod engine_classes;
pub mod engine_color3;
pub mod engine_datatypes;
pub mod engine_datetime;
pub mod engine_physical_properties;
pub mod engine_services;
mod engine_text_measure;
pub mod engine_vector2;
pub mod engine_world_projection;
pub mod engine_world_view;
mod host_io;
pub(crate) mod humanoid_motion;
pub mod input_bridge;
mod input_sender;
mod isr_clock;
mod isr_sender;
pub mod join_cli;
pub mod join_coordinator;
pub mod live_physics;
mod live_ping;
pub mod live_runtime;
pub mod live_session;
pub mod login;
pub mod memory_budget;
mod memory_diagnostics;
mod memory_maintenance;
pub mod movement_math;
mod movement_queue;
pub mod native;
mod network;
mod owned_part_dynamics;
mod owned_part_poses;
mod owned_part_scene;
pub mod physics_codec;
pub mod physics_properties;
pub mod physics_sender;
pub mod ping_responder;
mod platform_content;
pub mod program_check;
mod received_world_ready;
pub mod render_assets;
pub mod render_projection;
mod roblox_content;
pub mod runtime_owner;
pub mod runtime_sources;
#[cfg(feature = "rust-host")]
pub mod rust_host;
pub mod session_integrity;
pub mod session_ui;
mod test_limits;
pub mod ui_preview;
pub mod ui_server;

mod script_catalog;

mod attribute_receipts;
mod stage_timing;
