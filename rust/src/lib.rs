// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! M429 CODEC LINK (crate wbs-codec): MP3, AAC and Opus to and from one far address over the internet.
//!
//! Why: the user asked for it (XTM.WBSps.ca#123, the DSP audit of 2026-12-13): a remote commentary position, a
//! return feed to the studio, an IFB over the internet, a stream to a station's web player. The Tap had AES67 /
//! ST 2110-30 and WebRTC Opus, but no MP3 or AAC and no unicast RTP.
//!
//! Ten links (a rack of ten M429 modules). Each link has a send side (any flow → the codec → RTP unicast or
//! multicast, or an HTTP source on a streaming server) and a receive side (RTP on a port, or an HTTP stream URL →
//! the codec → the jitter buffer → the flow `wbs-codec-rx-<n>`, 48 kHz stereo).
//!
//! - `GET /api/codec`: every link's settings (no password) and counts; what GStreamer lacks.
//! - `POST /api/codec` `{"link": n, "name"?, "tx"?: {…}, "rx"?: {…}}`: changes the given fields of link n; the side
//!   whose settings changed starts again. Saved in codec.json.
//!
//! The decisions (XTM.WBSps.ca#123, written with their reasons in the README): Opus in the Tap (libopus, no
//! GStreamer needed); MP3 and AAC through a gst-launch-1.0 child that only codes, the network and loss handling in
//! the Tap; a lost MP3 / AAC packet is replaced by a repeat of the last one; jitter buffer 60 ms by default.
//!
//! Files: `link.rs` (the engine), `rtp.rs`, `opus.rs`, `gst.rs`, `net.rs`, `fifo.rs`, `store.rs`, `plugin.rs`.

mod fifo;
mod gst;
mod link;
mod net;
mod opus;
mod plugin;
mod rtp;
mod store;
#[cfg(test)]
mod loopback_tests;

pub use link::{rx_flow, Codec, LinkCfg, RxCfg, Transport, TxCfg};
pub use plugin::plug;

use link::{Run, Stats};
use serde_json::{json, Map, Value};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// The number of links. Why: a rack of ten M429 modules (the house rule: every rack ten modules wide).
pub const LINKS: usize = 10;

/// One link: its settings, its running sides and their counts.
struct Link {
    cfg: LinkCfg,
    tx: Option<Run>,
    rx: Option<Run>,
    tx_stats: Arc<Mutex<Stats>>,
    rx_stats: Arc<Mutex<Stats>>,
}

/// All links. Why: one lock for the settings; the counts have their own locks, which the threads write.
fn links() -> &'static Mutex<Vec<Link>> {
    static L: OnceLock<Mutex<Vec<Link>>> = OnceLock::new();
    L.get_or_init(|| {
        Mutex::new(
            store::load(LINKS)
                .into_iter()
                .map(|cfg| Link { cfg, tx: None, rx: None, tx_stats: Default::default(), rx_stats: Default::default() })
                .collect(),
        )
    })
}

/// Locks the links. Why: a panic in another thread must not stop the API.
fn lock() -> MutexGuard<'static, Vec<Link>> {
    links().lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives the label of link `n`'s receive flow: the user's name, else "CODEC LINK n". Why: the router lists it.
fn rx_label(n: usize, c: &LinkCfg) -> String {
    if c.name.is_empty() { format!("CODEC LINK {n}") } else { format!("CODEC {}", c.name) }
}

/// Starts the sides that are on and not running. Gives the runs that must stop (to drop outside the lock).
///
/// Why: plug() and each POST call it; a side whose settings changed was stopped before.
fn sync(all: &mut [Link]) {
    for (i, l) in all.iter_mut().enumerate() {
        let n = i + 1;
        if l.cfg.tx.on && l.tx.is_none() {
            l.tx = Some(link::start_tx(n, l.cfg.tx.clone(), l.tx_stats.clone()));
        }
        if l.cfg.rx.on && l.rx.is_none() {
            l.rx = Some(link::start_rx(n, l.cfg.rx.clone(), rx_label(n, &l.cfg), l.rx_stats.clone()));
        }
    }
}

/// Starts the links that codec.json has on. Why: plug() calls it at the start of the Tap.
pub(crate) fn start() {
    sync(&mut lock());
}

/// Gives GET /api/codec. Why: the M429 face draws each link from it.
pub fn status() -> Value {
    let all = lock();
    let links: Vec<Value> = all
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let mut v = store::to_json(&l.cfg);
            let has_pw = !l.cfg.tx.password.is_empty();
            v["n"] = json!(i + 1);
            v["tx"].as_object_mut().map(|o| o.remove("password"));
            v["tx"]["has_password"] = json!(has_pw);
            v["rx"]["flow"] = json!(link::rx_flow(i + 1));
            v["tx"]["stats"] = link::stats_json(&l.tx_stats.lock().unwrap_or_else(|e| e.into_inner()));
            v["rx"]["stats"] = link::stats_json(&l.rx_stats.lock().unwrap_or_else(|e| e.into_inner()));
            v
        })
        .collect();
    json!({
        "model": "M429",
        "links": links,
        "kbps": link::KBPS,
        "gstreamer": {"launch": gst::launch().to_string_lossy(), "missing": gst::missing()},
    })
}

/// Reads a text field. Why: each field's error names the field.
fn text(d: &Map<String, Value>, k: &str, max: usize) -> Result<Option<String>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(Value::String(s)) if s.chars().count() <= max => Ok(Some(s.trim().to_string())),
        Some(_) => Err(format!("{k}: a text of up to {max} characters")),
    }
}

/// Reads a whole number field within `lo ..= hi`. Why: ports, rates, jitter and TTL are bounded.
fn num(d: &Map<String, Value>, k: &str, lo: u64, hi: u64) -> Result<Option<u64>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_u64().filter(|x| (lo..=hi).contains(x)).map(Some).ok_or(format!("{k}: {lo} … {hi}")),
    }
}

/// Reads a yes/no field. Why: the ON keys.
fn flag(d: &Map<String, Value>, k: &str) -> Result<Option<bool>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(format!("{k}: true or false")),
    }
}

/// Gives the settings of a link after the fields of `d` (a POST body or a codec.json link), or the first error.
///
/// Why: POST /api/codec and store::load check every field the same way; nothing changes on an error.
pub(crate) fn apply(c: &LinkCfg, d: &Map<String, Value>) -> Result<LinkCfg, String> {
    let mut c = c.clone();
    if let Some(name) = text(d, "name", 8)? {
        c.name = name.to_uppercase();
    }
    if let Some(t) = d.get("tx") {
        let t = t.as_object().ok_or("tx: an object")?;
        let x = &mut c.tx;
        if let Some(v) = flag(t, "on")? { x.on = v; }
        if let Some(v) = text(t, "src", 128)? { x.src = v; }
        if let Some(v) = text(t, "codec", 8)? { x.codec = Codec::parse(&v).ok_or("tx.codec: opus, mp3, aac or ac3")?; }
        if let Some(v) = text(t, "transport", 8)? { x.transport = Transport::parse(&v).ok_or("tx.transport: rtp or http")?; }
        if let Some(v) = num(t, "kbps", 32, 320)? {
            x.kbps = *link::KBPS.iter().find(|k| **k as u64 == v).ok_or(format!("tx.kbps: one of {:?}", link::KBPS))?;
        }
        if let Some(v) = text(t, "host", 253)? {
            if v.chars().any(|ch| !(ch.is_ascii_alphanumeric() || ".-:".contains(ch))) { return Err("tx.host: a name or an address".into()); }
            x.host = v;
        }
        if let Some(v) = num(t, "port", 1, 65535)? { x.port = v as u16; }
        if let Some(v) = text(t, "mount", 64)? {
            if !v.starts_with('/') || v.contains(char::is_whitespace) { return Err("tx.mount: starts with /".into()); }
            x.mount = v;
        }
        if let Some(v) = text(t, "password", 64)? { x.password = v; }
        if let Some(v) = num(t, "ttl", 1, 255)? { x.ttl = v as u32; }
        // A/52 5.4.2.8: 1–31; 0 is reserved (a decoder reads it as 31), so it is refused here
        // A/85 7.3 FIXED, 7.4 PRESET, 7.5 AGILE
        if let Some(v) = text(t, "dialmode", 8)? {
            (x.agile, x.preset) = match v.to_ascii_lowercase().as_str() {
                "fixed" => (false, None),
                "agile" => (true, None),
                "preset" => (false, Some(x.preset.unwrap_or(0))),
                _ => return Err("tx.dialmode: fixed, preset or agile".into()),
            };
        }
        if let Some(p) = t.get("presets") {
            let a = p.as_array().filter(|a| a.len() == 4).ok_or("tx.presets: four dialnorms, A … D")?;
            for (i, v) in a.iter().enumerate() {
                x.presets[i] = v.as_u64().filter(|d| (1..=31).contains(d)).ok_or("tx.presets: each 1 … 31")? as u8;
            }
        }
        // the preset in use, A … D (or 1 … 4): PRESET mode. Why: the automation's switch (A/85 7.4)
        if let Some(p) = t.get("preset").filter(|p| !p.is_null()) {
            let i = match p {
                Value::String(s) if s.len() == 1 && ("A"..="D").contains(&s.to_ascii_uppercase().as_str()) => s.to_ascii_uppercase().as_bytes()[0] - b'A',
                _ => p.as_u64().filter(|n| (1..=4).contains(n)).ok_or("tx.preset: A … D")? as u8 - 1,
            };
            (x.agile, x.preset) = (false, Some(i));
        }
        // dialnorm sets the preset in use in PRESET mode, else the fixed one; a whole setting (it has the presets, as
        // saved) sets the fixed one
        if let Some(v) = num(t, "dialnorm", 1, 31)? {
            match x.preset.filter(|_| !t.contains_key("presets")) {
                Some(i) => x.presets[i as usize] = v as u8,
                None => x.dialnorm = v as u8,
            }
        }
        if x.on && x.host.is_empty() { return Err("tx.host: the far end, before ON".into()); }
    }
    if let Some(r) = d.get("rx") {
        let r = r.as_object().ok_or("rx: an object")?;
        let x = &mut c.rx;
        if let Some(v) = flag(r, "on")? { x.on = v; }
        if let Some(v) = text(r, "codec", 8)? { x.codec = Codec::parse(&v).ok_or("rx.codec: opus, mp3, aac or ac3")?; }
        if let Some(v) = text(r, "transport", 8)? { x.transport = Transport::parse(&v).ok_or("rx.transport: rtp or http")?; }
        if let Some(v) = num(r, "port", 1024, 65535)? { x.port = v as u16; }
        if let Some(v) = text(r, "group", 15)? {
            if !(v.is_empty() || v.parse::<Ipv4Addr>().is_ok_and(|a| a.is_multicast())) { return Err("rx.group: empty or a multicast address".into()); }
            x.group = v;
        }
        if let Some(v) = text(r, "url", 512)? {
            if !(v.is_empty() || v.starts_with("http://") || v.starts_with("https://")) { return Err("rx.url: http:// or https://".into()); }
            x.url = v;
        }
        if let Some(v) = num(r, "jitter_ms", 20, 2000)? { x.jitter_ms = v as u32; }
        if x.on && x.transport == Transport::Http && x.url.is_empty() { return Err("rx.url: the stream, before ON".into()); }
    }
    Ok(c)
}

/// Applies POST /api/codec, saves, and gives the new status. Why: the face's keys and screens send it.
pub(crate) fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let n = d.get("link").and_then(Value::as_u64).filter(|n| (1..=LINKS as u64).contains(n)).ok_or(format!("link: 1 … {LINKS}"))? as usize;
    let mut stopped = Vec::new();
    {
        let mut all = lock();
        let l = &mut all[n - 1];
        let next = apply(&l.cfg, d)?;
        if next.tx != l.cfg.tx {
            stopped.extend(l.tx.take());
            *l.tx_stats.lock().unwrap_or_else(|e| e.into_inner()) = Stats::default();
        }
        if next.rx != l.cfg.rx || next.name != l.cfg.name {
            stopped.extend(l.rx.take());
            *l.rx_stats.lock().unwrap_or_else(|e| e.into_inner()) = Stats::default();
        }
        l.cfg = next;
        store::save(&all.iter().map(|l| l.cfg.clone()).collect::<Vec<_>>());
    }
    // The old threads end outside the lock (an HTTP connect can take seconds); then the new ones start.
    drop(stopped);
    sync(&mut lock());
    Ok(status())
}

/// Gives one device for each link that is on. Why: /api/plugins, IS-12 and the schematic list the links.
pub(crate) fn devices() -> Vec<wbs_plugin::Device> {
    lock()
        .iter()
        .enumerate()
        .filter(|(_, l)| l.cfg.tx.on || l.cfg.rx.on)
        .map(|(i, l)| wbs_plugin::Device {
            id: format!("link{}", i + 1),
            label: format!("M429 CODEC LINK {}{}", i + 1, if l.cfg.name.is_empty() { String::new() } else { format!(" {}", l.cfg.name) }),
            kind: "codec-link".into(),
            on: l.tx_stats.lock().is_ok_and(|s| s.live) || l.rx_stats.lock().is_ok_and(|s| s.live),
            writes: if l.cfg.rx.on { vec![link::rx_flow(i + 1)] } else { vec![] },
            reads: if l.cfg.tx.on && !l.cfg.tx.src.is_empty() { vec![l.cfg.tx.src.clone()] } else { vec![] },
            endpoints: vec!["/api/codec".into()],
            extra: json!({"tx": format!("{} {} {}:{}", l.cfg.tx.codec.name(), l.cfg.tx.transport.name(), l.cfg.tx.host, l.cfg.tx.port),
                          "rx": format!("{} {} :{}", l.cfg.rx.codec.name(), l.cfg.rx.transport.name(), l.cfg.rx.port)}),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(s: &str) -> Map<String, Value> {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn fields_are_checked_and_nothing_changes_on_an_error() {
        let c = LinkCfg::default_for(1);
        let ok = apply(&c, &obj(r#"{"name": "remote1", "tx": {"codec": "mp3", "kbps": 128, "host": "codec.example", "port": 5004}, "rx": {"jitter_ms": 200}}"#)).unwrap();
        assert_eq!((ok.name.as_str(), ok.tx.codec, ok.tx.kbps, ok.tx.host.as_str(), ok.rx.jitter_ms), ("REMOTE1", Codec::Mp3, 128, "codec.example", 200));
        for bad in [
            r#"{"tx": {"kbps": 100}}"#,
            r#"{"tx": {"codec": "flac"}}"#,
            r#"{"tx": {"on": true}}"#,
            r#"{"tx": {"host": "a b"}}"#,
            r#"{"tx": {"mount": "live"}}"#,
            r#"{"rx": {"group": "10.0.0.1"}}"#,
            r#"{"rx": {"url": "ftp://x"}}"#,
            r#"{"rx": {"transport": "http", "on": true}}"#,
            r#"{"rx": {"port": 80}}"#,
            r#"{"name": "TOO LONG NAME"}"#,
        ] {
            assert!(apply(&c, &obj(bad)).is_err(), "{bad}");
        }
    }

    /// dialnorm FIXED, PRESET or AGILE (A/85 7.3, 7.4, 7.5); AGILE moves only once settled and out of ±2 dB.
    #[test]
    fn dialnorm_fixed_preset_or_agile() {
        let c = LinkCfg::default_for(1);
        assert!(apply(&c, &obj(r#"{"tx": {"dialmode": "AGILE"}}"#)).unwrap().tx.agile);
        assert!(!apply(&c, &obj(r#"{"tx": {"dialmode": "fixed"}}"#)).unwrap().tx.agile);
        assert!(apply(&c, &obj(r#"{"tx": {"dialmode": "auto"}}"#)).is_err());
        // PRESET (A/85 7.4): the automation picks A … D; dialnorm then sets the preset in use
        let p = apply(&c, &obj(r#"{"tx": {"preset": "B"}}"#)).unwrap();
        assert_eq!((p.tx.preset, p.tx.dialnorm_start(), p.tx.agile), (Some(1), 27, false));
        let p = apply(&p, &obj(r#"{"tx": {"dialnorm": 26}}"#)).unwrap();
        assert_eq!((p.tx.presets, p.tx.dialnorm), ([24, 26, 21, 31], 24));
        let p = apply(&p, &obj(r#"{"tx": {"preset": 4}}"#)).unwrap();
        assert_eq!(p.tx.dialnorm_start(), 31);
        assert_eq!(apply(&p, &obj(r#"{"tx": {"dialmode": "fixed"}}"#)).unwrap().tx.dialnorm_start(), 24);
        assert!(apply(&c, &obj(r#"{"tx": {"preset": "E"}}"#)).is_err());
        assert!(apply(&c, &obj(r#"{"tx": {"presets": [24, 0, 21, 31]}}"#)).is_err());
        let saved = store::to_json(&p);
        assert_eq!(apply(&c, saved.as_object().unwrap()).unwrap().tx, p.tx, "saved and read back");
        use link::agile_next;
        assert_eq!(agile_next(24, Some(-27.4), 400), Some(27), "out of ±2 dB: it moves");
        assert_eq!(agile_next(24, Some(-25.9), 400), None, "within ±2 dB: it stays");
        assert_eq!(agile_next(24, Some(-30.0), 100), None, "not settled yet");
        assert_eq!(agile_next(24, None, 400), None);
        assert_eq!(agile_next(24, Some(-45.0), 400), Some(31));
    }

    #[test]
    fn the_status_never_gives_the_password() {
        let v = status();
        assert_eq!(v["links"].as_array().unwrap().len(), LINKS);
        assert!(v["links"][0]["tx"].get("password").is_none());
        assert_eq!(v["links"][0]["rx"]["flow"], "wbs-codec-rx-1");
        assert!(post(&obj(r#"{"link": 0}"#)).is_err());
    }
}
