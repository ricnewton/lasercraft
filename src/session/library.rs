//! Library service state: application preferences, the online material
//! library and access to ancillary network services.
use super::*;

pub(super) struct LibraryState {
    pub(super) network_services: NetworkServices,
    pub(super) preferences: crate::app_preferences::Preferences,
    pub(super) material_download: MaterialDownloadStatus,
    pub(super) online_materials: bool,
    pub(super) material_provider: Option<Arc<dyn crate::material_provider::MaterialProvider>>,
    /// Crash recovery copies, for an application session only.
    pub(super) recovery: Option<Arc<crate::recovery::RecoveryStore>>,
}

impl SessionHandle {
    pub fn preferences(&self) -> crate::app_preferences::PreferenceSnapshot {
        self.with_state(|s| s.library.preferences.snapshot())
    }
}
