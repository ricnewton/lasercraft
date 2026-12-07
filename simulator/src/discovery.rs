//! Independent source-derived Studio V2 UDP discovery adapter.
use crate::{runtime::Shared, wire};
use aes::Aes256;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use rand::RngCore;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
};
use tokio::net::UdpSocket;
pub const PORTS: [u16; 2] = [25353, 25454];
pub const GROUPS: [(Ipv4Addr, u16); 4] = [
    (Ipv4Addr::new(224, 0, 0, 251), 5353),
    (Ipv4Addr::new(224, 0, 0, 252), 5354),
    (Ipv4Addr::new(239, 0, 1, 251), 25353),
    (Ipv4Addr::new(239, 0, 1, 252), 25354),
];
/// Enumerate active IPv4 adapters using nix's safe getifaddrs wrapper.
/// Loopback is included so local clients work alongside VM/LAN clients.
#[cfg(target_os = "linux")]
pub fn interfaces() -> Result<Vec<Ipv4Addr>, String> {
    use nix::{ifaddrs::getifaddrs, net::if_::InterfaceFlags};
    let mut addresses = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for interface in getifaddrs().map_err(|e| e.to_string())? {
        if !interface.flags.contains(InterfaceFlags::IFF_UP)
            || !interface
                .flags
                .intersects(InterfaceFlags::IFF_MULTICAST | InterfaceFlags::IFF_LOOPBACK)
        {
            continue;
        }
        if let Some(address) = interface
            .address
            .and_then(|a| a.as_sockaddr_in().map(|a| a.ip()))
            && !address.is_unspecified()
            && !address.is_multicast()
            && seen.insert(interface.interface_name)
        {
            addresses.push(address);
        }
    }
    addresses.sort_unstable();
    addresses.dedup();
    // Prefer a real adapter when selecting the fallback guest profile address.
    addresses.sort_by_key(Ipv4Addr::is_loopback);
    Ok(addresses)
}

/// Enumerate active IPv4 adapters on macOS and Windows, loopback included.
#[cfg(not(target_os = "linux"))]
pub fn interfaces() -> Result<Vec<Ipv4Addr>, String> {
    let mut addresses: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|interface| interface.is_oper_up() || interface.is_loopback())
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(address) => Some(address.ip),
            if_addrs::IfAddr::V6(_) => None,
        })
        .filter(|address| !address.is_unspecified() && !address.is_multicast())
        .collect();
    addresses.sort_unstable();
    addresses.dedup();
    addresses.sort_by_key(Ipv4Addr::is_loopback);
    Ok(addresses)
}

/// UDP connect selects the kernel route without sending any packet.
fn client_address(peer: std::net::SocketAddr) -> Result<Ipv4Addr, String> {
    let socket =
        std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| e.to_string())?;
    socket.connect(peer).map_err(|e| e.to_string())?;
    match socket.local_addr().map_err(|e| e.to_string())?.ip() {
        std::net::IpAddr::V4(ip) => Ok(ip),
        _ => Err("discovery requires IPv4".into()),
    }
}

fn key(bytes: &[u8]) -> [u8; 32] {
    let mut k = [0; 32];
    k[..bytes.len()].copy_from_slice(bytes);
    k
}
fn response(
    frame: &[u8],
    address: Ipv4Addr,
    version: &str,
) -> Result<(Vec<u8>, Value, Value), String> {
    if !(32..=2048).contains(&frame.len()) || !frame.len().is_multiple_of(16) {
        return Err("discovery frame length".into());
    }
    let raw = cbc::Decryptor::<Aes256>::new(
        &key(b"makeblockmakeblockmakeblock-2025").into(),
        frame[..16].into(),
    )
    .decrypt_padded_vec_mut::<Pkcs7>(&frame[16..])
    .map_err(|_| "discovery padding")?;
    let r = wire::parse(&raw)?;
    let data = &r["data"];
    if r.as_object().map(|o| o.len()) != Some(3)
        || r["type"] != "deviceFind"
        || r["method"] != "request"
        || data.as_object().map(|o| o.len()) != Some(4)
        || data["version"] != "1.0"
        || data["clientType"] != "atomnClient"
        || data["key"] != "makeblocsdbfjssjkkejqbcsdjfbqlla"
        || data["requestId"]
            .as_u64()
            .filter(|n| *n <= u32::MAX as u64)
            .is_none()
    {
        return Err("discovery request schema".into());
    }
    let reply = json!({"type":"deviceFind","method":"response","data":{"requestId":data["requestId"],"deviceIp":address.to_string(),"ip":address.to_string(),"version":"1.0","deviceCode":"ZH009","deviceId":"lasercraft-simulator","deviceSn":"SIMULATOR-M1-ULTRA-0001","deviceName":"Lasercraft M1 Ultra simulator","firmwareVersion":version}});
    let mut iv = [0u8; 16];
    rand::rng().fill_bytes(&mut iv);
    let raw = serde_json::to_vec(&reply).map_err(|e| e.to_string())?;
    let encrypted =
        cbc::Encryptor::<Aes256>::new(&key(b"makeblocsdbfjssjkkejqbcsdjfbqlla").into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(&raw);
    let mut bytes = iv.to_vec();
    bytes.extend(encrypted);
    Ok((bytes, r, reply))
}
/// The encrypted reply to one request datagram, for in-memory discovery.
pub fn reply(frame: &[u8], address: Ipv4Addr, version: &str) -> Result<Vec<u8>, String> {
    response(frame, address, version).map(|(reply, ..)| reply)
}
pub fn sockets(shared: &Arc<Shared>) -> Result<Vec<UdpSocket>, String> {
    let config = &shared.config;
    let interfaces = if config.automatic_network {
        interfaces()?
    } else {
        vec![config.advertise]
    };
    let mut ports = PORTS.to_vec();
    if config.multicast {
        ports.extend(GROUPS.map(|(_, p)| p));
    }
    ports.sort_unstable();
    ports.dedup();
    let mut out = Vec::new();
    for port in ports {
        let s = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )
        .map_err(|e| e.to_string())?;
        if port == 5353 || port == 5354 {
            s.set_reuse_address(true).map_err(|e| e.to_string())?;
            #[cfg(target_os = "linux")]
            s.set_multicast_all_v4(false).map_err(|e| e.to_string())?;
            // mDNSResponder already holds 5353 with SO_REUSEPORT.
            #[cfg(target_os = "macos")]
            s.set_reuse_port(true).map_err(|e| e.to_string())?;
        }
        s.bind(&SocketAddrV4::new(config.bind, port).into())
            .map_err(|e| format!("Discovery port {port}: {e}"))?;
        if config.multicast {
            for (group, p) in GROUPS {
                if p == port {
                    for address in &interfaces {
                        s.join_multicast_v4(&group, address).map_err(|e| {
                            format!("Discovery multicast {group} on {address}: {e}")
                        })?;
                    }
                }
            }
        }
        s.set_nonblocking(true).map_err(|e| e.to_string())?;
        out.push(UdpSocket::from_std(s.into()).map_err(|e| e.to_string())?);
    }
    Ok(out)
}
pub async fn serve(socket: UdpSocket, shared: Arc<Shared>) {
    let mut buffer = [0u8; 4096];
    let shared_mdns = shared.config.multicast
        && socket
            .local_addr()
            .is_ok_and(|a| matches!(a.port(), 5353 | 5354));
    while let Ok((n, peer)) = socket.recv_from(&mut buffer).await {
        if shared_mdns && (!(32..=2048).contains(&n) || !n.is_multiple_of(16)) {
            shared.event("discovery_ignored_shape", json!({}));
            continue;
        }
        let version = shared.state.lock().unwrap().machine.state["installed_firmware"]
            .as_str()
            .unwrap_or(wire::VERSION)
            .to_owned();
        let address = if shared.config.automatic_network {
            match client_address(peer) {
                Ok(address) => address,
                Err(error) => {
                    shared.event("discovery_refused", json!({"reason":error}));
                    continue;
                }
            }
        } else {
            shared.config.advertise
        };
        match response(&buffer[..n], address, &version) {
            Ok((reply, request, decoded)) => {
                shared.observer.lock().unwrap().frame(
                    "client → simulator",
                    "UDP discovery",
                    &buffer[..n],
                    0,
                    Some(&request),
                );
                if socket.send_to(&reply, peer).await.is_ok() {
                    shared.observer.lock().unwrap().frame(
                        "simulator → client",
                        "UDP discovery",
                        &reply,
                        0,
                        Some(&decoded),
                    );
                    shared.event(
                        "discovery_response",
                        json!({"request_id":request["data"]["requestId"],"peer_port":peer.port()}),
                    );
                }
            }
            Err(e) => {
                shared.event("discovery_refused", json!({"reason":e}));
            }
        }
    }
}
