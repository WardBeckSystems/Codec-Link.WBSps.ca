// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The loopback tests of XTM.WBSps.ca#123's "done when": a sweep sent and received on this machine over real UDP
//! (and HTTP), in real time, for each codec at 128 kb/s: the end-to-end delay is under 250 ms, and 2 % packet loss
//! gives no stall (the jitter buffer never runs empty).
//!
//! Why here: the cores (link.rs `TxCore`, `RxCore`) and the jitter buffer are the code that the Tap runs; only the
//! MXL flow at each end is left out. The loss is made in the test (each lost packet is not sent), as a network
//! emulator would, so it needs no root. MP3 and AAC need GStreamer; without it their tests say so and pass.

use crate::fifo::Fifo;
use crate::link::{planar, Codec, RxCore, Transport, TxCore};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

const RATE: f64 = 48_000.0;
/// One 5 ms tick, as the Tap's threads run.
const STEP: usize = 240;
/// The run: 8 s; the burst at 1.5 s; the loss from 3 s.
const RUN_S: f64 = 8.0;
const BURST_S: f64 = 1.5;
const LOSS_FROM_S: f64 = 3.0;

/// Gives the test signal at sample `i`: a log sweep 100 Hz → 10 kHz at −12 dBFS, and a 20 ms 1 kHz burst at
/// −1 dBFS at BURST_S. Why: the sweep is the audit's signal; the burst marks the time for the delay.
fn signal(i: usize) -> f32 {
    let t = i as f64 / RATE;
    let (f0, f1) = (100.0f64, 10_000.0f64);
    let k = (f1 / f0).ln() / RUN_S;
    let sweep = 0.25 * (2.0 * std::f64::consts::PI * f0 * ((k * t).exp() - 1.0) / k).sin();
    let burst = if (BURST_S..BURST_S + 0.02).contains(&t) { 0.9 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin() } else { 0.0 };
    (if burst != 0.0 { burst } else { sweep }) as f32
}

/// A small fixed random sequence: true for about `pct` % of calls. Why: the same packets are lost each run.
struct Loss(u64, f64);
impl Loss {
    fn lose(&mut self) -> bool {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64 / (1u64 << 31) as f64) < self.1 / 100.0
    }
}

/// What a run measured. Why: the tests check it against the issue's numbers.
struct Result {
    delay_ms: f64,
    underruns: u64,
    lost: u64,
    sent: u64,
    tail_rms: f64,
}

/// Runs `codec` over RTP on this machine in real time: TX core → UDP (2 % lost from LOSS_FROM_S) → RX core →
/// jitter buffer (60 ms, the default) → output, all on the 5 ms tick.
fn rtp_run(codec: Codec) -> Result {
    let mut tx = TxCore::new(codec, Transport::Rtp, 128, crate::link::DIALNORM_DEFAULT, 0x5eed, "test TX").unwrap();
    let mut rx = RxCore::new(codec, Transport::Rtp, "test RX").unwrap();
    let recv = UdpSocket::bind("127.0.0.1:0").unwrap();
    recv.set_nonblocking(true).unwrap();
    let send = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = recv.local_addr().unwrap();
    let mut fifo = Fifo::with_frame(2, 48_000, 60, codec.frame());
    let mut loss = Loss(7, 2.0);
    let (mut out, mut sent, mut dropped) = (Vec::<f32>::new(), 0u64, 0u64);
    let ticks = (RUN_S * RATE) as usize / STEP;
    let t0 = Instant::now();
    let mut buf = vec![0u8; 65536];
    for k in 0..ticks {
        let due = t0 + Duration::from_micros((k * STEP) as u64 * 1_000_000 / 48_000);
        if let Some(w) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(w);
        }
        let inter: Vec<f32> = (k * STEP..(k + 1) * STEP).flat_map(|i| [signal(i), signal(i)]).collect();
        tx.push(&inter).unwrap();
        let lossy = k * STEP >= (LOSS_FROM_S * RATE) as usize;
        for p in tx.pull() {
            if lossy && loss.lose() {
                dropped += 1;
                continue;
            }
            send.send_to(&p, to).unwrap();
            sent += 1;
        }
        while let Ok((n, _)) = recv.recv_from(&mut buf) {
            rx.push(&buf[..n], Instant::now()).unwrap();
        }
        let pcm = rx.pull();
        if !pcm.is_empty() {
            fifo.push(&planar(&pcm));
        }
        out.extend(&fifo.take(STEP)[0].iter().map(|v| *v as f32).collect::<Vec<_>>());
    }
    let onset = out.iter().position(|v| v.abs() > 0.6).expect("the burst came through");
    let tail = &out[out.len() - 2 * 48_000..];
    Result {
        delay_ms: (onset as f64 - BURST_S * RATE) * 1000.0 / RATE,
        underruns: fifo.underruns,
        lost: dropped,
        sent,
        tail_rms: (tail.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / tail.len() as f64).sqrt(),
    }
}

/// Tells if GStreamer has what MP3 and AAC links need. Why: without it those tests say so and pass.
fn gst_ok() -> bool {
    let missing = crate::gst::missing();
    if !missing.is_empty() {
        eprintln!("GStreamer lacks {missing:?}: the MP3 / AAC loopback is not run");
    }
    missing.is_empty()
}

/// Checks one codec's run against the issue's numbers. Why: the four codec tests check the same.
fn check(codec: Codec) {
    let r = rtp_run(codec);
    eprintln!(
        "{}: delay {:.0} ms, {} of {} packets lost after {LOSS_FROM_S} s, underruns {}, tail RMS {:.3}",
        codec.name(), r.delay_ms, r.lost, r.sent + r.lost, r.underruns, r.tail_rms
    );
    assert!(r.delay_ms > 0.0 && r.delay_ms < 250.0, "{}: end-to-end {:.0} ms (< 250)", codec.name(), r.delay_ms);
    // at least two: AC-3 sends one 32 ms frame a packet, about 62 packets in the lossy 2 s, so 2 % is 1 or 2
    assert!(r.lost >= 2, "the loss was made ({} packets)", r.lost);
    assert_eq!(r.underruns, 0, "{}: no stall at 2 % loss", codec.name());
    assert!(r.tail_rms > 0.1, "{}: the sweep still plays at the end ({:.3})", codec.name(), r.tail_rms);
}

#[test]
fn opus_rtp_loopback_under_250_ms_and_no_stall_at_2_percent_loss() {
    check(Codec::Opus);
}

#[test]
fn mp3_rtp_loopback_under_250_ms_and_no_stall_at_2_percent_loss() {
    if gst_ok() {
        check(Codec::Mp3);
    }
}

#[test]
fn aac_rtp_loopback_under_250_ms_and_no_stall_at_2_percent_loss() {
    if gst_ok() {
        check(Codec::Aac);
    }
}

#[test]
fn ac3_rtp_loopback_under_250_ms_and_no_stall_at_2_percent_loss() {
    if gst_ok() {
        check(Codec::Ac3);
    }
}

#[test]
fn an_http_stream_plays() {
    if !gst_ok() {
        return;
    }
    use std::io::Write;
    use std::sync::atomic::AtomicBool;
    use std::sync::{mpsc, Arc, Mutex};
    // A stream server on this machine: the MP3 that the HTTP send core makes, live, after a 200.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/live.mp3", l.local_addr().unwrap().port());
    let serve = std::thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        let mut req = [0u8; 1024];
        let _ = std::io::Read::read(&mut c, &mut req);
        c.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\n\r\n").unwrap();
        let mut tx = TxCore::new(Codec::Mp3, Transport::Http, 128, crate::link::DIALNORM_DEFAULT, 1, "test HTTP TX").unwrap();
        let t0 = Instant::now();
        for k in 0..(4 * 200) {
            let due = t0 + Duration::from_millis(5 * k as u64);
            if let Some(w) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(w);
            }
            let inter: Vec<f32> = (k * STEP..(k + 1) * STEP).flat_map(|i| [signal(i), signal(i)]).collect();
            tx.push(&inter).unwrap();
            for b in tx.pull() {
                if c.write_all(&b).is_err() {
                    return;
                }
            }
        }
    });
    let (otx, orx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    crate::net::http_source(url, otx, stop.clone(), Arc::new(Mutex::new(String::new())));
    let mut rx = RxCore::new(Codec::Mp3, Transport::Http, "test HTTP RX").unwrap();
    let mut got = Vec::new();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) && got.len() < 2 * 48_000 * 2 {
        if let Ok((b, at)) = orx.recv_timeout(Duration::from_millis(5)) {
            rx.push(&b, at).unwrap();
        }
        got.extend(rx.pull());
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = serve.join();
    let rms = (got.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / got.len().max(1) as f64).sqrt();
    eprintln!("http: {} s decoded, RMS {rms:.3}", got.len() / 2 / 48_000);
    assert!(got.len() >= 2 * 48_000 * 2, "2 s of audio from the HTTP stream");
    assert!(rms > 0.1, "the sweep came through ({rms:.3})");
}

