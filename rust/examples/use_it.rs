// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Makes the settings of an M429 link in code: MP3 at 192 kb/s to a far codec. It sends nothing.

use wbs_codec::{rx_flow, Codec, LinkCfg, TxCfg};

fn main() {
    let first = LinkCfg::default_for(1); // both sides off, Opus over RTP
    let link = LinkCfg {
        name: "REMOTE".into(),
        tx: TxCfg { codec: Codec::Mp3, kbps: 192, host: "codec.example".into(), ..first.tx.clone() },
        ..first
    };
    println!("{} sends {} to {}:{}", link.name, link.tx.codec.name(), link.tx.host, link.tx.port);
    println!("its receive side writes the flow {}", rx_flow(1));
    assert_eq!((link.tx.port, rx_flow(1).as_str()), (5200, "wbs-codec-rx-1"));
}
