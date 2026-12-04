// SPDX-License-Identifier: AGPL-3.0-only
//! Optional Vulkan visualization. The audio and scoring engines remain
//! authoritative; rendering only observes their state.
mod adapter;
mod attacks;
mod dmabuf;
pub mod editor;
pub mod media;
pub mod preferences;
pub(crate) mod presentation;
mod scene;
mod studio;
mod telemetry;
mod vulkan;
mod worker;
pub use worker::Controller;
