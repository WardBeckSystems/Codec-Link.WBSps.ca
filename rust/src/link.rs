// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One M429 codec link: its settings, its send side (a flow → a codec → the network) and its receive side (the
//! network → a codec → the jitter buffer → the flow `wbs-codec-rx-<n>`), each on its own thread.
//!
//! Why a separate file: the link is the engine; lib.rs is the API and store.rs the settings file. The cores
//! (`TxCore`, `RxCore`) take and give plain samples and packets, so the loopback test runs them without the MXL.

use crate::fifo::Fifo;
use crate::gst::{self, GstChild};
use crate::net::{self, Sink};
use crate::opus::{OpusRx, OpusTx};
use crate::rtp::{self, Deframer, Got, Track};
use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wbs_mxl::{engine, media_now, ClockedWriter, MxlFlow};
use wbs_rackio::{peaks, peaks_f64, Reader, MAX_BLOCK, RING_S};

/// The rate of every link. Why: the flows, Opus and the decoders' output are 48 kHz.
pub(crate) const RATE: u32 = 48_000;
/// The paced step: 5 ms. Why: the same step as the other paced writers (WEB RTC, NDI, AES67 receivers).
const STEP: usize = (RATE / 200) as usize;
/// No decoded audio for longer than this: the receive writer stops and the flow's head ages.
/// Why: a far end that went must not look like a live silent source; a public network can pause 100 ms or more.
const HOLD: Duration = Duration::from_millis(500);
/// The bit rates offered, kb/s. Why: the steps of the common codecs; 128 kb/s is the audit's test point.
pub(crate) const KBPS: [u32; 9] = [32, 48, 64, 96, 128, 160, 192, 256, 320];

/// The codec of a link. Why: the face's CODEC key and the API name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// Opus, 20 ms frames, coded in the Tap.
    Opus,
    /// MP3, 24 ms frames, coded by GStreamer.
    Mp3,
    /// AAC-LC, frames of 1024 samples, coded by GStreamer.
    Aac,
    /// AC-3 (ATSC A/52), with dialnorm in every frame. Why: ATSC television sound; A/53 and A/85 need dialnorm.
    Ac3,
}

impl Codec {
    /// Gives the name in the API. Why: one spelling everywhere.
    pub fn name(self) -> &'static str {
        match self {
            Codec::Opus => "opus",
            Codec::Mp3 => "mp3",
            Codec::Aac => "aac",
            Codec::Ac3 => "ac3",
        }
    }
    /// Reads a name of the API. Why: POST /api/codec and codec.json.
    pub fn parse(s: &str) -> Option<Codec> {
        [Codec::Opus, Codec::Mp3, Codec::Aac, Codec::Ac3].into_iter().find(|c| c.name() == s)
    }
    /// Gives the codec's frame in samples at 48 kHz. Why: the jitter buffer's target is one frame plus JITTER.
    pub(crate) fn frame(self) -> usize {
        match self {
            Codec::Opus => 960,
            Codec::Mp3 => 1152,
            Codec::Aac => 1024,
            Codec::Ac3 => 1536,
        }
    }
    /// Gives the RTP clock of the codec. Why: MP3 (RFC 2250) counts at 90 kHz, AAC and Opus at the audio rate.
    pub(crate) fn clock(self) -> u32 {
        if self == Codec::Mp3 { 90_000 } else { RATE }
    }
    /// Gives the HTTP content type. Why: the HTTP source announces it.
    pub(crate) fn mime(self) -> &'static str {
        match self {
            Codec::Opus => "audio/ogg",
            Codec::Mp3 => "audio/mpeg",
            Codec::Aac => "audio/aac",
            Codec::Ac3 => "audio/ac3",
        }
    }
}

/// How a link travels. Why: RTP for codec-to-codec links, HTTP for a streaming server or a web player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// RTP over UDP, to one address or a multicast group.
    Rtp,
    /// HTTP: a source on a streaming server, or a stream URL to receive.
    Http,
}

impl Transport {
    /// Gives the name in the API. Why: one spelling everywhere.
    pub fn name(self) -> &'static str {
        if self == Transport::Rtp { "rtp" } else { "http" }
    }
    /// Reads a name of the API. Why: POST /api/codec and codec.json.
    pub fn parse(s: &str) -> Option<Transport> {
        match s {
            "rtp" => Some(Transport::Rtp),
            "http" => Some(Transport::Http),
            _ => None,
        }
    }
}

/// The send settings of a link. Why: POST /api/codec sets them; codec.json keeps them.
#[derive(Clone, Debug, PartialEq)]
pub struct TxCfg {
    /// SEND: true while the link sends.
    pub on: bool,
    /// The flow that it sends (its first two channels; a mono flow to both).
    pub src: String,
    /// The codec it sends.
    pub codec: Codec,
    /// RTP or HTTP.
    pub transport: Transport,
    /// The bit rate, kb/s: 32, 48, 64, 96, 128, 160, 192, 256 or 320.
    pub kbps: u32,
    /// RTP: the far codec (a name or an address; a multicast group sends to the group). HTTP: the streaming server.
    pub host: String,
    /// The port of the far end.
    pub port: u16,
    /// HTTP: the mount point ("/live.mp3").
    pub mount: String,
    /// HTTP: the source password. GET /api/codec never gives it.
    pub password: String,
    /// The multicast TTL. Why: a group on a routed plant needs more than 1.
    pub ttl: u32,
    /// AC-3 only: dialnorm, 1–31, the content's loudness below full scale (24 = −24 LKFS). A/52 5.4.2.8; A/85 7.3.5
    /// writes it unsigned, as here. Why: A/53 Part 5 requires it to equal the loudness of what is sent.
    pub dialnorm: u8,
    /// AC-3 only: AGILE dialnorm (A/85 7.5): it follows the PROGRAMME loudness that the M437 measures of `src`
    /// (/api/programme), starting from `dialnorm`. Else FIXED (A/85 7.3): `dialnorm` as set.
    pub agile: bool,
    /// AC-3 only: PRESET dialnorm (A/85 7.4): four values loaded ahead, A … D, for content of known loudness.
    pub presets: [u8; 4],
    /// The preset in use (0 … 3, A … D) in PRESET mode; None in FIXED or AGILE. Automation switches it (POST tx.preset,
    /// or a LOGIC block); each switch starts the encoder again, a short gap (A/85 7.4.2).
    pub preset: Option<u8>,
}

/// The presets of a new link: the A/85 target first, then a softer, a louder and the softest content.
pub const PRESETS_DEFAULT: [u8; 4] = [24, 27, 21, 31];

impl TxCfg {
    /// The dialnorm the encoder starts with: the preset in use in PRESET mode, else `dialnorm`.
    pub fn dialnorm_start(&self) -> u8 {
        self.preset.map_or(self.dialnorm, |i| self.presets[i as usize % 4])
    }
}

/// AGILE: the counted blocks before the first change (30 s of programme), and the least time between two changes.
/// Why: each change starts the encoder again (a short gap), so it changes only when dialnorm is out of A/85's ±2 dB.
pub const AGILE_MIN_BLOCKS: u64 = 300;
pub const AGILE_EVERY: Duration = Duration::from_secs(30);

/// Gives the new dialnorm of an AGILE link, or None: only once the reading is settled and dialnorm `now` no longer
/// agrees with it within ±2 dB (A/85 section 6). Pure: the send thread asks it, the tests too.
pub fn agile_next(now: u8, programme: Option<f64>, blocks: u64) -> Option<u8> {
    let p = programme.filter(|p| p.is_finite())?;
    if blocks < AGILE_MIN_BLOCKS || (-(now as f64) - p).abs() <= 2.0 {
        return None;
    }
    Some((-p).round().clamp(1.0, 31.0) as u8)
}

/// The dialnorm of a new link: 24, A/85's Target Loudness of −24 LKFS for content without metadata (A/85 section 6).
pub const DIALNORM_DEFAULT: u8 = 24;

/// The receive settings of a link. Why: POST /api/codec sets them; codec.json keeps them.
#[derive(Clone, Debug, PartialEq)]
pub struct RxCfg {
    /// RECEIVE: true while the link receives.
    pub on: bool,
    /// The codec it expects over RTP (an HTTP stream says its own).
    pub codec: Codec,
    /// RTP or HTTP.
    pub transport: Transport,
    /// RTP: the UDP port it listens on.
    pub port: u16,
    /// RTP: the multicast group to join ("" = unicast).
    pub group: String,
    /// HTTP: the stream URL.
    pub url: String,
    /// The jitter buffer above one frame, ms. Why: a public network needs more than a LAN.
    pub jitter_ms: u32,
}

/// The settings of one link. Why: one module of the face.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkCfg {
    /// The user's label (yellow, 8 characters); "" = none.
    pub name: String,
    /// The send side.
    pub tx: TxCfg,
    /// The receive side.
    pub rx: RxCfg,
}

impl LinkCfg {
    /// Gives the default of link `n`: both sides off, Opus over RTP at 128 kb/s, port 5200 + 2 (n − 1), jitter 60 ms.
    ///
    /// Why: the ports of the links do not meet AES67's 5004 and each link has its own; Opus needs no GStreamer.
    pub fn default_for(n: usize) -> LinkCfg {
        let port = 5200 + 2 * (n as u16 - 1);
        LinkCfg {
            name: String::new(),
            tx: TxCfg { on: false, src: String::new(), codec: Codec::Opus, transport: Transport::Rtp, kbps: 128, host: String::new(), port, mount: "/live".into(), password: String::new(), ttl: 16, dialnorm: DIALNORM_DEFAULT, agile: false, presets: PRESETS_DEFAULT, preset: None },
            rx: RxCfg { on: false, codec: Codec::Opus, transport: Transport::Rtp, port, group: String::new(), url: String::new(), jitter_ms: 60 },
        }
    }
}

/// The send side's codec: native Opus RTP, or a GStreamer child (MP3 / AAC RTP, and every HTTP stream).
///
/// Why: link.rs and the loopback test feed it samples and send what it gives.
pub(crate) enum TxCore {
    Opus(OpusTx, Vec<Vec<u8>>),
    Gst(GstChild, Option<Deframer>),
}

impl TxCore {
    /// Makes the send codec. Why: one call for each start of a sending link.
    pub(crate) fn new(codec: Codec, transport: Transport, kbps: u32, dialnorm: u8, ssrc: u32, label: &str) -> Result<TxCore, String> {
        if codec == Codec::Opus && transport == Transport::Rtp {
            return Ok(TxCore::Opus(OpusTx::new(kbps, ssrc)?, Vec::new()));
        }
        let (aac_enc, _, _) = gst::elements();
        let child = GstChild::start(label, &gst::tx_text(codec, transport, kbps, dialnorm, &aac_enc))?;
        Ok(TxCore::Gst(child, (transport == Transport::Rtp).then(Deframer::default)))
    }

    /// Takes interleaved stereo samples. Why: the paced reader gives each 5 ms of the flow.
    pub(crate) fn push(&mut self, inter: &[f32]) -> Result<(), String> {
        match self {
            TxCore::Opus(e, out) => {
                out.extend(e.push(inter));
                Ok(())
            }
            TxCore::Gst(c, _) => {
                let bytes: Vec<u8> = inter.iter().flat_map(|v| v.to_le_bytes()).collect();
                if c.write(&bytes) { Ok(()) } else { Err(format!("GStreamer stopped: {}", c.last_error())) }
            }
        }
    }

    /// Gives what is ready to send: RTP packets, or HTTP stream chunks. Why: the sender writes them to the sink.
    pub(crate) fn pull(&mut self) -> Vec<Vec<u8>> {
        match self {
            TxCore::Opus(_, out) => std::mem::take(out),
            TxCore::Gst(c, d) => {
                let chunks: Vec<Vec<u8>> = c.out.try_iter().collect();
                match d {
                    Some(d) => chunks.iter().flat_map(|b| d.push(b)).collect(),
                    None => chunks,
                }
            }
        }
    }
}

/// The receive side's codec: native Opus, or a GStreamer child; and for RTP the tracker (loss, repeats).
///
/// Why: link.rs and the loopback test give it what the network gives and take the samples.
pub(crate) struct RxCore {
    codec: Codec,
    transport: Transport,
    dec: RxDec,
    pub(crate) track: Track,
    epoch: Instant,
    pcm: Vec<f32>,
    /// Bytes of the GStreamer output not yet a whole stereo float sample.
    rest: Vec<u8>,
    pub(crate) http_bytes: u64,
}

enum RxDec {
    Opus(OpusRx),
    Gst(GstChild),
}

impl RxCore {
    /// Makes the receive codec. Why: one call for each start of a receiving link.
    pub(crate) fn new(codec: Codec, transport: Transport, label: &str) -> Result<RxCore, String> {
        let dec = if codec == Codec::Opus && transport == Transport::Rtp {
            RxDec::Opus(OpusRx::new()?)
        } else {
            let (_, aac_dec, mp3_dec) = gst::elements();
            RxDec::Gst(GstChild::start(label, &gst::rx_text(codec, transport, &aac_dec, &mp3_dec))?)
        };
        Ok(RxCore { codec, transport, dec, track: Track::default(), epoch: Instant::now(), pcm: Vec::new(), rest: Vec::new(), http_bytes: 0 })
    }

    /// Takes one packet (RTP) or chunk (HTTP) that arrived at `at`. Why: the network thread gives each.
    pub(crate) fn push(&mut self, data: &[u8], at: Instant) -> Result<(), String> {
        if self.transport == Transport::Http {
            self.http_bytes += data.len() as u64;
            return match &mut self.dec {
                RxDec::Gst(c) => {
                    if c.write(data) { Ok(()) } else { Err(format!("GStreamer stopped: {}", c.last_error())) }
                }
                RxDec::Opus(_) => Ok(()),
            };
        }
        let repeat = self.codec != Codec::Opus;
        let Got::Packet { repeats, rtp } = self.track.packet(data, at, self.epoch, self.codec.clock(), repeat) else { return Ok(()) };
        match &mut self.dec {
            RxDec::Opus(d) => {
                let pcm = d.packet(rtp.ts, rtp.payload);
                self.pcm.extend(pcm);
                Ok(())
            }
            RxDec::Gst(c) => {
                let mut all: Vec<u8> = repeats.iter().flat_map(|p| rtp::frame(p)).collect();
                all.extend(rtp::frame(data));
                if c.write(&all) { Ok(()) } else { Err(format!("GStreamer stopped: {}", c.last_error())) }
            }
        }
    }

    /// Gives the decoded interleaved stereo samples so far. Why: the jitter buffer takes them.
    pub(crate) fn pull(&mut self) -> Vec<f32> {
        if let RxDec::Gst(c) = &mut self.dec {
            for b in c.out.try_iter() {
                self.rest.extend(b);
            }
            let whole = self.rest.len() / 8 * 8;
            self.pcm.extend(self.rest[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            self.rest.drain(..whole);
        }
        std::mem::take(&mut self.pcm)
    }

    /// Gives the samples that libopus concealed (each channel). Why: the face shows them on the pointer.
    pub(crate) fn concealed(&self) -> u64 {
        match &self.dec {
            RxDec::Opus(d) => d.concealed,
            RxDec::Gst(_) => 0,
        }
    }

    /// Gives the last GStreamer error, or "" while it runs. Why: the face shows why a link has no audio.
    pub(crate) fn gst_error(&mut self) -> String {
        match &mut self.dec {
            RxDec::Gst(c) => {
                if c.alive() { String::new() } else { format!("GStreamer stopped: {}", c.last_error()) }
            }
            RxDec::Opus(_) => String::new(),
        }
    }
}

/// Splits interleaved stereo into two channels. Why: the jitter buffer and the ring are planar.
pub(crate) fn planar(inter: &[f32]) -> Vec<Vec<f64>> {
    let mut c = vec![Vec::new(), Vec::new()];
    for f in inter.chunks_exact(2) {
        c[0].push(f[0] as f64);
        c[1].push(f[1] as f64);
    }
    c
}

/// The counts of one side of a link, for GET /api/codec. Why: the threads write them, the API reads them.
#[derive(Default, Clone)]
pub(crate) struct Stats {
    pub running: bool,
    pub error: String,
    pub packets: u64,
    pub bytes: u64,
    pub kbps: f64,
    pub lost: u64,
    pub late: u64,
    pub loss: f64,
    pub jitter_ms: f64,
    pub buffer_ms: u32,
    pub slips: u64,
    pub concealed: u64,
    pub live: bool,
    pub peak: Vec<f32>,
    /// AC-3: the dialnorm in the stream now (AGILE moves it); 0 for the other codecs.
    pub dialnorm: u8,
    /// For the bit rate: the bytes and the time at the last whole second.
    mark: Option<(Instant, u64)>,
}

impl Stats {
    /// Adds `n` bytes and renews the bit rate once a second. Why: the face shows kb/s.
    fn count(&mut self, n: u64) {
        self.bytes += n;
        let now = Instant::now();
        match self.mark {
            Some((t, b)) if now.duration_since(t) >= Duration::from_secs(1) => {
                self.kbps = (self.bytes - b) as f64 * 8.0 / 1000.0 / now.duration_since(t).as_secs_f64();
                self.mark = Some((now, self.bytes));
            }
            None => self.mark = Some((now, self.bytes)),
            _ => {}
        }
    }
}

/// A running side: its stop flag and its thread. Why: a change of settings stops it and starts a new one.
pub(crate) struct Run {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Gives the flow id of link `n`'s receive side. Why: one name rule for the Tap, the router and the face.
pub fn rx_flow(n: usize) -> String {
    format!("wbs-codec-rx-{n}")
}

/// Starts the send side of link `n`. Why: lib.rs calls it when TX is turned on or its settings change.
pub(crate) fn start_tx(n: usize, cfg: TxCfg, stats: Arc<Mutex<Stats>>) -> Run {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let thread = wbs_common::spawn_named("codec-tx", move || tx_loop(n, cfg, stats, s2));
    Run { stop, thread: Some(thread) }
}

/// Sets the error of a side. Why: every failure is shown on the face the same way.
fn fail(stats: &Arc<Mutex<Stats>>, e: impl Into<String>) {
    let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
    s.error = e.into();
    s.live = false;
}

/// The send thread: each 5 ms it reads the flow's new samples, codes them and sends what is ready.
///
/// Why: the codec and the network must never hold the Tap's audio; a failure is shown and tried again each 2 s.
fn tx_loop(n: usize, cfg: TxCfg, stats: Arc<Mutex<Stats>>, stop: Arc<AtomicBool>) {
    let label = format!("CODEC LINK {n} TX");
    let agile = cfg.agile && cfg.preset.is_none() && cfg.codec == Codec::Ac3;
    let mut dn = cfg.dialnorm_start();
    let mut moved = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if let Some(why) = wbs_common::profile::refuse_transmit() {
            fail(&stats, why);
            sleep_unless(&stop, 2000);
            continue;
        }
        let ssrc = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())) ^ (n as u32) << 24;
        let sink = match cfg.transport {
            Transport::Rtp => Sink::udp(&cfg.host, cfg.port, cfg.ttl),
            Transport::Http => Sink::http(&cfg.host, cfg.port, &cfg.mount, &cfg.password, cfg.codec.mime(), &label),
        };
        let (mut sink, mut core) = match sink.and_then(|s| TxCore::new(cfg.codec, cfg.transport, cfg.kbps, dn, ssrc, &label).map(|c| (s, c))) {
            Ok(v) => v,
            Err(e) => {
                fail(&stats, e);
                sleep_unless(&stop, 2000);
                continue;
            }
        };
        {
            let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
            s.running = true;
            s.dialnorm = if cfg.codec == Codec::Ac3 { dn } else { 0 };
        }
        let mut looked = Instant::now();
        let (mut reader, mut cursor, mut tries) = (None::<Reader>, 0usize, Instant::now() - Duration::from_secs(10));
        let mut peak = Vec::new();
        let mut err = String::new();
        while !stop.load(Ordering::Relaxed) && err.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
            // AGILE: each 5 s the M437's reading of the input; a new dialnorm starts the encoder again.
            if agile && looked.elapsed() >= Duration::from_secs(5) {
                looked = Instant::now();
                let q = format!("flow={}", cfg.src);
                let v = wbs_plugin::route_get("/api/programme", &q).and_then(|r| wbs_plugin::params::reply_value(&r)).unwrap_or_default();
                if let Some(d) = agile_next(dn, v["programme"].as_f64(), v["blocks"].as_u64().unwrap_or(0)).filter(|_| moved.elapsed() >= AGILE_EVERY) {
                    wbs_log::info("codec", &format!("{label}: AGILE dialnorm {dn} -> {d} (PROGRAMME {} LKFS)", v["programme"]));
                    (dn, moved) = (d, Instant::now());
                    break;
                }
            }
            if reader.is_none() && tries.elapsed() >= Duration::from_secs(1) {
                tries = Instant::now();
                match Reader::open(&cfg.src) {
                    Some(r) if r.rate() == RATE => {
                        cursor = r.head().unwrap_or(0);
                        reader = Some(r);
                        stats.lock().unwrap_or_else(|e| e.into_inner()).error.clear();
                    }
                    Some(r) => fail(&stats, format!("{}: {} Hz (48 kHz only)", cfg.src, r.rate())),
                    None => fail(&stats, if cfg.src.is_empty() { "no input".to_string() } else { format!("{} not found", cfg.src) }),
                }
            }
            if let Some(r) = &reader {
                let Some(head) = r.head() else {
                    reader = None;
                    continue;
                };
                let len = r.len().max(1);
                let mut a = (head + len - cursor) % len;
                if a > MAX_BLOCK {
                    cursor = (head + len - MAX_BLOCK) % len;
                    a = MAX_BLOCK;
                }
                if a > 0 {
                    let block = r.read(cursor, a);
                    cursor = (cursor + a) % len;
                    let (l, rr) = match block.as_slice() {
                        [] => continue,
                        [m] => (m.clone(), m.clone()),
                        [l, r, ..] => (l.clone(), r.clone()),
                    };
                    peaks(&[l.clone(), rr.clone()], &mut peak);
                    let inter: Vec<f32> = l.iter().zip(&rr).flat_map(|(a, b)| [*a, *b]).collect();
                    if let Err(e) = core.push(&inter) {
                        err = e;
                    }
                }
            }
            let mut sent = (0u64, 0u64);
            for p in core.pull() {
                if let Err(e) = sink.send(&p) {
                    // UDP to an unreachable far end gives an error each packet; only HTTP ends on it.
                    if cfg.transport == Transport::Http {
                        err = format!("the server closed: {e}");
                        break;
                    }
                    continue;
                }
                sent.0 += 1;
                sent.1 += p.len() as u64;
            }
            let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
            if sent.0 > 0 {
                s.packets += sent.0;
                s.live = true;
            }
            s.count(sent.1);
            s.peak = peak.clone();
        }
        if !err.is_empty() {
            fail(&stats, err);
            sleep_unless(&stop, 2000);
        }
    }
    let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
    s.running = false;
    s.live = false;
}

/// Sleeps `ms`, waking early on `stop`. Why: a stopped link must end at once, not after its retry wait.
fn sleep_unless(stop: &AtomicBool, ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Starts the receive side of link `n`. Why: lib.rs calls it when RX is turned on or its settings change.
pub(crate) fn start_rx(n: usize, cfg: RxCfg, label: String, stats: Arc<Mutex<Stats>>) -> Run {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let thread = wbs_common::spawn_named("codec-rx", move || rx_loop(n, cfg, label, stats, s2));
    Run { stop, thread: Some(thread) }
}

/// The receive thread: the network's packets into the codec, the samples into the jitter buffer, and each 5 ms the
/// due samples on the TAI clock into `wbs-codec-rx-<n>`.
///
/// Why: the flow moves on the Tap's clock whatever the network does; a gap shows as a slip, never as a stall.
fn rx_loop(n: usize, cfg: RxCfg, label: String, stats: Arc<Mutex<Stats>>, stop: Arc<AtomicBool>) {
    let (tx, rx) = channel::<(Vec<u8>, Instant)>();
    let net_err = Arc::new(Mutex::new(String::new()));
    let net_stop = Arc::new(AtomicBool::new(false));
    let opened = match cfg.transport {
        Transport::Rtp => {
            let group = cfg.group.parse::<Ipv4Addr>().ok().filter(Ipv4Addr::is_multicast);
            net::udp_source(cfg.port, group, tx, net_stop.clone())
        }
        Transport::Http => {
            net::http_source(cfg.url.clone(), tx, net_stop.clone(), net_err.clone());
            Ok(())
        }
    };
    if let Err(e) = opened {
        fail(&stats, e);
        return;
    }
    let mut core = match RxCore::new(cfg.codec, cfg.transport, &label) {
        Ok(c) => c,
        Err(e) => {
            fail(&stats, e);
            net_stop.store(true, Ordering::Relaxed);
            return;
        }
    };
    let e = engine();
    let fid = rx_flow(n);
    let flow = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &fid, &label, RATE, 2, RATE as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(flow.clone());
    stats.lock().unwrap_or_else(|e| e.into_inner()).running = true;
    let mut fifo = Fifo::with_frame(2, RATE, cfg.jitter_ms, cfg.codec.frame());
    let mut writer = ClockedWriter::default();
    let (mut slips_before, mut writing, mut last) = (0u64, false, None::<Instant>);
    let mut peak = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let mut got = 0u64;
        let mut bytes = 0u64;
        let mut err = String::new();
        match rx.recv_timeout(Duration::from_millis(2)) {
            Ok((b, at)) => {
                bytes += b.len() as u64;
                got += 1;
                if let Err(e) = core.push(&b, at) {
                    err = e;
                }
                for (b, at) in rx.try_iter() {
                    bytes += b.len() as u64;
                    got += 1;
                    if let Err(e) = core.push(&b, at) {
                        err = e;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => err = "the network side ended".into(),
        }
        let pcm = core.pull();
        if !pcm.is_empty() {
            let chans = planar(&pcm);
            peaks_f64(&chans, &mut peak);
            fifo.push(&chans);
            last = Some(Instant::now());
        }
        let now = Instant::now();
        let live = last.is_some_and(|t| now.duration_since(t) <= HOLD);
        if !live && writing {
            // The far end stopped: the head ages, and the next audio starts a new writer at "now".
            writing = false;
            slips_before += writer.slips;
            writer = ClockedWriter::default();
            fifo = Fifo::with_frame(2, RATE, cfg.jitter_ms, cfg.codec.frame());
            peak.iter_mut().for_each(|p| *p = 0.0);
        }
        if live {
            writing = true;
            let t = media_now(RATE);
            let due = writer.due(t, RATE).min(MAX_BLOCK);
            if due >= STEP {
                let chans = fifo.take(due);
                writer.write_at(&flow, t, &chans);
            }
        }
        if err.is_empty() {
            err = core.gst_error();
        }
        if err.is_empty() {
            err = net_err.lock().unwrap_or_else(|e| e.into_inner()).clone();
        }
        let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
        s.error = err;
        s.packets += got;
        s.count(bytes);
        s.lost = core.track.lost;
        s.late = core.track.late;
        s.loss = core.track.loss();
        s.jitter_ms = core.track.jitter_ms(cfg.codec.clock());
        s.buffer_ms = (fifo.len() as f64 * 1000.0 / RATE as f64).round() as u32;
        s.slips = slips_before + writer.slips + fifo.underruns + fifo.overruns;
        s.concealed = core.concealed();
        s.live = live;
        s.peak = peak.clone();
    }
    net_stop.store(true, Ordering::Relaxed);
    wbs_mxl::unregister_flow(&flow.flow_id);
    flow.close();
    let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
    s.running = false;
    s.live = false;
}

/// Gives the level of a peak in dBFS (−120 for silence). Why: the face's bars read dBFS.
fn dbfs(p: f32) -> f64 {
    if p > 1e-6 { (20.0 * (p as f64).log10() * 10.0).round() / 10.0 } else { -120.0 }
}

/// Gives a side's counts as JSON. Why: GET /api/codec.
pub(crate) fn stats_json(s: &Stats) -> Value {
    json!({
        "running": s.running, "live": s.live, "error": s.error, "packets": s.packets,
        "kbps_now": (s.kbps * 10.0).round() / 10.0, "lost": s.lost, "late": s.late,
        "loss": (s.loss * 10000.0).round() / 10000.0, "net_jitter_ms": (s.jitter_ms * 10.0).round() / 10.0,
        "buffer_ms": s.buffer_ms, "slips": s.slips, "concealed": s.concealed,
        "dbfs": s.peak.iter().map(|p| dbfs(*p)).collect::<Vec<_>>(),
        "dialnorm_now": (s.dialnorm > 0).then_some(s.dialnorm),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for c in [Codec::Opus, Codec::Mp3, Codec::Aac, Codec::Ac3] {
            assert_eq!(Codec::parse(c.name()), Some(c));
        }
        assert_eq!(Transport::parse("http"), Some(Transport::Http));
        assert_eq!(Codec::parse("flac"), None);
        assert_eq!(rx_flow(3), "wbs-codec-rx-3");
        assert_eq!(LinkCfg::default_for(1).rx.port, 5200);
        assert_eq!(LinkCfg::default_for(10).tx.port, 5218);
        assert_eq!(planar(&[1.0, 2.0, 3.0, 4.0]), vec![vec![1.0, 3.0], vec![2.0, 4.0]]);
    }
}
