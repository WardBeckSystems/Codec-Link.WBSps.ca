// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network of the codec links: RTP over UDP to one far address (unicast) or a group (multicast), and HTTP: the
//! sender is a streaming-server source (HTTP PUT, the protocol of the common open-source streaming servers), the
//! receiver an HTTP GET of a stream URL.
//!
//! Why a separate file: the sockets are one job, apart from the codecs (opus.rs, gst.rs) and the link (link.rs).

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Gives `s` in base64 (RFC 4648, with padding). Why: the HTTP source logs in with Basic authorization.
pub(crate) fn base64(s: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in s.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            o.push(if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    o
}

/// Gives the request that opens an HTTP source on a streaming server: PUT of `mount`, its type, and the login.
///
/// Why: the streaming servers take a source as an HTTP PUT with Basic authorization (user "source") and then the
/// stream as the body, with no length.
pub(crate) fn source_request(host: &str, mount: &str, password: &str, mime: &str, name: &str) -> String {
    format!(
        "PUT {mount} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Basic {}\r\nUser-Agent: Ward-Beck Codec Link\r\nContent-Type: {mime}\r\nIce-Public: 0\r\nIce-Name: {name}\r\nExpect: 100-continue\r\n\r\n",
        base64(format!("source:{password}").as_bytes())
    )
}

/// Where a sending link sends. Why: link.rs writes each packet (RTP) or chunk (HTTP) to it.
pub(crate) enum Sink {
    Udp(UdpSocket, SocketAddr),
    Http(TcpStream),
}

/// Gives the address of `host:port` (a name is looked up once). Why: the far end is often a name on the internet.
pub(crate) fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port).to_socket_addrs().map_err(|e| format!("{host}: {e}"))?.find(SocketAddr::is_ipv4).ok_or(format!("{host}: no IPv4 address"))
}

impl Sink {
    /// Opens a UDP socket for `host:port`; a multicast group gets `ttl` and leaves by the Tap's interface.
    /// Why: an RTP link sends from a socket of its own.
    pub(crate) fn udp(host: &str, port: u16, ttl: u32) -> Result<Sink, String> {
        let to = resolve(host, port)?;
        let multicast = matches!(to.ip(), IpAddr::V4(a) if a.is_multicast());
        let bind = if multicast { wbs_net::host_v4() } else { Ipv4Addr::UNSPECIFIED };
        let s = UdpSocket::bind((bind, 0)).map_err(|e| format!("UDP: {e}"))?;
        if multicast {
            let _ = s.set_multicast_ttl_v4(ttl);
        }
        Ok(Sink::Udp(s, to))
    }

    /// Opens the HTTP source: connects, sends the PUT, and waits for 100 or 200. Why: see `source_request`.
    pub(crate) fn http(host: &str, port: u16, mount: &str, password: &str, mime: &str, name: &str) -> Result<Sink, String> {
        let to = resolve(host, port)?;
        let mut s = TcpStream::connect_timeout(&to, Duration::from_secs(5)).map_err(|e| format!("{host}:{port}: {e}"))?;
        s.set_write_timeout(Some(Duration::from_secs(2))).ok();
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        s.write_all(source_request(host, mount, password, mime, name).as_bytes()).map_err(|e| e.to_string())?;
        let mut head = [0u8; 512];
        let n = s.read(&mut head).map_err(|e| format!("the server did not answer: {e}"))?;
        let line = String::from_utf8_lossy(&head[..n]).lines().next().unwrap_or("").to_string();
        if !(line.contains(" 100") || line.contains(" 200")) {
            return Err(format!("the server: {line}"));
        }
        s.set_nodelay(true).ok();
        Ok(Sink::Http(s))
    }

    /// Sends one packet or chunk. Why: link.rs calls it for each; an error ends an HTTP source (it opens again).
    pub(crate) fn send(&mut self, b: &[u8]) -> Result<(), String> {
        match self {
            Sink::Udp(s, to) => s.send_to(b, *to).map(|_| ()).map_err(|e| e.to_string()),
            Sink::Http(s) => s.write_all(b).map_err(|e| e.to_string()),
        }
    }
}

/// Receives RTP on `port` (and joins `group` when it is a multicast address) until `stop`; each packet goes to
/// `out` with its arrival time. Why: link.rs reads them on its own thread, and the socket never blocks the stop.
pub(crate) fn udp_source(port: u16, group: Option<Ipv4Addr>, out: Sender<(Vec<u8>, Instant)>, stop: Arc<AtomicBool>) -> Result<(), String> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).map_err(|e| format!("UDP port {port}: {e}"))?;
    if let Some(g) = group {
        s.join_multicast_v4(&g, &wbs_net::host_v4()).map_err(|e| format!("join {g}: {e}"))?;
    }
    s.set_read_timeout(Some(Duration::from_millis(100))).ok();
    wbs_common::spawn_named("codec-udp-rx", move || {
        let mut buf = vec![0u8; 65536];
        while !stop.load(Ordering::Relaxed) {
            if let Ok((n, _)) = s.recv_from(&mut buf) {
                if out.send((buf[..n].to_vec(), Instant::now())).is_err() {
                    break;
                }
            }
        }
    });
    Ok(())
}

/// Reads the HTTP stream at `url` until `stop`, in chunks to `out`; a broken stream opens again after 2 s, and each
/// error goes to `err`. Why: a station's stream or a far codec's HTTP output is one endless GET.
pub(crate) fn http_source(url: String, out: Sender<(Vec<u8>, Instant)>, stop: Arc<AtomicBool>, err: Arc<std::sync::Mutex<String>>) {
    wbs_common::spawn_named("codec-http-rx", move || {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout_read(Duration::from_secs(5)).build();
        while !stop.load(Ordering::Relaxed) {
            match agent.get(&url).call() {
                Ok(r) => {
                    err.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    let mut rd = r.into_reader();
                    let mut buf = vec![0u8; 8192];
                    while !stop.load(Ordering::Relaxed) {
                        match rd.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if out.send((buf[..n].to_vec(), Instant::now())).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
                Err(e) => *err.lock().unwrap_or_else(|e| e.into_inner()) = format!("{url}: {e}"),
            }
            for _ in 0..20 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_of_rfc4648() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn the_source_request_logs_in_as_source() {
        let r = source_request("radio.example", "/live.mp3", "hackme", "audio/mpeg", "LINK 1");
        assert!(r.starts_with("PUT /live.mp3 HTTP/1.1\r\n"));
        assert!(r.contains(&format!("Authorization: Basic {}\r\n", base64(b"source:hackme"))));
        assert!(r.contains("Content-Type: audio/mpeg\r\n") && r.ends_with("\r\n\r\n"));
    }

    #[test]
    fn an_http_source_streams_to_a_server() {
        // A server on this machine that answers 200 and keeps what it gets.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let got = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut req = vec![0u8; 1024];
            let n = c.read(&mut req).unwrap();
            c.write_all(b"HTTP/1.0 200 OK\r\n\r\n").unwrap();
            let mut body = Vec::new();
            c.read_to_end(&mut body).unwrap();
            (String::from_utf8_lossy(&req[..n]).to_string(), body)
        });
        let mut s = Sink::http("127.0.0.1", port, "/m", "pw", "audio/mpeg", "L1").unwrap();
        s.send(b"frame1").unwrap();
        s.send(b"frame2").unwrap();
        drop(s);
        let (req, body) = got.join().unwrap();
        assert!(req.starts_with("PUT /m "));
        assert_eq!(body, b"frame1frame2");
    }
}
