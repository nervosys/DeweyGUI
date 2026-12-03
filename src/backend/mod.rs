//! Backend abstraction for Dewey.
//!
//! Provides the egui/eframe backend for GPU-accelerated rendering via wgpu,
//! the agpu backend for Vulkan-first GPU rendering, and a test backend for
//! headless rendering and snapshot testing, and — behind the `mobile`
//! feature — a host for Android and iOS, `mobile_host`, whose logic lives in
//! [`mobile`] so that it is tested without a device. (`mobile_host` is named
//! rather than linked: it exists only with the feature, and the default doc
//! build could not resolve the link.)

#[cfg(feature = "agpu-backend")]
pub mod agpu_backend;
#[cfg(feature = "egui-backend")]
pub mod egui_backend;
pub mod image_buffer;
#[cfg(feature = "egui-backend")]
pub mod mobile;
#[cfg(feature = "mobile")]
pub mod mobile_host;
pub mod test;
pub mod web;

#[cfg(feature = "agpu-backend")]
pub use agpu_backend::AgpuProgram;
#[cfg(feature = "egui-backend")]
pub use egui_backend::EguiBackend;
pub use image_buffer::ImagePainter;
pub use test::TestBackend;
pub use web::WebPainter;
