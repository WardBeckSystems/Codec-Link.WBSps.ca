// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MP3, AAC and AC-3 (and Opus over HTTP) through a `gst-launch-1.0` child: stereo PCM on its stdin, the coded stream on
//! its stdout (send), or the coded stream on its stdin and PCM on its stdout (receive).
//!
//! Why: the Tap has no MP3 or AAC encoder of its own. GStreamer runs as a child process, as the ipMXL streamer does
//! (Tap apps/ipmxl), so nothing links to it and a Tap without it still runs Opus links. The child only codes; the
//! network (RTP, HTTP), the loss counts and the repeats of lost packets stay in the Tap (link.rs, rtp.rs).
//!
//! The Tap finds gst-launch-1.0 as the ipMXL streamer does (its GET status `gstreamer.launch`), else
//! WBS_GST_LAUNCH, else the PATH.

use crate::link::{Codec, Transport};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, OnceLock};

/// The RTP payload type of MP3 (RFC 3551 static type 14, MPA). Why: every receiver knows it without an SDP.
pub(crate) const PT_MP3: u8 = 14;
/// The RTP payload type of AAC (RFC 3640 mpeg4-generic, AAC-hbr). Why: a dynamic type, fixed for these links.
pub(crate) const PT_AAC: u8 = 97;
/// The AAC-LC AudioSpecificConfig of 48 kHz stereo: object 2, rate index 3, 2 channels. Why: the receiver's caps
/// need it, and the links always send 48 kHz stereo.
pub(crate) const AAC_CONFIG: &str = "1190";
/// The RTP payload type of AC-3 (RFC 4184). Why: a dynamic type, fixed for these links (96 Opus, 97 AAC).
pub(crate) const PT_AC3: u8 = 98;

/// The raw PCM on the pipes: 32-bit float, little-endian, 48 kHz, 2 channels interleaved. Why: the flows are float.
const PCM_CAPS: &str = "audio/x-raw,format=F32LE,rate=48000,channels=2,layout=interleaved";

/// Gives the gst-launch-1.0 to run. Why: see the file comment.
pub(crate) fn launch() -> PathBuf {
    let from_ipmxl = wbs_plugin::services::ipmxl().status()["gstreamer"]["launch"].as_str().map(PathBuf::from);
    from_ipmxl
        .or_else(|| std::env::var_os("WBS_GST_LAUNCH").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("gst-launch-1.0"))
}

/// Tells if GStreamer has the element `name` (gst-inspect-1.0 beside gst-launch-1.0), once per element.
///
/// Why: the AAC encoder differs between installs; the link picks the one there, and GET /api/codec lists what is
/// missing.
pub(crate) fn has(name: &str) -> bool {
    static SEEN: OnceLock<Mutex<std::collections::HashMap<String, bool>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(v) = seen.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return *v;
    }
    let l = launch();
    let inspect = l.with_file_name(l.file_name().map_or("gst-inspect-1.0".into(), |f| f.to_string_lossy().replace("launch", "inspect")));
    let ok = Command::new(inspect).arg(name).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    seen.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), ok);
    ok
}

/// The elements that MP3 and AAC links need, as (what, the choices). Why: GET /api/codec lists those missing.
pub(crate) const NEEDS: [(&str, &[&str]); 10] = [
    ("MP3 encoder", &["lamemp3enc"]),
    ("MP3 decoder", &["mpg123audiodec", "avdec_mp3"]),
    ("AAC encoder", &["avenc_aac", "voaacenc", "fdkaacenc"]),
    ("AAC decoder", &["avdec_aac", "fdkaacdec"]),
    ("RTP stream", &["rtpstreampay", "rtpstreamdepay"]),
    ("RTP MP3 / AAC", &["rtpmpapay", "rtpmpadepay", "rtpmp4gpay", "rtpmp4gdepay"]),
    ("HTTP decode", &["decodebin"]),
    ("AC-3 encoder", &["avenc_ac3"]),
    ("AC-3 decoder", &["avdec_ac3", "a52dec"]),
    ("RTP AC-3", &["rtpac3pay", "rtpac3depay"]),
];

/// Gives the first element of `choices` that GStreamer has. Why: the AAC encoder and the MP3 decoder vary.
fn pick(choices: &[&str]) -> Option<String> {
    choices.iter().find(|c| has(c)).map(|c| c.to_string())
}

/// Gives the missing parts, by what they do ("AAC encoder"). Why: GET /api/codec and the face's error text.
pub(crate) fn missing() -> Vec<String> {
    NEEDS
        .iter()
        .filter(|(what, c)| if what.starts_with("RTP") { !c.iter().all(|e| has(e)) } else { pick(c).is_none() })
        .map(|(what, _)| what.to_string())
        .collect()
}

/// Splits a pipeline written as text into the arguments of gst-launch-1.0. Why: the tests read the text.
fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

/// Gives the encoder part of a send pipeline, for `elements` (the chosen AAC encoder, MP3 encoder).
///
/// Why: one place sets the bit rate the same way for each codec.
fn encoder(codec: Codec, kbps: u32, dialnorm: u8, aac_enc: &str) -> String {
    match codec {
        // No parser after the MP3 encoder: it gives whole frames, and a parser would hold each one back.
        Codec::Mp3 => format!("lamemp3enc target=bitrate bitrate={kbps} cbr=true"),
        Codec::Aac if aac_enc == "voaacenc" => format!("voaacenc bitrate={} ! aacparse", kbps * 1000),
        Codec::Aac => format!("{aac_enc} bitrate={} ! aacparse", kbps * 1000),
        // dialnorm: libav takes it signed (−31 … −1); A/52 5.4.2.8 writes the unsigned 1–31 in each frame. The kb/s
        // steps are all AC-3 rates (A/52 table 5.18).
        Codec::Ac3 => format!("avenc_ac3 bitrate={} dialnorm=-{} ! ac3parse", kbps * 1000, dialnorm.clamp(1, 31)),
        Codec::Opus => format!("opusenc bitrate={} frame-size=20 inband-fec=true packet-loss-percentage=5", kbps * 1000),
    }
}

/// Gives the gst-launch-1.0 text of a sender: PCM on stdin → `codec` at `kbps` → RTP packets (RFC 4571 framed) or
/// the bare stream for HTTP (MP3, ADTS AAC, Ogg Opus) on stdout.
///
/// Why: link.rs starts it for an MP3 or AAC RTP link, and for every HTTP link.
pub(crate) fn tx_text(codec: Codec, transport: Transport, kbps: u32, dialnorm: u8, aac_enc: &str) -> String {
    let tail = match (transport, codec) {
        // One 24 ms MP3 frame per packet: by default the payloader packs three (72 ms more delay, and a loss costs 3).
        (Transport::Rtp, Codec::Mp3) => format!(" ! rtpmpapay pt={PT_MP3} max-ptime=24000000 ! rtpstreampay"),
        (Transport::Rtp, Codec::Aac) => format!(" ! rtpmp4gpay pt={PT_AAC} ! rtpstreampay"),
        // One 32 ms frame per packet: by default the payloader packs two, and a loss then costs 64 ms.
        (Transport::Rtp, Codec::Ac3) => format!(" ! rtpac3pay pt={PT_AC3} max-ptime=32000000 ! rtpstreampay"),
        (Transport::Rtp, Codec::Opus) => " ! rtpopuspay pt=96 ! rtpstreampay".into(),
        (Transport::Http, Codec::Aac) => " ! audio/mpeg,mpegversion=4,stream-format=adts".into(),
        (Transport::Http, Codec::Opus) => " ! oggmux max-delay=0 max-page-delay=0".into(),
        (Transport::Http, Codec::Mp3 | Codec::Ac3) => String::new(),
    };
    // blocksize: one 5 ms step of the Tap (240 frames × 8 bytes), so the encoder never waits for a fuller read.
    format!(
        "-q fdsrc fd=0 blocksize=1920 ! rawaudioparse use-sink-caps=false format=pcm pcm-format=f32le sample-rate=48000 num-channels=2 ! audioconvert ! {}{tail} ! fdsink fd=1 sync=false",
        encoder(codec, kbps, dialnorm, aac_enc)
    )
}

/// Gives the gst-launch-1.0 text of a receiver: RTP (RFC 4571 framed) of `codec`, or any HTTP stream (decodebin),
/// on stdin → 48 kHz stereo F32LE on stdout.
///
/// Why: link.rs starts it for an MP3 or AAC RTP link, and for every HTTP link.
pub(crate) fn rx_text(codec: Codec, transport: Transport, aac_dec: &str, mp3_dec: &str) -> String {
    let ac3_dec = pick(NEEDS[8].1).unwrap_or_else(|| "avdec_ac3".into());
    let middle = match (transport, codec) {
        (Transport::Http, _) => "decodebin".to_string(),
        (Transport::Rtp, Codec::Mp3) => format!(
            "application/x-rtp-stream,media=audio,clock-rate=90000,encoding-name=MPA,payload={PT_MP3} ! rtpstreamdepay ! rtpmpadepay ! mpegaudioparse ! {mp3_dec}"
        ),
        (Transport::Rtp, Codec::Aac) => format!(
            "application/x-rtp-stream,media=audio,clock-rate=48000,encoding-name=MPEG4-GENERIC,mode=(string)AAC-hbr,config=(string){AAC_CONFIG},sizelength=(string)13,indexlength=(string)3,indexdeltalength=(string)3,streamtype=(string)5,payload={PT_AAC} ! rtpstreamdepay ! rtpmp4gdepay ! aacparse ! {aac_dec}"
        ),
        (Transport::Rtp, Codec::Ac3) => format!(
            "application/x-rtp-stream,media=audio,clock-rate=48000,encoding-name=AC3,payload={PT_AC3} ! rtpstreamdepay ! rtpac3depay ! ac3parse ! {ac3_dec}"
        ),
        (Transport::Rtp, Codec::Opus) => "application/x-rtp-stream,media=audio,clock-rate=48000,encoding-name=OPUS,payload=96 ! rtpstreamdepay ! rtpopusdepay ! opusdec plc=true".into(),
    };
    format!("-q fdsrc fd=0 ! {middle} ! audioconvert ! audioresample ! {PCM_CAPS} ! fdsink fd=1 sync=false")
}

/// One gst-launch-1.0 child: its stdin, its stdout as chunks on a channel, the last stderr line. The drop ends it.
///
/// Why: a stopped link must not leave a process; a reader thread keeps the link's own thread from blocking.
pub(crate) struct GstChild {
    child: Child,
    pub(crate) stdin: Option<ChildStdin>,
    pub(crate) out: Receiver<Vec<u8>>,
    pub(crate) tail: Arc<Mutex<String>>,
}

impl Drop for GstChild {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl GstChild {
    /// Starts gst-launch-1.0 with the pipeline `text`. Why: the senders and receivers of MP3, AAC and HTTP.
    pub(crate) fn start(label: &str, text: &str) -> Result<GstChild, String> {
        wbs_log::info("codec", &format!("{label}: gst-launch-1.0 {text}"));
        let mut cmd = Command::new(launch());
        cmd.args(args(text)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // On Linux, the child stops when the Tap stops.
        #[cfg(target_os = "linux")]
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| format!("GStreamer (gst-launch-1.0): {e}"))?;
        let tail = Arc::new(Mutex::new(String::new()));
        if let Some(err) = child.stderr.take() {
            let (tail, label) = (tail.clone(), label.to_string());
            wbs_common::spawn_named("codec-gst-err", move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let line = line.trim().to_string();
                    if !line.is_empty() {
                        wbs_log::warn("codec", &format!("{label}: {line}"));
                        *tail.lock().unwrap_or_else(|e| e.into_inner()) = line;
                    }
                }
            });
        }
        let (tx, out) = channel();
        if let Some(mut so) = child.stdout.take() {
            wbs_common::spawn_named("codec-gst-out", move || {
                let mut buf = vec![0u8; 16384];
                while let Ok(n) = so.read(&mut buf) {
                    if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
        }
        let stdin = child.stdin.take();
        Ok(GstChild { child, stdin, out, tail })
    }

    /// Writes `data` to the child's stdin. Gives false when the child has gone. Why: the link then shows the error.
    pub(crate) fn write(&mut self, data: &[u8]) -> bool {
        self.stdin.as_mut().is_some_and(|s| s.write_all(data).is_ok())
    }

    /// Tells if the child still runs. Why: a pipeline that failed (a missing element) ends at once.
    pub(crate) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Gives the last line the child wrote on stderr. Why: the face shows why a link failed.
    pub(crate) fn last_error(&self) -> String {
        self.tail.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Gives the encoder and decoder elements to use: (AAC encoder, AAC decoder, MP3 decoder). Why: they vary.
pub(crate) fn elements() -> (String, String, String) {
    (
        pick(NEEDS[2].1).unwrap_or_else(|| "avenc_aac".into()),
        pick(NEEDS[3].1).unwrap_or_else(|| "avdec_aac".into()),
        pick(NEEDS[1].1).unwrap_or_else(|| "mpg123audiodec".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipelines_say_what_they_do() {
        let t = tx_text(Codec::Mp3, Transport::Rtp, 128, 24, "avenc_aac");
        assert!(t.contains("lamemp3enc target=bitrate bitrate=128 cbr=true ! rtpmpapay pt=14 max-ptime=24000000 ! rtpstreampay ! fdsink fd=1 sync=false"), "{t}");
        let t = tx_text(Codec::Aac, Transport::Http, 96, 24, "voaacenc");
        assert!(t.contains("voaacenc bitrate=96000") && t.contains("stream-format=adts"), "{t}");
        let r = rx_text(Codec::Aac, Transport::Rtp, "avdec_aac", "mpg123audiodec");
        assert!(r.contains("config=(string)1190") && r.contains("rtpmp4gdepay ! aacparse ! avdec_aac"), "{r}");
        assert!(rx_text(Codec::Mp3, Transport::Http, "a", "b").contains("fdsrc fd=0 ! decodebin ! audioconvert"));
        // gst-launch-1.0 takes each token as one argument: no quotes are needed, none are left in.
        assert!(!args(&r).iter().any(|a| a.contains('"')));
        // AC-3: dialnorm signed for libav, one AC-3 rate, RFC 4184 payload (A/52 5.4.2.8, A/85 7.3.5)
        let t = tx_text(Codec::Ac3, Transport::Rtp, 192, 27, "avenc_aac");
        assert!(t.contains("avenc_ac3 bitrate=192000 dialnorm=-27 ! ac3parse ! rtpac3pay pt=98 max-ptime=32000000 ! rtpstreampay"), "{t}");
        assert!(rx_text(Codec::Ac3, Transport::Rtp, "a", "b").contains("encoding-name=AC3,payload=98 ! rtpstreamdepay ! rtpac3depay ! ac3parse"));
    }
}
