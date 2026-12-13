// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the M429 CODEC LINK to the Tap host: the route /api/codec and the devices.
//!
//! Why a separate file: the host contract (wbs_plugin::Plugin) is one job, apart from the links. Used by lib.rs
//! (plug() is re-exported) and by the Tap host, which calls plug().

use wbs_plugin::reply::{json_error, loads_obj};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The CODEC LINK plugin. Why: the host calls its methods for each request and at the start.
struct CodecPlugin;

impl Plugin for CodecPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "codec"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/codec").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        // A refused change answers 400 with its reason (the face shows it), not 500.
        (path == "/api/codec").then(|| Ok(loads_obj(body).and_then(|d| crate::post(&d)).map_or_else(|e| json_error(400, &e), |v| json_reply(&v))))
    }
}

/// Registers the CODEC LINK plugin and starts the links that codec.json has on.
///
/// Why: the Tap host calls it once at the start. Without it, /api/codec does not exist.
pub fn plug() {
    wbs_plugin::register(&CodecPlugin);
    crate::start();
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    #[test]
    fn routes() {
        let p = super::CodecPlugin;
        assert!(p.get("/api/codec", "").is_some());
        assert!(p.get("/api/other", "").is_none());
        assert!(p.post("/api/other", "{}").is_none());
        assert!(matches!(p.post("/api/codec", r#"{"link": 99}"#), Some(Ok(wbs_plugin::Reply::Json(400, _)))));
    }
}
