use pikko_agent::ToolCall;
use pikko_agent::router::{Route, route};
use serde_json::json;

fn direct(tool: &str, args: serde_json::Value) -> Route {
    Route::Direct(ToolCall {
        tool: tool.into(),
        args,
    })
}

#[test]
fn brightness_up() {
    assert_eq!(
        route("brightness up", false),
        direct("display.adjust_brightness", json!({"delta": 10}))
    );
}

#[test]
fn everyday_words_for_louder_and_brighter() {
    let up_vol = direct("audio.adjust_volume", json!({"delta": 10}));
    let down_vol = direct("audio.adjust_volume", json!({"delta": -10}));
    let up_br = direct("display.adjust_brightness", json!({"delta": 10}));
    let down_br = direct("display.adjust_brightness", json!({"delta": -10}));
    for t in [
        "louder",
        "Louder please",
        "make it louder",
        "make it a bit louder",
        "please make it louder",
        "make it louder a bit please",
        "Louder!",
    ] {
        assert_eq!(route(t, false), up_vol, "{t}");
    }
    for t in [
        "quieter",
        "softer",
        "make it a bit quieter",
        "please make it softer",
    ] {
        assert_eq!(route(t, false), down_vol, "{t}");
    }
    for t in [
        "brighter",
        "make it brighter",
        "make it a bit brighter please",
    ] {
        assert_eq!(route(t, false), up_br, "{t}");
    }
    for t in [
        "dimmer",
        "darker",
        "make it a little dimmer",
        "please make it darker",
    ] {
        assert_eq!(route(t, false), down_br, "{t}");
    }
    for t in [
        "why is it so quiet",
        "it is too loud",
        "make it louder than the neighbours",
        "make the quieter option the default",
    ] {
        assert_eq!(route(t, false), Route::Local, "{t}");
    }
}

#[test]
fn volume_down() {
    assert_eq!(
        route("turn the volume down", false),
        direct("audio.adjust_volume", json!({"delta": -10}))
    );
}

#[test]
fn mute() {
    assert_eq!(
        route("mute", false),
        direct("audio.mute", json!({"on": true}))
    );
    assert_eq!(
        route("Unmute", false),
        direct("audio.mute", json!({"on": false}))
    );
}

#[test]
fn set_brightness_percent() {
    assert_eq!(
        route("set brightness to 40%", false),
        direct("display.set_brightness", json!({"percent": 40}))
    );
}

#[test]
fn making_things_go_to_cloud_unless_device_only() {
    assert_eq!(route("make 3 slides about my bakery", false), Route::Cloud);
    assert_eq!(route("make 3 slides about my bakery", true), Route::Local);
}

#[test]
fn everything_else_is_local() {
    assert_eq!(route("why is my laptop slow", false), Route::Local);
    assert_eq!(
        route("why is the volume so low on this video", false),
        Route::Local
    );
}

#[test]
fn free_up_space_is_a_direct_cleanup() {
    for text in [
        "free up space",
        "Free up some disk space please",
        "clean up my computer",
    ] {
        assert_eq!(
            route(text, false),
            direct("storage.cleanup", json!({})),
            "{text}"
        );
    }
}

/// What an empty Home offers to try (EXAMPLES in
/// desktop/ui/src/surfaces/home/model.ts; the third is a job, which the page
/// makes itself). More words after "space" would need a model.
#[test]
fn the_examples_on_home_are_understood() {
    assert_eq!(
        route("Free up space", false),
        direct("storage.cleanup", json!({}))
    );
    // Found by the model, on this computer: nothing about it goes to the cloud.
    assert_eq!(route("Find my electricity bill", false), Route::Local);
}

#[test]
fn only_real_make_something_requests_go_to_the_cloud() {
    for text in [
        "write a leave letter",
        "make 3 slides about my bakery",
        "create a spreadsheet for monthly expenses",
        "build me a timetable",
        "draft an email to the landlord",
        "generate a poster for the sale",
    ] {
        assert_eq!(route(text, false), Route::Cloud, "{text}");
    }
    // Text size has its own direct tool (first-run, Dec 4): never the cloud.
    assert!(matches!(
        route("make the text bigger", false),
        Route::Direct(ToolCall { ref tool, .. }) if tool == "display.adjust_text_scale"
    ));
    for text in [
        "uninstall this app",
        "why is the app slow",
        "open the document I was reading",
        "write down my wifi password",
        "create a new folder called taxes",
    ] {
        assert_eq!(route(text, false), Route::Local, "{text}");
    }
}

#[test]
fn the_artefact_noun_must_follow_the_verb_closely() {
    for text in [
        "create a reminder to email mom",
        "write a note about the report",
    ] {
        assert_eq!(route(text, false), Route::Local, "{text}");
    }
    for text in [
        "make me a presentation about our bakery",
        "write a leave letter to my manager",
    ] {
        assert_eq!(route(text, false), Route::Cloud, "{text}");
    }
}

#[test]
fn router_media_patterns() {
    for text in [
        "play",
        "Play music",
        "please resume the music",
        "resume",
        "play the music.",
    ] {
        assert_eq!(
            route(text, false),
            direct("media.play", json!({})),
            "{text}"
        );
    }
    for text in [
        "pause",
        "Pause the music",
        "stop music",
        "please stop the music!",
    ] {
        assert_eq!(
            route(text, false),
            direct("media.pause", json!({})),
            "{text}"
        );
    }
    for text in [
        "next song",
        "skip this track",
        "please skip the song",
        "Next track",
    ] {
        assert_eq!(
            route(text, false),
            direct("media.next", json!({})),
            "{text}"
        );
    }
    for text in [
        "play the slides",
        "stop",
        "pause the video",
        "next",
        "play some jazz",
    ] {
        assert!(
            !matches!(route(text, false), Route::Direct(_)),
            "{text} must not be a music command"
        );
    }
}

const SUMMARISE_MARKER: &str = "[pikko:summarise-note]\n";

#[test]
fn the_summarise_marker_goes_to_the_cloud() {
    let text = format!(
        "{SUMMARISE_MARKER}Summarise this note in at most three sentences.\n---\nMilk, eggs, bread for Saturday"
    );
    assert_eq!(route(&text, false), Route::Cloud);
    // Device-only still keeps everything on the device.
    assert_eq!(route(&text, true), Route::Local);
}

#[test]
fn similar_text_without_the_exact_marker_is_not_widened() {
    for t in [
        "Summarise this note in at most three sentences.\n---\nMilk, eggs, bread for Saturday",
        "Summarise this: Milk, eggs, bread for Saturday",
        "[pikko:summarise-note] inline, no newline",
        "[PIKKO:SUMMARISE-NOTE]\nbody",
        "please [pikko:summarise-note]\nbody",
        " [pikko:summarise-note]\nbody",
        "[pikko:summarise-note",
    ] {
        assert_eq!(route(t, false), Route::Local, "{t:?}");
    }
}

#[test]
fn please_can_end_any_fixed_command() {
    assert_eq!(
        route("Set the volume to 40 please", false),
        direct("audio.set_volume", json!({"percent": 40}))
    );
    assert_eq!(
        route("pause the music please", false),
        direct("media.pause", json!({}))
    );
    assert_eq!(
        route("next song please", false),
        direct("media.next", json!({}))
    );
    assert_eq!(
        route("make the text bigger please", false),
        direct("display.adjust_text_scale", json!({"direction": "bigger"}))
    );
    assert_eq!(
        route("play the music please", false),
        direct("media.play", json!({}))
    );
}
