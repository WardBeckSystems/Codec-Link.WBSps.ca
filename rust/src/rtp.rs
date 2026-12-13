// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! RTP for the codec links: the header (RFC 3550), the RFC 4571 framing to and from the GStreamer child, and the
//! receive tracker (loss, jitter, bit rate, and the repeat of a lost packet).
//!
//! Why a separate file: the packets are one job, which the unit tests check without a network or GStreamer. Users:
//! opus.rs (the native Opus packets), gst.rs (the framing), link.rs (the tracker).

use std::time::Instant;

/// One RTP packet, parsed. Why: the tracker reads its sequence number, time and payload.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rtp<'a> {
    pub pt: u8,
    pub seq: u16,
    pub ts: u32,
    pub ssrc: u32,
    pub marker: bool,
    pub payload: &'a [u8],
}

/// Gives the packet `b` parsed, or None when it is not RTP version 2 or is cut short.
///
/// Why: a codec link takes anything on its port; what is not RTP is counted as an error, not decoded.
pub(crate) fn parse(b: &[u8]) -> Option<Rtp<'_>> {
    if b.len() < 12 || b[0] >> 6 != 2 {
        return None;
    }
    let cc = (b[0] & 0x0f) as usize;
    let mut off = 12 + 4 * cc;
    if b[0] & 0x10 != 0 {
        // The header extension: 4 bytes, then its length in 32-bit words.
        let ext = *b.get(off + 2)? as usize * 256 + *b.get(off + 3)? as usize;
        off += 4 + 4 * ext;
    }
    let mut end = b.len();
    if b[0] & 0x20 != 0 {
        end = end.checked_sub(*b.last()? as usize)?;
    }
    (off <= end).then(|| Rtp {
        pt: b[1] & 0x7f,
        marker: b[1] & 0x80 != 0,
        seq: u16::from_be_bytes([b[2], b[3]]),
        ts: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        ssrc: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        payload: &b[off..end],
    })
}

/// Gives an RTP packet: version 2, no padding, no extension, no CSRC. Why: the native Opus sender makes its packets.
pub(crate) fn packet(pt: u8, marker: bool, seq: u16, ts: u32, ssrc: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(12 + payload.len());
    p.push(0x80);
    p.push((pt & 0x7f) | if marker { 0x80 } else { 0 });
    p.extend(seq.to_be_bytes());
    p.extend(ts.to_be_bytes());
    p.extend(ssrc.to_be_bytes());
    p.extend(payload);
    p
}

/// Gives `p` framed as RFC 4571: a 2-byte length, then the packet. Why: the GStreamer child reads a stream of
/// packets on its stdin (rtpstreamdepay).
pub(crate) fn frame(p: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(2 + p.len());
    f.extend((p.len().min(65535) as u16).to_be_bytes());
    f.extend(&p[..p.len().min(65535)]);
    f
}

/// Cuts an RFC 4571 stream into packets, across reads of any size. Why: the GStreamer child writes its packets on
/// its stdout as one stream (rtpstreampay); a read can end inside a packet.
#[derive(Default)]
pub(crate) struct Deframer {
    buf: Vec<u8>,
}

impl Deframer {
    /// Adds the bytes of one read and gives the whole packets in them. Why: the reader thread calls it per read.
    pub(crate) fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend(data);
        let mut out = Vec::new();
        let mut at = 0;
        while self.buf.len() >= at + 2 {
            let n = u16::from_be_bytes([self.buf[at], self.buf[at + 1]]) as usize;
            if self.buf.len() < at + 2 + n {
                break;
            }
            out.push(self.buf[at + 2..at + 2 + n].to_vec());
            at += 2 + n;
        }
        self.buf.drain(..at);
        out
    }
}

/// The most lost packets that the tracker fills with repeats. Why: a longer gap is an outage, not a loss; the
/// jitter buffer then goes empty and starts again, which the face shows as a slip.
pub(crate) const MAX_REPEAT: u16 = 8;

/// The receive side of an RTP link: the counts for the face, and the repeats of lost packets.
///
/// Why: MP3 and AAC decoders have no loss concealment of their own on a stream; a lost packet would shorten the
/// audio and drain the jitter buffer. The tracker sends the last packet again in its place (with the lost sequence
/// number and time), so the decoder's output keeps its length. Opus does not use the repeat: libopus has FEC and
/// PLC (opus.rs).
#[derive(Default)]
pub(crate) struct Track {
    /// The next sequence number expected.
    next: Option<u16>,
    last_ts: u32,
    /// The RTP time between the last two packets (the frame length), for the time of a repeat.
    step: u32,
    last_payload: Vec<u8>,
    last_pt: u8,
    ssrc: u32,
    pub received: u64,
    pub lost: u64,
    pub late: u64,
    pub bytes: u64,
    /// RFC 3550 interarrival jitter, in RTP time units (× 16 kept as the RFC does).
    jitter16: f64,
    transit: Option<f64>,
}

/// What the tracker made of one packet. Why: the caller decodes these in order.
pub(crate) enum Got<'a> {
    /// The packet, and before it the repeats that fill a gap (each a whole RTP packet).
    Packet { repeats: Vec<Vec<u8>>, rtp: Rtp<'a> },
    /// A packet older than the one expected, or a repeat: dropped.
    Late,
    /// Not RTP.
    Bad,
}

impl Track {
    /// Counts the packet `b` that arrived at `now` (clock in RTP time units: `clock` Hz) and gives what to decode.
    ///
    /// Why: link.rs calls it for each packet of a receiving RTP link.
    pub(crate) fn packet<'a>(&mut self, b: &'a [u8], now: Instant, epoch: Instant, clock: u32, repeat: bool) -> Got<'a> {
        let Some(r) = parse(b) else { return Got::Bad };
        let mut repeats = Vec::new();
        if let Some(exp) = self.next {
            if r.ssrc != self.ssrc {
                // A new sender (a restart): start again, no loss counted.
                self.step = 0;
            } else {
                let gap = r.seq.wrapping_sub(exp);
                if gap >= 0x8000 {
                    self.late += 1;
                    return Got::Late;
                }
                self.lost += gap as u64;
                if repeat && gap > 0 && gap <= MAX_REPEAT && !self.last_payload.is_empty() {
                    let step = if self.step > 0 { self.step } else { r.ts.wrapping_sub(self.last_ts) / (gap as u32 + 1) };
                    for k in 0..gap {
                        let ts = self.last_ts.wrapping_add(step.wrapping_mul(k as u32 + 1));
                        repeats.push(packet(self.last_pt, false, exp.wrapping_add(k), ts, self.ssrc, &self.last_payload));
                    }
                }
                let d = r.ts.wrapping_sub(self.last_ts);
                if gap == 0 && d > 0 && d < clock {
                    self.step = d;
                }
            }
        }
        // RFC 3550 A.8: the interarrival jitter.
        let arrival = now.duration_since(epoch).as_secs_f64() * clock as f64;
        let transit = arrival - r.ts as f64;
        if let Some(prev) = self.transit {
            let d = (transit - prev).abs();
            if d < clock as f64 {
                self.jitter16 += d - self.jitter16 / 16.0;
            }
        }
        self.transit = Some(transit);
        self.next = Some(r.seq.wrapping_add(1));
        self.last_ts = r.ts;
        self.ssrc = r.ssrc;
        self.last_pt = r.pt;
        self.last_payload.clear();
        self.last_payload.extend_from_slice(r.payload);
        self.received += 1;
        self.bytes += b.len() as u64;
        Got::Packet { repeats, rtp: r }
    }

    /// Gives the interarrival jitter in ms. Why: the face shows it on the pointer.
    pub(crate) fn jitter_ms(&self, clock: u32) -> f64 {
        self.jitter16 / 16.0 * 1000.0 / clock.max(1) as f64
    }

    /// Gives the share of packets lost, 0 … 1. Why: the face shows LOSS.
    pub(crate) fn loss(&self) -> f64 {
        let all = self.received + self.lost;
        if all == 0 { 0.0 } else { self.lost as f64 / all as f64 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_round_trips() {
        let p = packet(96, true, 65535, 0xdead_beef, 7, b"abc");
        let r = parse(&p).unwrap();
        assert_eq!((r.pt, r.marker, r.seq, r.ts, r.ssrc, r.payload), (96, true, 65535, 0xdead_beef, 7, &b"abc"[..]));
        assert!(parse(&p[..11]).is_none(), "too short");
        assert!(parse(&[0u8; 12]).is_none(), "version 0");
    }

    #[test]
    fn padding_and_extension_are_skipped() {
        let mut p = packet(14, false, 1, 2, 3, b"");
        p[0] |= 0x10 | 0x20;
        p.extend([0xbe, 0xde, 0, 1, 9, 9, 9, 9]); // a one-word extension
        p.extend(b"mp3");
        p.extend([0, 0, 3]); // 3 bytes of padding
        assert_eq!(parse(&p).unwrap().payload, b"mp3");
    }

    #[test]
    fn the_stream_framing_survives_any_cut() {
        let a = packet(14, false, 1, 0, 1, &[1; 300]);
        let b = packet(14, false, 2, 0, 1, &[2; 5]);
        let s: Vec<u8> = [frame(&a), frame(&b)].concat();
        for cut in 0..s.len() {
            let mut d = Deframer::default();
            let mut got = d.push(&s[..cut]);
            got.extend(d.push(&s[cut..]));
            assert_eq!(got, vec![a.clone(), b.clone()], "cut at {cut}");
        }
    }

    /// Feeds packets of sequence numbers `seqs` (frame 1152 at 90 kHz → 2160 time units) and gives the tracker and
    /// the sequence numbers that it gave to decode, repeats included.
    fn run(seqs: &[u16], repeat: bool) -> (Track, Vec<(u16, u32)>) {
        let mut t = Track::default();
        let epoch = Instant::now();
        let mut out = Vec::new();
        for &s in seqs {
            let p = packet(14, false, s, s as u32 * 2160, 9, &[s as u8]);
            if let Got::Packet { repeats, rtp } = t.packet(&p, epoch, epoch, 90_000, repeat) {
                for r in &repeats {
                    let r = parse(r).unwrap();
                    out.push((r.seq, r.ts));
                }
                out.push((rtp.seq, rtp.ts));
            }
        }
        (t, out)
    }

    #[test]
    fn a_lost_packet_is_counted_and_repeated_with_its_own_number_and_time() {
        let (t, out) = run(&[1, 2, 3, 5, 6], true);
        assert_eq!((t.received, t.lost), (5, 1));
        assert_eq!(out.iter().map(|x| x.0).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6], "4 filled");
        assert_eq!(out[3].1, 4 * 2160, "the repeat has the lost packet's time");
        assert!((t.loss() - 1.0 / 6.0).abs() < 1e-9);
    }

    #[test]
    fn opus_counts_the_loss_but_gets_no_repeat() {
        let (t, out) = run(&[1, 2, 4], false);
        assert_eq!(t.lost, 1);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn a_late_packet_is_dropped_and_the_numbers_wrap() {
        let (t, out) = run(&[65534, 65535, 0, 65535, 1], true);
        assert_eq!((t.late, t.lost), (1, 0));
        assert_eq!(out.iter().map(|x| x.0).collect::<Vec<_>>(), vec![65534, 65535, 0, 1]);
    }

    #[test]
    fn a_long_outage_is_not_filled() {
        let (t, out) = run(&[1, 2, 30], true);
        assert_eq!(t.lost, 27);
        assert_eq!(out.len(), 3, "more than MAX_REPEAT lost: no repeats");
    }
}
