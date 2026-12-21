//! Build identity shared by the desktop app, helper, controller, relay and CLI.
//!
//! `product_version` alone is not a build identity: every component currently
//! reports `0.1.0`. The compiled values below bind an artifact to the source
//! revision, source state, cargo profile and target that produced it. The
//! external artifact manifest records the binary SHA256; this structure is the
//! in-binary half of the same identity.

use serde::{Deserialize, Serialize};

use crate::version::{VersionSet, VERSIONS};

/// Whether the compiled source tree differed from the recorded revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    Clean,
    Dirty,
    Unknown,
}

impl SourceState {
    fn parse(value: &str) -> Self {
        match value {
            "clean" => Self::Clean,
            "dirty" => Self::Dirty,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildIdentity {
    pub product_version: String,
    /// Single human-readable identity, for example
    /// `0.1.0+git.3218b28788c6.clean.release.aarch64-apple-darwin`.
    pub build_id: String,
    pub git_revision: String,
    pub git_short: String,
    pub source_state: SourceState,
    pub profile: String,
    pub target: String,
    pub protocols: VersionSet,
}

impl BuildIdentity {
    /// `product_version` is supplied by the calling crate so that a component
    /// with an independently versioned package reports its own version.
    pub fn current(product_version: &str) -> Self {
        let git_revision = option_env!("MESHVIA_GIT_REV")
            .unwrap_or("unknown")
            .to_owned();
        let git_short = if git_revision.len() >= 12 && git_revision != "unknown" {
            git_revision[..12].to_owned()
        } else {
            git_revision.clone()
        };
        let source_state =
            SourceState::parse(option_env!("MESHVIA_GIT_STATE").unwrap_or("unknown"));
        let profile = option_env!("MESHVIA_BUILD_PROFILE")
            .unwrap_or("unknown")
            .to_owned();
        let target = option_env!("MESHVIA_BUILD_TARGET")
            .unwrap_or("unknown")
            .to_owned();
        let state = match source_state {
            SourceState::Clean => "clean",
            SourceState::Dirty => "dirty",
            SourceState::Unknown => "unknown",
        };
        let build_id = format!("{product_version}+git.{git_short}.{state}.{profile}.{target}");
        Self {
            product_version: product_version.to_owned(),
            build_id,
            git_revision,
            git_short,
            source_state,
            profile,
            target,
            protocols: VERSIONS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_identity_contains_product_revision_state_and_profile() {
        let identity = BuildIdentity::current("9.9.9");
        assert_eq!(identity.product_version, "9.9.9");
        assert!(identity.build_id.starts_with("9.9.9+git."));
        assert!(identity.build_id.contains(&identity.profile));
        assert!(!identity.git_revision.is_empty());
        if identity.git_revision != "unknown" {
            assert_eq!(identity.git_revision.len(), 40);
            assert_eq!(identity.git_short.len(), 12);
        }
        assert!(matches!(
            identity.source_state,
            SourceState::Clean | SourceState::Dirty | SourceState::Unknown
        ));
    }

    #[test]
    fn build_identity_serializes_all_required_fields() {
        let identity = BuildIdentity::current("0.1.0");
        let json = serde_json::to_value(&identity).unwrap();
        for field in [
            "product_version",
            "build_id",
            "git_revision",
            "git_short",
            "source_state",
            "profile",
            "target",
            "protocols",
        ] {
            assert!(json.get(field).is_some(), "missing {field}");
        }
        assert_eq!(json["protocols"]["control_protocol"]["major"], 1);
    }
}
