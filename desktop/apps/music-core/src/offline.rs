use gst::prelude::*;
use gstreamer as gst;

fn is_list(caps: &str) -> bool {
    matches!(
        caps,
        "application/x-hls"
            | "application/dash+xml"
            | "application/vnd.ms-sstr+xml"
            | "application/sdp"
            | "application/x-xges"
            | "application/xges"
            | "text/uri-list"
    )
}

fn fetches(f: &gst::ElementFactory) -> bool {
    let klass = f.metadata(gst::ELEMENT_METADATA_KLASS).unwrap_or_default();
    let takes_list = || {
        f.static_pad_templates().iter().any(|t| {
            t.direction() == gst::PadDirection::Sink && t.caps().iter().any(|s| is_list(s.name()))
        })
    };
    f.uri_type() == gst::URIType::Src
        || klass
            .split('/')
            .any(|k| matches!(k, "Network" | "Adaptive"))
        || (klass.contains("Demuxer") && takes_list())
}

/// Takes every GStreamer element that fetches out of this process, except those named in `keep`.
/// Call it before each pipeline: loading a plugin lists its elements again.
pub fn keep_sources(keep: &[&str]) {
    let registry = gst::Registry::get();
    for feature in registry.features(gst::ElementFactory::static_type()).iter() {
        let Some(f) = feature.downcast_ref::<gst::ElementFactory>() else {
            continue;
        };
        if !keep.contains(&f.name().as_str()) && fetches(f) {
            registry.remove_feature(feature);
        }
    }
}
