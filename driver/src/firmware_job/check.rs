//! Panasonic SDM cloud update checks, fixture XML fallback, and effective SDM configuration.

use std::path::Path;
use std::sync::PoisonError;

use open_audioctl_driver_runtime::CancelFlag;
use open_audioctl_technics::{
    FirmwareError, TechnicsDeviceIdentity, assess_update, fetch_sdm_release_blocking,
    fetch_sdm_vp_packages_blocking, load_sdm_config_from_dir, parse_sdm_vp_xml, parse_sdm_xml,
};

use super::{CachedCloudCheck, CheckErrorKind, FirmwareController, firmware_error_i18n_key};

const FIXTURE_SDM_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><PrgRes><Target name=\"BT\" ver=\"00104000\">",
    "<URI no=\"1\" crc=\"2be1eadc\" size=\"00217f20\">",
    "https://appsdmfdl.svrpf.jp/dl/EAH-AZ100/BT_00104000/EAH-AZ100_SW1.040_market_release.bin",
    "</URI></Target></PrgRes>"
);

const FIXTURE_VP_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"us-ascii\"?><PrgRes><Group ID=\"1\">",
    "<Target name=\"VG\" ver=\"00010000\">",
    "<URI no=\"JA\" crc=\"d3755a22\" size=\"00072070\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_JA_01.00.bin</URI>",
    "<URI no=\"EN\" crc=\"a88caf53\" size=\"00076dc0\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_EN_01.00.bin</URI>",
    "<URI no=\"RU\" crc=\"960aa08d\" size=\"000825f0\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_RU_01.00.bin</URI>",
    "<URI no=\"CMN\" crc=\"11223344\" size=\"00070000\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_CMN_01.00.bin</URI>",
    "<URI no=\"YUE\" crc=\"55667788\" size=\"00070000\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_YUE_01.00.bin</URI>",
    "</Target></Group></PrgRes>"
);

impl FirmwareController {
    /// Perform (or serve from 6h cache) a Panasonic SDM firmware + voice-pack check.
    pub async fn run_check(
        &self,
        identity: &TechnicsDeviceIdentity,
        force: bool,
    ) -> CachedCloudCheck {
        let fingerprint = hardware_fingerprint(identity);
        let now = self.clock.now();
        if !force && let Some(hit) = self.cache.get(&self.device_id, &fingerprint, now) {
            *self
                .last_check
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(hit.clone());
            return hit;
        }

        let result = if let Some(dir) = self.fixture_dir.as_deref() {
            load_fixture_cloud_check(dir)
        } else {
            let config_dir = self.config_dir.clone();
            let cli_proxy = self.cli_proxy.clone();
            let address = self.address.clone();
            let id_clone = identity.clone();
            tokio::task::spawn_blocking(move || {
                fetch_cloud_check_blocking(&config_dir, cli_proxy.as_deref(), &address, &id_clone)
            })
            .await
            .unwrap_or_else(|err| {
                eprintln!("open-audioctl-driver-technics: SDM check task failed: {err}");
                CachedCloudCheck {
                    release: None,
                    vp_packages: Vec::new(),
                    check_error: Some(CheckErrorKind::Failed("fw.error.failed")),
                }
            })
        };

        if result.check_error.is_none() {
            self.cache.insert(
                &self.device_id,
                fingerprint,
                result.clone(),
                self.clock.now(),
            );
        }
        let avail = assess_update(
            identity.clone(),
            result.release.clone(),
            None,
            result.vp_packages.clone(),
        )
        .update_available;
        *self
            .last_update_available
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = avail;
        *self
            .last_check
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(result.clone());
        result
    }
}

pub(super) fn load_effective_sdm_config(
    config_dir: &Path,
    cli_proxy: Option<&str>,
) -> Result<open_audioctl_technics::TechnicsSdmConfig, FirmwareError> {
    let mut cfg = load_sdm_config_from_dir(config_dir)?;
    if let Some(proxy) = cli_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.proxy = Some(proxy.to_owned());
    }
    Ok(cfg)
}

fn fetch_cloud_check_blocking(
    config_dir: &Path,
    cli_proxy: Option<&str>,
    address: &str,
    identity: &TechnicsDeviceIdentity,
) -> CachedCloudCheck {
    let cancel = CancelFlag::new();
    let cfg = match load_effective_sdm_config(config_dir, cli_proxy) {
        Ok(c) => c,
        Err(FirmwareError::ConfigMissing(_)) => {
            return CachedCloudCheck {
                release: None,
                vp_packages: Vec::new(),
                check_error: Some(CheckErrorKind::ConfigMissing),
            };
        }
        Err(err) => {
            eprintln!("open-audioctl-driver-technics: SDM config error: {err}");
            return CachedCloudCheck {
                release: None,
                vp_packages: Vec::new(),
                check_error: Some(CheckErrorKind::Failed(firmware_error_i18n_key(&err))),
            };
        }
    };
    match fetch_sdm_release_blocking(address, identity, &cfg, cancel.as_atomic()) {
        Ok(release) => {
            let vp_packages =
                fetch_sdm_vp_packages_blocking(address, identity, &cfg, cancel.as_atomic())
                    .unwrap_or_default();
            CachedCloudCheck {
                release: Some(release),
                vp_packages,
                check_error: None,
            }
        }
        Err(FirmwareError::ConfigMissing(_)) => CachedCloudCheck {
            release: None,
            vp_packages: Vec::new(),
            check_error: Some(CheckErrorKind::ConfigMissing),
        },
        Err(err) => {
            eprintln!("open-audioctl-driver-technics: SDM release check failed: {err}");
            CachedCloudCheck {
                release: None,
                vp_packages: Vec::new(),
                check_error: Some(CheckErrorKind::Failed(firmware_error_i18n_key(&err))),
            }
        }
    }
}

fn hardware_fingerprint(id: &TechnicsDeviceIdentity) -> String {
    format!(
        "{:?}:{}:{}:{}:{}",
        id.model_id,
        id.partner_exists,
        id.fw_left.as_deref().unwrap_or("-"),
        id.fw_right.as_deref().unwrap_or("-"),
        id.voice_lang.as_deref().unwrap_or("-"),
    )
}

pub(super) fn load_fixture_cloud_check(dir: &Path) -> CachedCloudCheck {
    let sdm_xml =
        std::fs::read_to_string(dir.join("sdm.xml")).unwrap_or_else(|_| FIXTURE_SDM_XML.to_owned());
    let vp_xml =
        std::fs::read_to_string(dir.join("vp.xml")).unwrap_or_else(|_| FIXTURE_VP_XML.to_owned());
    CachedCloudCheck {
        release: parse_sdm_xml(&sdm_xml).ok(),
        vp_packages: parse_sdm_vp_xml(&vp_xml).unwrap_or_default(),
        check_error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_proxy_overrides_sdm_config_proxy() {
        let dir = std::env::temp_dir().join(format!(
            "open-audioctl-technics-proxy-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp config dir");
        std::fs::write(dir.join("sdmcacert.pem"), "dummy-ca").expect("write ca");
        std::fs::write(
            dir.join("technics-sdm.json"),
            r#"{"username":"u","password":"p","proxy":"http://127.0.0.1:8080"}"#,
        )
        .expect("write sdm config");

        let from_file = load_effective_sdm_config(&dir, None).expect("config from file");
        assert_eq!(from_file.proxy.as_deref(), Some("http://127.0.0.1:8080"));

        let from_cli = load_effective_sdm_config(&dir, Some("socks5h://127.0.0.1:1080"))
            .expect("config with cli override");
        assert_eq!(from_cli.proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
