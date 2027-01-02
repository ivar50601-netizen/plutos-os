#![cfg(feature = "engine")]
use gstreamer as gst;
use pikko_music_core::offline::keep_sources;

fn there(name: &str) -> bool {
    gst::ElementFactory::find(name).is_some()
}

fn opens(uri: &str) -> bool {
    gst::Element::make_from_uri(gst::URIType::Src, uri, None).is_ok()
}

// One test: the elements belong to the whole process.
#[test]
fn only_the_sources_named_stay() {
    gst::init().unwrap();
    for name in ["souphttpsrc", "udpsrc", "hlsdemux2", "dashdemux2"] {
        assert!(there(name), "{name} is missing before");
    }

    keep_sources(&["filesrc", "souphttpsrc"]);
    assert!(opens("https://127.0.0.1/x") && opens("file:///x"));
    for name in [
        "udpsrc",
        "rtspsrc",
        "giosrc",
        "hlsdemux2",
        "dashdemux2",
        "mssdemux2",
        "hlsdemux",
        "dashdemux",
        "sdpdemux",
    ] {
        assert!(!there(name), "{name} is still there");
    }

    keep_sources(&["filesrc"]);
    for uri in [
        "http://127.0.0.1/x",
        "https://127.0.0.1/x",
        "rtsp://127.0.0.1/x",
    ] {
        assert!(!opens(uri), "{uri} still opens");
    }
    assert!(opens("file:///x"));
    for name in [
        "playbin3",
        "qtdemux",
        "oggdemux",
        "opusdec",
        "mpg123audiodec",
    ] {
        assert!(there(name), "{name} is gone");
    }
}
