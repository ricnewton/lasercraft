//! Independent loopback fixture for an unverified discovery identity.
//! The bridge forwards TLS bytes unchanged to the standalone simulator; it
//! does not import production discovery encoding or simulator state.
use aes::Aes256;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use serde_json::{Value, json};
use std::{
    io,
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const BRIDGE_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const BACKEND_IP: Ipv4Addr = Ipv4Addr::LOCALHOST;
const DISCOVERY_PORT: u16 = 25353;
const TLS_PORT: u16 = 28900;
const FIRMWARE: &str = "m1-ultra-workflow-1";
const REQUEST_KEY: &[u8] = b"makeblockmakeblockmakeblock-2025";
const RESPONSE_KEY: &[u8] = b"makeblocsdbfjssjkkejqbcsdjfbqlla";

#[derive(Default, Clone, serde::Serialize)]
pub(crate) struct BridgeStats {
    pub discovery_requests: u64,
    pub discovery_responses: u64,
    pub tls_connections: u64,
    pub client_to_backend_bytes: u64,
    pub backend_to_client_bytes: u64,
}

pub(crate) struct UnverifiedDevice {
    stop: Arc<AtomicBool>,
    udp: Option<JoinHandle<()>>,
    tcp: Option<JoinHandle<()>>,
    stats: Arc<Mutex<BridgeStats>>,
}

impl UnverifiedDevice {
    pub(crate) fn start() -> io::Result<Self> {
        let udp = UdpSocket::bind((BRIDGE_IP, DISCOVERY_PORT))?;
        let tcp = TcpListener::bind((BRIDGE_IP, TLS_PORT))?;
        udp.set_read_timeout(Some(Duration::from_millis(100)))?;
        tcp.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Mutex::new(BridgeStats::default()));
        let udp_stop = Arc::clone(&stop);
        let udp_stats = Arc::clone(&stats);
        let udp_thread = thread::spawn(move || discovery_loop(udp, udp_stop, udp_stats));
        let tcp_stop = Arc::clone(&stop);
        let tcp_stats = Arc::clone(&stats);
        let tcp_thread = thread::spawn(move || bridge_loop(tcp, tcp_stop, tcp_stats));
        Ok(Self {
            stop,
            udp: Some(udp_thread),
            tcp: Some(tcp_thread),
            stats,
        })
    }

    pub(crate) fn stats(&self) -> BridgeStats {
        self.stats.lock().expect("bridge stats").clone()
    }
}

impl Drop for UnverifiedDevice {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.udp.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.tcp.take() {
            let _ = thread.join();
        }
    }
}

fn key(raw: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out[..raw.len()].copy_from_slice(raw);
    out
}

fn discovery_reply(frame: &[u8]) -> Option<Vec<u8>> {
    if !(32..=2048).contains(&frame.len()) || !frame.len().is_multiple_of(16) {
        return None;
    }
    let raw = cbc::Decryptor::<Aes256>::new(&key(REQUEST_KEY).into(), frame[..16].into())
        .decrypt_padded_vec_mut::<Pkcs7>(&frame[16..])
        .ok()?;
    let request: Value = serde_json::from_slice(&raw).ok()?;
    let data = &request["data"];
    if request["type"] != "deviceFind"
        || request["method"] != "request"
        || data["version"] != "1.0"
        || data["clientType"] != "atomnClient"
        || data["key"] != "makeblocsdbfjssjkkejqbcsdjfbqlla"
        || data["requestId"]
            .as_u64()
            .filter(|n| *n <= u32::MAX as u64)
            .is_none()
    {
        return None;
    }
    let reply = json!({"type":"deviceFind","method":"response","data":{
        "requestId":data["requestId"], "deviceIp":BRIDGE_IP.to_string(),
        "ip":BRIDGE_IP.to_string(), "version":"1.0", "deviceCode":"ZH009",
        "deviceId":"enrollment-loopback-bridge", "deviceSn":"ENROLLMENT-LOOPBACK-0001",
        "deviceName":"Enrollment M1 Ultra fixture", "firmwareVersion":FIRMWARE
    }});
    let iv: [u8; 16] = rand::random();
    let raw = serde_json::to_vec(&reply).ok()?;
    let cipher = cbc::Encryptor::<Aes256>::new(&key(RESPONSE_KEY).into(), &iv.into())
        .encrypt_padded_vec_mut::<Pkcs7>(&raw);
    let mut answer = iv.to_vec();
    answer.extend(cipher);
    Some(answer)
}

fn discovery_loop(socket: UdpSocket, stop: Arc<AtomicBool>, stats: Arc<Mutex<BridgeStats>>) {
    let mut frame = [0; 4096];
    while !stop.load(Ordering::Acquire) {
        let Ok((length, peer)) = socket.recv_from(&mut frame) else {
            continue;
        };
        stats.lock().expect("bridge stats").discovery_requests += 1;
        if !peer.ip().is_loopback() {
            continue;
        }
        if let Some(reply) = discovery_reply(&frame[..length])
            && socket.send_to(&reply, peer).is_ok()
        {
            stats.lock().expect("bridge stats").discovery_responses += 1;
        }
    }
}

fn bridge_loop(listener: TcpListener, stop: Arc<AtomicBool>, stats: Arc<Mutex<BridgeStats>>) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((client, peer)) if peer.ip().is_loopback() => {
                stats.lock().expect("bridge stats").tls_connections += 1;
                let stats = Arc::clone(&stats);
                thread::spawn(move || {
                    let _ = forward(client, stats);
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }
}

fn forward(mut client: TcpStream, stats: Arc<Mutex<BridgeStats>>) -> io::Result<()> {
    let backend = TcpStream::connect_timeout(
        &SocketAddr::from((BACKEND_IP, TLS_PORT)),
        Duration::from_secs(2),
    )?;
    client.set_read_timeout(Some(Duration::from_secs(30)))?;
    backend.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut client_read = client.try_clone()?;
    let mut backend_write = backend.try_clone()?;
    let upstream = thread::spawn(move || {
        let copied = io::copy(&mut client_read, &mut backend_write).unwrap_or(0);
        let _ = backend_write.shutdown(Shutdown::Write);
        copied
    });
    let downstream = io::copy(&mut backend.try_clone()?, &mut client).unwrap_or(0);
    let _ = client.shutdown(Shutdown::Write);
    let upstream = upstream.join().unwrap_or(0);
    let mut stats = stats.lock().expect("bridge stats");
    stats.client_to_backend_bytes += upstream;
    stats.backend_to_client_bytes += downstream;
    Ok(())
}
