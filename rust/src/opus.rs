// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Opus in the Tap itself (libopus): the sender makes RTP packets (RFC 7587) of 20 ms stereo frames; the receiver
//! decodes them and fills a lost frame from the next packet's FEC and libopus's PLC.
//!
//! Why a separate file: Opus needs no GStreamer, so an Opus link runs on every Tap; MP3 and AAC go through gst.rs.
//! The decode is the design of WEB RTC's (WebRTC.WBSps.ca ingest.rs); a module repo does not import another.

use crate::rtp;
use opus_codec::{Application, Bitrate, Channels, Decoder, Encoder, SampleRate};

/// One Opus frame: 20 ms at 48 kHz. Why: the frame of RFC 7587 senders and the step of the concealment.
pub(crate) const FRAME: usize = 960;
/// The RTP payload type of Opus. Why: a dynamic type; 96 is the one that the receivers expect by default.
pub(crate) const PT: u8 = 96;

/// The native Opus sender of a link: stereo PCM in, RTP packets out.
///
/// Why: link.rs feeds it the flow's samples each 5 ms and sends what it gives.
pub(crate) struct OpusTx {
    enc: Encoder,
    acc: Vec<f32>,
    seq: u16,
    ts: u32,
    ssrc: u32,
    buf: Vec<u8>,
}

impl OpusTx {
    /// Makes the encoder at `kbps`, with in-band FEC for 5 % loss.
    ///
    /// Why: a public network loses packets; FEC lets the far end rebuild one lost frame from the next packet.
    pub(crate) fn new(kbps: u32, ssrc: u32) -> Result<Self, String> {
        let mut enc = Encoder::new(SampleRate::Hz48000, Channels::Stereo, Application::Audio).map_err(|e| format!("the Opus encoder: {e}"))?;
        enc.set_bitrate(Bitrate::Custom(kbps as i32 * 1000)).map_err(|e| e.to_string())?;
        enc.set_inband_fec(true).map_err(|e| e.to_string())?;
        enc.set_packet_loss_perc(5).map_err(|e| e.to_string())?;
        Ok(OpusTx { enc, acc: Vec::new(), seq: ssrc as u16, ts: ssrc.rotate_left(16), ssrc, buf: vec![0u8; 4000] })
    }

    /// Takes interleaved stereo samples and gives the RTP packets of the whole frames. Why: see the type.
    pub(crate) fn push(&mut self, inter: &[f32]) -> Vec<Vec<u8>> {
        self.acc.extend(inter);
        let mut out = Vec::new();
        while self.acc.len() >= FRAME * 2 {
            let n = self.enc.encode_float(&self.acc[..FRAME * 2], &mut self.buf).unwrap_or(0);
            self.acc.drain(..FRAME * 2);
            if n > 0 {
                out.push(rtp::packet(PT, false, self.seq, self.ts, self.ssrc, &self.buf[..n]));
            }
            self.seq = self.seq.wrapping_add(1);
            self.ts = self.ts.wrapping_add(FRAME as u32);
        }
        out
    }
}

/// The native Opus receiver of a link: RTP payloads in time order in, stereo PCM out, gaps concealed.
///
/// Why: a gap in the RTP time is a lost packet. libopus fills it from the next packet's FEC (the last 20 ms) and its
/// PLC (more), so the flow has no hole.
pub(crate) struct OpusRx {
    dec: Decoder,
    next: Option<u32>,
    out: Vec<f32>,
    /// The samples (each channel) that were concealed.
    pub(crate) concealed: u64,
}

impl OpusRx {
    /// Makes the decoder (48 kHz stereo). Why: each receiving Opus link has one.
    pub(crate) fn new() -> Result<Self, String> {
        let dec = Decoder::new(SampleRate::Hz48000, Channels::Stereo).map_err(|e| format!("the Opus decoder: {e}"))?;
        Ok(OpusRx { dec, next: None, out: vec![0.0; 5760 * 2], concealed: 0 })
    }

    /// Decodes the payload at RTP time `ts`, after the concealment of a gap before it (up to 1 s). Gives
    /// interleaved stereo. A packet before the time expected gives nothing.
    ///
    /// Why: link.rs gives each packet that the tracker passes (rtp.rs, no repeats for Opus).
    pub(crate) fn packet(&mut self, ts: u32, data: &[u8]) -> Vec<f32> {
        let mut pcm = Vec::new();
        if let Some(exp) = self.next {
            let gap = ts.wrapping_sub(exp) as i32;
            if gap < 0 {
                return pcm;
            }
            // PLC and FEC work in steps of 2.5 ms (120 samples).
            let mut left = (gap.min(48_000) as usize) / 120 * 120;
            while left > 0 {
                let n = left.min(FRAME);
                // The last step takes the FEC of this packet: the data of the frame just before it.
                let (src, fec) = if left <= FRAME { (data, true) } else { (&[][..], false) };
                let got = self.dec.decode_float(src, &mut self.out[..n * 2], fec).unwrap_or(0);
                pcm.extend_from_slice(&self.out[..got * 2]);
                self.concealed += n as u64;
                left -= n;
            }
        }
        if let Ok(n) = self.dec.decode_float(data, &mut self.out, false) {
            pcm.extend_from_slice(&self.out[..n * 2]);
            self.next = Some(ts.wrapping_add(n as u32));
        }
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives `k` frames of a 1 kHz tone, interleaved stereo. Why: the tests need real audio.
    fn tone(k: usize) -> Vec<f32> {
        (0..k * FRAME).flat_map(|i| {
            let v = (0.3 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin()) as f32;
            [v, v]
        }).collect()
    }

    #[test]
    fn frames_round_trip_and_a_lost_one_is_concealed() {
        let mut tx = OpusTx::new(128, 0x1234_5678).unwrap();
        let mut pk = Vec::new();
        for c in tone(6).chunks(480) {
            pk.extend(tx.push(c));
        }
        assert_eq!(pk.len(), 6, "one packet per 20 ms");
        let rs: Vec<_> = pk.iter().map(|p| rtp::parse(p).unwrap()).collect();
        assert!(rs.windows(2).all(|w| w[1].seq == w[0].seq.wrapping_add(1) && w[1].ts == w[0].ts.wrapping_add(FRAME as u32)));
        let mut rx = OpusRx::new().unwrap();
        let mut n = 0;
        for (k, r) in rs.iter().enumerate() {
            if k == 3 {
                continue; // lost
            }
            n += rx.packet(r.ts, r.payload).len() / 2;
        }
        assert_eq!(n, 6 * FRAME, "frame 3 was filled");
        assert_eq!(rx.concealed, FRAME as u64);
        assert!(rx.packet(rs[1].ts, rs[1].payload).is_empty(), "a late packet gives nothing");
    }
}
