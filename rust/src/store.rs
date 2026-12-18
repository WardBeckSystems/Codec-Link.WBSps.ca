// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the codec links in codec.json, beside the Tap log.
//!
//! Why a separate file: the settings file is one job, apart from the API (lib.rs). lib.rs calls `load` once and
//! `save` after each POST.

use crate::link::LinkCfg;
use serde_json::{json, Map, Value};

/// Gives the path of codec.json: beside the Tap log. Why: each Tap setting file is in the same folder as the log.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("codec.json")
}

/// Gives a link's settings as JSON, the password included. Why: `save` writes it; GET /api/codec leaves the
/// password out (lib.rs).
pub(crate) fn to_json(c: &LinkCfg) -> Value {
    json!({
        "name": c.name,
        "tx": {"on": c.tx.on, "src": c.tx.src, "codec": c.tx.codec.name(), "transport": c.tx.transport.name(), "kbps": c.tx.kbps,
               "host": c.tx.host, "port": c.tx.port, "mount": c.tx.mount, "password": c.tx.password, "ttl": c.tx.ttl, "dialnorm": c.tx.dialnorm,
               "dialmode": if c.tx.agile { "agile" } else if c.tx.preset.is_some() { "preset" } else { "fixed" },
               "presets": c.tx.presets, "preset": c.tx.preset.map(|i| ((b'A' + i) as char).to_string())},
        "rx": {"on": c.rx.on, "codec": c.rx.codec.name(), "transport": c.rx.transport.name(), "port": c.rx.port, "group": c.rx.group,
               "url": c.rx.url, "jitter_ms": c.rx.jitter_ms},
    })
}

/// Reads the settings of `links` links from codec.json; a missing or bad link gets its default (each field is
/// checked as a POST would be). Why: the links must stay after a restart of the Tap.
pub(crate) fn load(links: usize) -> Vec<LinkCfg> {
    let v = std::fs::read_to_string(save_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
    (1..=links)
        .map(|n| {
            let mut c = LinkCfg::default_for(n);
            if let Some(d) = v["links"].get(n - 1).and_then(Value::as_object) {
                let mut d: Map<String, Value> = d.clone();
                d.insert("link".into(), json!(n));
                if let Ok(next) = crate::apply(&c, &d) {
                    c = next;
                }
            }
            c
        })
        .collect()
}

/// Writes every link's settings to codec.json. Why: `load` reads them back. A write error is ignored.
pub(crate) fn save(all: &[LinkCfg]) {
    let v = json!({"links": all.iter().map(to_json).collect::<Vec<_>>()});
    let _ = std::fs::write(save_path(), v.to_string());
}
