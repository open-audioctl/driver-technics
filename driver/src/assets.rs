//! Allowlisted local PNG asset store constructors for Technics models.

use std::path::PathBuf;

use open_audioctl_driver_runtime::LocalPngAssetStore;
use open_audioctl_technics::EAH_AZ100;

const TECHNICS_ASSETS: &[(&str, &str)] = &[(EAH_AZ100.asset_id, "technics/eah-az100.png")];

/// Construct a [`LocalPngAssetStore`] rooted at `$XDG_DATA_HOME/open-audioctl/assets`
/// (falling back to `$HOME/.local/share/open-audioctl/assets`, or disabled when unset).
#[must_use]
pub fn default_asset_store() -> LocalPngAssetStore {
    LocalPngAssetStore::xdg_default(TECHNICS_ASSETS.iter().copied())
}

/// Construct a [`LocalPngAssetStore`] rooted at a custom directory (for isolated tests).
#[must_use]
pub fn asset_store_with_root(root: impl Into<PathBuf>) -> LocalPngAssetStore {
    LocalPngAssetStore::with_root(root, TECHNICS_ASSETS.iter().copied())
}

#[cfg(test)]
mod tests {
    use open_audioctl_driver_runtime::PNG_MAGIC;

    use super::*;

    #[test]
    fn returns_none_for_missing_or_unregistered_assets_and_loads_valid_png() {
        let tmp = std::env::temp_dir().join(format!(
            "open-audioctl-technics-assets-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let store = asset_store_with_root(&tmp);
        assert!(store.get_asset(EAH_AZ100.asset_id).is_none());
        assert!(store.asset_id_if_available(EAH_AZ100.asset_id).is_none());
        assert!(store.get_asset("../etc/passwd").is_none());

        let file = tmp.join("technics").join("eah-az100.png");
        std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        let mut fake_png = PNG_MAGIC.to_vec();
        fake_png.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
        std::fs::write(&file, &fake_png).expect("write png");

        let asset = store
            .get_asset(EAH_AZ100.asset_id)
            .expect("valid local png");
        assert_eq!(asset.mime_type, "image/png");
        assert_eq!(asset.bytes, fake_png);
        assert_eq!(
            store.asset_id_if_available(EAH_AZ100.asset_id).as_deref(),
            Some("technics/eah-az100")
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
