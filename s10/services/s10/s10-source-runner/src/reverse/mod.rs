//! Reverse ETL: send s10 envelopes back to vendor APIs.
//!
//! OFF BY DEFAULT. It only runs when all of these are true:
//!   1. `S10_REVERSE_ETL=<vendor>` env var (e.g. "meta-capi")
//!   2. `S10_CONFIRM_REVERSE_ETL=1` (or `--confirm-reverse-etl` CLI flag)
//!   3. The vendor is listed under `reverse_etl:` with `enabled: true` in the
//!      sources registry, read from the path in `S10_SOURCES_REGISTRY` (see
//!      `services/s10-sources/registry.yaml`). No file means no reverse ETL.
//!
//! Why three checks: this is the one thing s10 does that we can't undo. Once
//! we send a conversion event to Meta CAPI, we can't take it back.

pub mod meta_capi;

#[derive(Debug, thiserror::Error)]
pub enum ReverseEtlError {
    #[error("reverse ETL refused: confirmation flag missing (set S10_CONFIRM_REVERSE_ETL=1 or pass --confirm-reverse-etl)")]
    Unconfirmed,
    #[error("reverse ETL refused: vendor {0:?} not enabled in services/s10-sources/registry.yaml")]
    NotEnabled(String),
    #[error("reverse ETL refused: unknown vendor {0:?}")]
    UnknownVendor(String),
    #[error("reverse ETL transport error: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("reverse ETL config error: {0}")]
    Config(String),
}

/// The part of registry.yaml this module reads.
#[derive(serde::Deserialize)]
struct Registry {
    #[serde(default)]
    reverse_etl: Vec<RegistryTarget>,
}

#[derive(serde::Deserialize)]
struct RegistryTarget {
    name: String,
    #[serde(default)]
    enabled: bool,
}

/// Gate 3: is `vendor` listed and enabled in the registry YAML?
pub fn check_registry(registry_yaml: &str, vendor: &str) -> Result<(), ReverseEtlError> {
    let registry: Registry = serde_yaml::from_str(registry_yaml)
        .map_err(|e| ReverseEtlError::Config(format!("registry.yaml: {e}")))?;
    let target = registry
        .reverse_etl
        .iter()
        .find(|t| t.name == vendor)
        .ok_or_else(|| ReverseEtlError::UnknownVendor(vendor.to_string()))?;
    if target.enabled {
        Ok(())
    } else {
        Err(ReverseEtlError::NotEnabled(vendor.to_string()))
    }
}

/// Gate 3, reading the registry from `S10_SOURCES_REGISTRY`.
pub fn assert_enabled_in_registry(vendor: &str) -> Result<(), ReverseEtlError> {
    let path = std::env::var("S10_SOURCES_REGISTRY")
        .map_err(|_| ReverseEtlError::Config("S10_SOURCES_REGISTRY is not set".to_string()))?;
    let yaml = std::fs::read_to_string(&path)
        .map_err(|e| ReverseEtlError::Config(format!("read {path}: {e}")))?;
    check_registry(&yaml, vendor)
}

/// Gates 1 and 2: returns Ok(()) only if the confirmation flag is set.
pub fn assert_confirmed() -> Result<(), ReverseEtlError> {
    let env = std::env::var("S10_CONFIRM_REVERSE_ETL").unwrap_or_default();
    let cli_flag = std::env::args().any(|a| a == "--confirm-reverse-etl");
    if env == "1" || env.eq_ignore_ascii_case("true") || cli_flag {
        Ok(())
    } else {
        Err(ReverseEtlError::Unconfirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGISTRY: &str = "
sources: []
reverse_etl:
  - name: meta-capi
    enabled: false
  - name: google-ads
    enabled: true
";

    #[test]
    fn only_listed_and_enabled_vendors_pass() {
        assert!(check_registry(REGISTRY, "google-ads").is_ok());
        assert!(matches!(
            check_registry(REGISTRY, "meta-capi"),
            Err(ReverseEtlError::NotEnabled(_))
        ));
        assert!(matches!(
            check_registry(REGISTRY, "tiktok"),
            Err(ReverseEtlError::UnknownVendor(_))
        ));
    }

    #[test]
    fn a_broken_or_empty_registry_refuses_everything() {
        assert!(check_registry("reverse_etl: [", "google-ads").is_err());
        assert!(check_registry("", "google-ads").is_err());
        assert!(check_registry("sources: []", "google-ads").is_err());
    }

    #[test]
    fn the_real_registry_keeps_meta_capi_off() {
        let yaml = include_str!("../../../../s10-sources/registry.yaml");
        assert!(matches!(
            check_registry(yaml, "meta-capi"),
            Err(ReverseEtlError::NotEnabled(_))
        ));
    }
}
