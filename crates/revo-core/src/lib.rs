//! Framework-neutral RevoStream domain models and services.

pub mod ipc;
pub mod models;
pub mod planner;
pub mod platform;
pub mod plugins;
pub mod service;
pub mod settings;
pub mod template;
pub mod transport;
pub mod wire;

#[cfg(test)]
#[path = "../build_version.rs"]
#[allow(dead_code)]
mod build_version;

#[cfg(test)]
mod build_version_tests {
    use super::build_version::{dev_version, label, pick_tag};

    #[test]
    fn builds_are_named_after_their_tag_or_time() {
        assert_eq!(dev_version(1_791_805_800), "dev-20261012-1150");
        assert_eq!(dev_version(1_709_164_800), "dev-20240229-0000");
        assert_eq!(dev_version(1_798_761_599), "dev-20261231-2359");
        assert_eq!(label("0.5.0"), "v0.5.0");
        assert_eq!(label("v1.2.0"), "v1.2.0");
        assert_eq!(label("build-20261205-1817"), "build-20261205-1817");
        let both = pick_tag("0.5.0\nbuild-20261205-1817");
        assert_eq!(both.as_deref(), Some("0.5.0"));
        assert_eq!(pick_tag("build-1").as_deref(), Some("build-1"));
        assert_eq!(pick_tag(""), None);
    }
}
