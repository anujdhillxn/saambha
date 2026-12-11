//! Tooltips for widgets the chat builds many of at once. Setting a widget's tooltip text takes most of
//! a millisecond, as GTK checks then whether the pointer's over it, so a conversation's steps and
//! checks would take that each to open; these give theirs only when the pointer comes to them.

use gtk::prelude::*;

/// Shows [text] as [widget]'s tooltip.
pub fn set(widget: &impl IsA<gtk::Widget>, text: &str) {
    let text = text.to_string();
    widget.set_has_tooltip(true);
    widget.connect_query_tooltip(move |_, _, _, _, tooltip| {
        tooltip.set_text(Some(&text));
        true
    });
}
