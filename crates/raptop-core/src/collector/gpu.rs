//! # 🎮 GPUs
//!
//! Collects every GPU the machine has into vendor-neutral
//! [`GpuSnapshot`](crate::models::GpuSnapshot)s. Each vendor has its own
//! submodule:
//!
//! - [`intel`] — `i915` and `xe`, from `/sys/class/drm`

mod intel;

pub(super) use intel::{GpuTracker, add_package_temperature};
