//! Phone upload for the bed photo: a one-page web server on the local network
//! that takes one photo from a phone's browser. The page's address carries a
//! one-time random token; anything without it is refused. The server stops
//! after the first photo, when dropped, or after `LIFETIME`.
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// How long the page waits for a photo.
pub const LIFETIME: Duration = Duration::from_secs(5 * 60);
/// The largest photo accepted, as the importer takes it.
pub const MAX_BYTES: usize = lasercraft::bed_photo::MAX_PHOTO_FILE_BYTES;
/// How long one request may take to arrive.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a waiting read checks for Stop.
const POLL: Duration = Duration::from_millis(250);
const MAX_HEAD: usize = 16 * 1024;

/// A running upload page; dropping it stops the server.
pub struct PhoneUpload {
    pub url: String,
    stop: Arc<AtomicBool>,
}

impl Drop for PhoneUpload {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// This computer's address on the local network: the one its default route
/// leaves from. Connecting a UDP socket sends nothing.
pub fn lan_address() -> io::Result<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect("192.0.2.1:9")?;
    let ip = socket.local_addr()?.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        return Err(io::Error::other("no network connection"));
    }
    Ok(ip)
}

/// Serve the upload page on `ip`. The receiver gets the photo's bytes, or
/// closes when the server stops without one.
pub fn start(
    ip: IpAddr,
    max_bytes: usize,
    lifetime: Duration,
) -> io::Result<(PhoneUpload, oneshot::Receiver<Vec<u8>>)> {
    let listener = TcpListener::bind((ip, 0))?;
    listener.set_nonblocking(true)?;
    let token = format!("{:032x}", rand::random::<u128>());
    let url = format!(
        "http://{}/{token}",
        SocketAddr::new(ip, listener.local_addr()?.port())
    );
    let stop = Arc::new(AtomicBool::new(false));
    let (send, receive) = oneshot::channel();
    let stopped = stop.clone();
    let path = format!("/{token}");
    std::thread::Builder::new()
        .name("phone-photo".into())
        .spawn(move || {
            let deadline = Instant::now() + lifetime;
            while !stopped.load(Ordering::Relaxed) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let until = deadline.min(Instant::now() + REQUEST_TIMEOUT);
                        let limits = Limits {
                            stop: &stopped,
                            until,
                        };
                        if let Some(photo) = answer(stream, &path, max_bytes, &limits) {
                            let _ = send.send(photo);
                            return;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        })?;
    Ok((PhoneUpload { url, stop }, receive))
}

/// When a request must give up: on Stop, or once its time is over.
struct Limits<'a> {
    stop: &'a AtomicBool,
    until: Instant,
}

impl Limits<'_> {
    /// Read some bytes, waiting no longer than the limits allow. A client
    /// that trickles bytes cannot keep the request open past `until`.
    fn read(&self, stream: &mut TcpStream, buffer: &mut [u8]) -> Option<usize> {
        loop {
            if self.stop.load(Ordering::Relaxed) || Instant::now() >= self.until {
                return None;
            }
            match stream.read(buffer) {
                Ok(n) => return Some(n),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return None,
            }
        }
    }

    fn read_exact(&self, stream: &mut TcpStream, mut buffer: &mut [u8]) -> Option<()> {
        while !buffer.is_empty() {
            let n = self.read(stream, buffer)?;
            if n == 0 {
                return None;
            }
            buffer = &mut buffer[n..];
        }
        Some(())
    }
}

/// Answer one request; a photo posted with the token is returned.
fn answer(mut stream: TcpStream, path: &str, max_bytes: usize, limits: &Limits) -> Option<Vec<u8>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(POLL)).ok()?;
    let mut buffer = Vec::new();
    let mut chunk = [0; 8192];
    let (post, target_ok, length, head) = loop {
        let n = limits.read(&mut stream, &mut chunk)?;
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&buffer) {
            Ok(httparse::Status::Complete(head)) => {
                let length = request
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-length"))
                    .and_then(|h| std::str::from_utf8(h.value).ok()?.trim().parse().ok());
                break (
                    request.method == Some("POST"),
                    request.path == Some(path),
                    length,
                    head,
                );
            }
            Ok(httparse::Status::Partial) if buffer.len() < MAX_HEAD => {}
            _ => return reply(stream, "400 Bad Request", "text/plain", "Bad request"),
        }
    };
    if !target_ok {
        return reply(stream, "404 Not Found", "text/plain", "Not found");
    }
    if !post {
        return reply(stream, "200 OK", "text/html; charset=utf-8", PAGE);
    }
    let Some(length) = length.filter(|&length: &usize| length <= max_bytes) else {
        return reply(
            stream,
            "413 Content Too Large",
            "text/plain",
            "The photo is too large",
        );
    };
    let mut body = buffer.split_off(head);
    body.truncate(length);
    if body.len() < length {
        let start = body.len();
        body.resize(length, 0);
        limits.read_exact(&mut stream, &mut body[start..])?;
    }
    if !matches!(
        image::guess_format(&body),
        Ok(image::ImageFormat::Jpeg | image::ImageFormat::Png | image::ImageFormat::WebP)
    ) {
        return reply(
            stream,
            "415 Unsupported Media Type",
            "text/plain",
            "Send a JPEG, PNG or WebP photo",
        );
    }
    reply(
        stream,
        "200 OK",
        "text/plain; charset=utf-8",
        "Photo sent. Mark the bed's corners on the computer.",
    );
    Some(body)
}

fn reply(mut stream: TcpStream, status: &str, kind: &str, body: &str) -> Option<Vec<u8>> {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    None
}

/// The phone's page: take a photo, scale it to at most 2400 pixels (which
/// also applies the camera's rotation) and send it back to the same address.
const PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Bed photo</title>
<style>body{font:18px system-ui,sans-serif;margin:24px;text-align:center}
label{display:block;padding:20px;border-radius:12px;background:#2f6fde;color:#fff}
input{display:none}</style></head>
<body><h1>Bed photo</h1>
<p>Take a photo of the whole bed from above, with all four corners in view.</p>
<label>Take photo<input id="photo" type="file" accept="image/*" capture="environment"></label>
<p id="status"></p>
<script>
const status = document.getElementById("status");
document.getElementById("photo").onchange = async (event) => {
  const file = event.target.files[0];
  if (!file) return;
  status.textContent = "Sending…";
  let body = file;
  try {
    const bitmap = await createImageBitmap(file);
    const scale = Math.min(1, 2400 / Math.max(bitmap.width, bitmap.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(bitmap.width * scale);
    canvas.height = Math.round(bitmap.height * scale);
    canvas.getContext("2d").drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    body = await new Promise((done) => canvas.toBlob((blob) => done(blob || file), "image/jpeg", 0.9));
  } catch (_) {}
  try {
    const response = await fetch(location.pathname, { method: "POST", body });
    status.textContent = await response.text();
  } catch (_) {
    status.textContent = "Could not send the photo. Is the phone on the same network as the computer?";
  }
};
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(4, 3, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    /// Send one request to the page and return the response.
    fn send(url: &str, method: &str, path: &str, body: &[u8], length: usize) -> String {
        let host = url.trim_start_matches("http://").split('/').next().unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {length}\r\n\r\n"
        )
        .unwrap();
        stream.write_all(body).unwrap();
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response);
        response
    }

    fn path(url: &str) -> String {
        format!("/{}", url.rsplit('/').next().unwrap())
    }

    #[test]
    fn phone_upload_takes_one_photo_with_the_token() {
        let (upload, mut received) =
            start(Ipv4Addr::LOCALHOST.into(), 1024 * 1024, LIFETIME).unwrap();
        let url = upload.url.clone();
        let token = path(&url);
        assert_eq!(token.len(), 33, "{url}");
        let page = send(&url, "GET", &token, b"", 0);
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains(r#"capture="environment""#));
        // No token, a wrong one, too large a photo or something not a photo:
        // refused, and the page keeps waiting.
        for (path, body, length, status) in [
            ("/".to_string(), png(), None, "404"),
            (format!("/{:032x}", 7), png(), None, "404"),
            (token.clone(), Vec::new(), Some(2 * 1024 * 1024), "413"),
            (token.clone(), b"not a photo".to_vec(), None, "415"),
        ] {
            let length = length.unwrap_or(body.len());
            let response = send(&url, "POST", &path, &body, length);
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{response}"
            );
        }
        assert!(received.try_recv().is_err());
        let photo = png();
        let response = send(&url, "POST", &token, &photo, photo.len());
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert_eq!(received.blocking_recv().unwrap(), photo);
        // One photo only: the server has stopped.
        let host = url.trim_start_matches("http://").split('/').next().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(host).is_ok() {
            assert!(Instant::now() < deadline, "server still listening");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn phone_upload_stops_when_dropped_or_out_of_time() {
        let (upload, received) = start(Ipv4Addr::LOCALHOST.into(), 1024, LIFETIME).unwrap();
        drop(upload);
        assert!(received.blocking_recv().is_err());
        let (_upload, received) =
            start(Ipv4Addr::LOCALHOST.into(), 1024, Duration::from_millis(100)).unwrap();
        assert!(received.blocking_recv().is_err());
    }

    #[test]
    fn phone_upload_stop_cuts_off_a_slow_request() {
        let (upload, received) = start(Ipv4Addr::LOCALHOST.into(), 1024, LIFETIME).unwrap();
        let host = upload
            .url
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap()
            .to_string();
        let mut stream = TcpStream::connect(&host).unwrap();
        // A client that sends a byte now and then, never finishing its request.
        let drip = std::thread::spawn(move || {
            for _ in 0..200 {
                if stream.write_all(b"G").is_err() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        });
        std::thread::sleep(Duration::from_millis(200));
        let stopped = Instant::now();
        drop(upload);
        assert!(received.blocking_recv().is_err());
        assert!(stopped.elapsed() < Duration::from_secs(2));
        assert!(drip.join().unwrap(), "the slow request was not cut off");
    }
}
