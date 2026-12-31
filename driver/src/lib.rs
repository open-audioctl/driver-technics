//! Out-of-process `open-audioctl` vendor driver for Technics Bluetooth earbuds (`EAH-AZ100`).

pub mod assets;
pub mod firmware_job;
pub mod i18n;
mod session;
pub mod snapshots;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use open_audioctl_contract::{
    AssetData, AssetProvider, AudioDeviceDriver, AudioDeviceSession, BoxFuture, ContractError,
    DeviceDescriptor, DeviceVisual, DiscoveredDevice, DiscoveredTransport, EventSink,
    LocaleCatalog, MatchedDevice,
};
use open_audioctl_driver_runtime::{
    ActiveJobTracker, FirmwareCheckCache, LocalPngAssetStore, TokioClock,
};
use open_audioctl_technics::{ModelSpec, match_model};
use open_audioctl_transport::{ByteStream, Clock};

use crate::assets::{asset_store_with_root, default_asset_store};
use crate::firmware_job::CachedCloudCheck;
use crate::session::TechnicsSession;

/// Operating mode of [`TechnicsDriver`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TechnicsDriverMode {
    /// Live mode backed by Linux Bluetooth RFCOMM (ch 21) + `BlueZ` BLE GATT fallback.
    Live,
    /// Deterministic offline fixture mode backed by `FixtureRaceStream`.
    Fixture {
        /// Optional fixture directory containing optional `sdm.xml` / `vp.xml`.
        dir: PathBuf,
    },
}

/// Custom stream factory for deterministic unit/conformance tests.
pub type StreamFactory = Arc<
    dyn Fn(&MatchedDevice, &'static ModelSpec) -> Result<Box<dyn ByteStream>, ContractError>
        + Send
        + Sync,
>;

/// Technics `open-audioctl` driver implementing [`AudioDeviceDriver`] and [`AssetProvider`].
#[derive(Clone)]
pub struct TechnicsDriver {
    catalog: Arc<LocaleCatalog>,
    assets: LocalPngAssetStore,
    mode: TechnicsDriverMode,
    config_dir: Option<PathBuf>,
    cli_proxy: Option<String>,
    clock: Arc<dyn Clock>,
    fw_cache: FirmwareCheckCache<CachedCloudCheck>,
    job_tracker: ActiveJobTracker,
    stream_factory: Option<StreamFactory>,
}

impl fmt::Debug for TechnicsDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TechnicsDriver")
            .field("mode", &self.mode)
            .field("has_cli_proxy", &self.cli_proxy.is_some())
            .field("has_custom_factory", &self.stream_factory.is_some())
            .finish_non_exhaustive()
    }
}

impl TechnicsDriver {
    /// Construct a live [`TechnicsDriver`] using Linux Bluetooth transports.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn live() -> Result<Self, serde_json::Error> {
        Self::live_with_proxy(None)
    }

    /// Construct a live [`TechnicsDriver`] with an optional explicit CLI proxy override.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn live_with_proxy(proxy: Option<String>) -> Result<Self, serde_json::Error> {
        Ok(Self {
            catalog: Arc::new(i18n::load_catalog()?),
            assets: default_asset_store(),
            mode: TechnicsDriverMode::Live,
            config_dir: None,
            cli_proxy: proxy
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            clock: Arc::new(TokioClock::new()),
            fw_cache: FirmwareCheckCache::new(),
            job_tracker: ActiveJobTracker::new(),
            stream_factory: None,
        })
    }

    /// Construct an offline fixture [`TechnicsDriver`] backed by `FixtureRaceStream`.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn fixture(dir: impl Into<PathBuf>) -> Result<Self, serde_json::Error> {
        Ok(Self {
            catalog: Arc::new(i18n::load_catalog()?),
            assets: default_asset_store(),
            mode: TechnicsDriverMode::Fixture { dir: dir.into() },
            config_dir: None,
            cli_proxy: None,
            clock: Arc::new(TokioClock::new()),
            fw_cache: FirmwareCheckCache::new(),
            job_tracker: ActiveJobTracker::new(),
            stream_factory: None,
        })
    }

    /// Override the [`ActiveJobTracker`] shared with `serve_stdio_with_tracker`.
    #[must_use]
    pub fn with_job_tracker(mut self, tracker: ActiveJobTracker) -> Self {
        self.job_tracker = tracker;
        self
    }

    /// Override the local PNG asset root directory (for isolated tests).
    #[must_use]
    pub fn with_assets_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.assets = asset_store_with_root(root);
        self
    }

    /// Override the SDM configuration directory (for isolated tests).
    #[must_use]
    pub fn with_config_dir(mut self, dir: PathBuf) -> Self {
        self.config_dir = Some(dir);
        self
    }

    /// Override the SDM proxy URL (takes precedence over `technics-sdm.json` and env vars).
    #[must_use]
    pub fn with_proxy(mut self, proxy: Option<String>) -> Self {
        self.cli_proxy = proxy
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self
    }

    /// Construct a fixture driver backed by a custom [`StreamFactory`] for spy/protocol tests.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn with_stream_factory(factory: StreamFactory) -> Result<Self, serde_json::Error> {
        Ok(Self {
            catalog: Arc::new(i18n::load_catalog()?),
            assets: default_asset_store(),
            mode: TechnicsDriverMode::Fixture {
                dir: PathBuf::from("."),
            },
            config_dir: None,
            cli_proxy: None,
            clock: Arc::new(TokioClock::new()),
            fw_cache: FirmwareCheckCache::new(),
            job_tracker: ActiveJobTracker::new(),
            stream_factory: Some(factory),
        })
    }

    /// Return the active job tracker owned by this driver.
    #[must_use]
    pub fn job_tracker(&self) -> ActiveJobTracker {
        self.job_tracker.clone()
    }
}

impl AssetProvider for TechnicsDriver {
    fn get_asset(&self, asset_id: &str) -> Option<AssetData> {
        self.assets.get_asset(asset_id)
    }
}

impl AudioDeviceDriver for TechnicsDriver {
    fn driver_id(&self) -> &'static str {
        "technics"
    }

    fn probe(&self, candidate: &DiscoveredDevice) -> Option<DeviceDescriptor> {
        let spec = match_model(candidate)?;
        let DiscoveredTransport::Bluetooth { address, .. } = &candidate.transport else {
            return None;
        };
        let norm_addr = address.to_ascii_lowercase().replace(':', "-");
        let id = format!("technics:{}:{norm_addr}", spec.slug);
        Some(DeviceDescriptor {
            id,
            driver_id: self.driver_id().to_owned(),
            kind: spec.kind,
            vendor: spec.vendor.to_owned(),
            model: spec.slug.to_owned(),
            display_name: spec.display_name.to_owned(),
            address: address.clone(),
            visual: DeviceVisual {
                theme_icon: spec.theme_icon.to_owned(),
                asset_id: self.assets.asset_id_if_available(spec.asset_id),
            },
        })
    }

    fn open_session<'a>(
        &'a self,
        device: &'a MatchedDevice,
        events: EventSink,
    ) -> BoxFuture<'a, Result<Box<dyn AudioDeviceSession>, ContractError>> {
        Box::pin(async move {
            let session = TechnicsSession::open(self, device, events).await?;
            Ok(Box::new(session) as Box<dyn AudioDeviceSession>)
        })
    }
}
