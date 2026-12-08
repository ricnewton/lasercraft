//! What device discovery publishes, for every front end.
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPhase {
    #[default]
    Idle,
    Searching,
    Complete,
    Failed,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTrust {
    KnownSimulator,
    Unverified,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub id: String,
    pub address: Ipv4Addr,
    pub name: String,
    pub device_code: String,
    pub device_id: String,
    pub serial: String,
    pub firmware: String,
    pub trust: DeviceTrust,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoverySnapshot {
    pub generation: u64,
    pub phase: DiscoveryPhase,
    pub candidates: Vec<DiscoveredDevice>,
    pub error: Option<String>,
}
/// Unverified certificate observation, never a processing permission.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionReview {
    pub review_id: String,
    pub name: String,
    pub address: Ipv4Addr,
    pub certificate_sha256: String,
    pub discovery_generation: u64,
    pub connection_epoch: u64,
}
