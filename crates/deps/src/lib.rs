//! Discovers installed dependencies and plans framework code generation.

pub use easypp_provision::{conan, dependency, git};

pub mod cmake;
pub mod codegen;
pub mod gettext;
pub mod glib;
pub mod gsettings;
pub mod kde;
pub mod protobuf;
pub mod qt;
pub mod requirements;
pub mod scripted;
pub mod soap;
pub mod system;
