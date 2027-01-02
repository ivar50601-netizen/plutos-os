//! AT-SPI role names to the macOS role words the agent already understands.

/// Role name (`Accessible.GetRoleName`) to its macOS word. A `text` role is a
/// single-line field here; use `translate_role_with_states` when the
/// `multi line` state is known.
pub fn translate_role(atspi_role: &str) -> &'static str {
    match atspi_role {
        "frame" | "window" => "AXWindow",
        "dialog" | "alert" | "file chooser" | "color chooser" | "font chooser" => "AXSheet",
        "popup menu" | "menu" => "AXMenu",
        "menu bar" => "AXMenuBar",
        "menu item" | "check menu item" | "radio menu item" | "tearoff menu item" => "AXMenuItem",
        // GTK 4 reports a plain button as "button", GTK 3 and Qt as "push button".
        "push button" | "button" | "toggle button" | "push button menu" => "AXButton",
        "check box" | "switch" => "AXCheckBox",
        "radio button" => "AXRadioButton",
        "combo box" | "autocomplete" => "AXComboBox",
        "slider" | "dial" => "AXSlider",
        "spin button" => "AXIncrementor",
        "entry" | "text" | "editbar" | "date editor" => "AXTextField",
        "password text" => "AXSecureTextField",
        "terminal" => "AXTextArea",
        "label" | "static" => "AXStaticText",
        "link" => "AXLink",
        "heading" => "AXHeading",
        "image" | "icon" => "AXImage",
        "page tab" => "AXTab",
        "table cell" | "list item" | "tree item" => "AXCell",
        "document web" => "AXWebArea",
        // tool bar, panel, filler, section, scroll pane, viewport, list,
        // table, tree and anything unlisted
        _ => "AXGroup",
    }
}

/// Like `translate_role`, but a `text` role with the `multi line` state is a
/// text area.
pub fn translate_role_with_states(atspi_role: &str, multi_line: bool) -> &'static str {
    if atspi_role == "text" && multi_line {
        "AXTextArea"
    } else {
        translate_role(atspi_role)
    }
}

/// Only a password field is secure by role.
pub fn is_secure_role(atspi_role: &str) -> bool {
    atspi_role == "password text"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_text_is_secure_and_ax_secure_text_field() {
        assert!(is_secure_role("password text"));
        assert_eq!(translate_role("password text"), "AXSecureTextField");
        assert!(!is_secure_role("entry"));
        assert!(!is_secure_role("text"));
    }

    #[test]
    fn every_listed_role_maps_to_its_ax_word() {
        let rows: &[(&str, &str)] = &[
            ("frame", "AXWindow"),
            ("window", "AXWindow"),
            ("dialog", "AXSheet"),
            ("alert", "AXSheet"),
            ("file chooser", "AXSheet"),
            ("color chooser", "AXSheet"),
            ("font chooser", "AXSheet"),
            ("popup menu", "AXMenu"),
            ("menu", "AXMenu"),
            ("menu bar", "AXMenuBar"),
            ("menu item", "AXMenuItem"),
            ("check menu item", "AXMenuItem"),
            ("radio menu item", "AXMenuItem"),
            ("push button", "AXButton"),
            ("button", "AXButton"),
            ("toggle button", "AXButton"),
            ("check box", "AXCheckBox"),
            ("switch", "AXCheckBox"),
            ("radio button", "AXRadioButton"),
            ("combo box", "AXComboBox"),
            ("slider", "AXSlider"),
            ("spin button", "AXIncrementor"),
            ("entry", "AXTextField"),
            ("text", "AXTextField"),
            ("password text", "AXSecureTextField"),
            ("terminal", "AXTextArea"),
            ("label", "AXStaticText"),
            ("static", "AXStaticText"),
            ("link", "AXLink"),
            ("heading", "AXHeading"),
            ("image", "AXImage"),
            ("icon", "AXImage"),
            ("page tab", "AXTab"),
            ("table cell", "AXCell"),
            ("list item", "AXCell"),
            ("tool bar", "AXGroup"),
            ("panel", "AXGroup"),
            ("filler", "AXGroup"),
            ("section", "AXGroup"),
            ("scroll pane", "AXGroup"),
            ("viewport", "AXGroup"),
            ("list", "AXGroup"),
            ("table", "AXGroup"),
            ("tree", "AXGroup"),
            ("document web", "AXWebArea"),
            ("push button menu", "AXButton"),
            ("autocomplete", "AXComboBox"),
            ("dial", "AXSlider"),
            ("editbar", "AXTextField"),
            ("tree item", "AXCell"),
            ("tearoff menu item", "AXMenuItem"),
            ("date editor", "AXTextField"),
        ];
        for (role, word) in rows {
            assert_eq!(translate_role(role), *word, "role {role}");
        }
    }

    #[test]
    fn multi_line_text_is_a_text_area() {
        assert_eq!(translate_role_with_states("text", true), "AXTextArea");
        assert_eq!(translate_role_with_states("text", false), "AXTextField");
        assert_eq!(translate_role_with_states("entry", true), "AXTextField");
        assert_eq!(
            translate_role_with_states("password text", true),
            "AXSecureTextField"
        );
        assert_eq!(translate_role_with_states("push button", true), "AXButton");
    }

    #[test]
    fn unknown_role_is_group() {
        assert_eq!(translate_role("frobnicator"), "AXGroup");
        assert_eq!(translate_role(""), "AXGroup");
    }
}
