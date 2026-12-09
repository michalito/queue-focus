//! Small builders the windows share, and the one thing every task widget
//! carries: its task's id, in its name.
use adw::prelude::*;
use gtk::{gdk, glib};
use qf_core::{Bucket, Tag};
use std::rc::Rc;

/// Task rows carry their id in the widget name ("task-<id>"), and so does the
/// hero while it shows a task.
pub(super) fn row_id(row: &impl IsA<gtk::Widget>) -> Option<u64> {
    row.widget_name().strip_prefix("task-")?.parse().ok()
}

pub(super) fn is_ctrl(mods: gdk::ModifierType) -> bool {
    mods.contains(gdk::ModifierType::CONTROL_MASK)
}

/// A bucket's header: uppercase label plus its count.
pub(super) fn section_header(bucket: Bucket, divided: bool) -> (gtk::Box, gtk::Label) {
    let label = gtk::Label::builder()
        .label(bucket.label())
        .css_classes(["bucket-header"])
        .build();
    let count = gtk::Label::builder()
        .css_classes(["section-count"])
        .hexpand(true)
        .xalign(0.0)
        .build();
    let classes: Vec<&str> = if divided {
        vec!["section-header", "divided"]
    } else {
        vec!["section-header"]
    };
    let head_box = gtk::Box::builder()
        .spacing(6)
        .css_classes(classes)
        .baseline_position(gtk::BaselinePosition::Center)
        .build();
    head_box.append(&label);
    head_box.append(&count);
    (head_box, count)
}

pub(super) fn placeholder_label() -> gtk::Label {
    gtk::Label::builder()
        .label("empty")
        .xalign(0.0)
        .css_classes(["placeholder"])
        .build()
}

/// A task's tag, in one letter. An untagged one shows an outlined dash rather
/// than nothing, so the chip can be a control that is always there.
pub(super) fn chip_label(tag: Option<Tag>) -> gtk::Label {
    gtk::Label::builder()
        .label(match tag {
            Some(Tag::Work) => "W",
            Some(Tag::Personal) => "P",
            None => "–",
        })
        .valign(gtk::Align::Center)
        .css_classes(match tag {
            Some(tag) => ["chip", tag.as_str()],
            None => ["chip", "untagged"],
        })
        .build()
}

/// A title the window has cut short says the rest in a tooltip. One that fits
/// has nothing to add, so it shows none: the answer is worked out when the
/// pointer asks, from the layout as it is then.
pub(super) fn tooltip_when_cut(title: &gtk::Label) {
    title.set_has_tooltip(true);
    title.connect_query_tooltip(|title, _, _, _, tooltip| {
        let cut = title.layout().is_ellipsized();
        if cut {
            tooltip.set_text(Some(&title.text()));
        }
        cut
    });
}

/// Everything clickable gets the pointer cursor the design asks for. GTK CSS
/// has no `cursor` property, so it is a per-widget call.
pub(super) fn clickable(widget: &impl IsA<gtk::Widget>) {
    widget.set_cursor_from_name(Some("pointer"));
}

/// A square icon button that stays out of the keyboard's way: Tab and the arrow
/// keys keep moving between rows.
pub(super) fn icon_button(
    icon: &str,
    tip: &str,
    classes: &[&str],
    f: impl Fn() + 'static,
) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tip)
        .valign(gtk::Align::Center)
        .focusable(false)
        .css_classes(classes.to_vec())
        .build();
    clickable(&button);
    button.connect_clicked(move |_| f());
    button
}

/// One line of a hand-built menu: a flat button with an optional key hint.
pub(super) fn menu_item(
    popover: &gtk::Popover,
    label: &str,
    accel: Option<&str>,
    destructive: bool,
    f: impl Fn() + 'static,
) -> gtk::Button {
    let content = gtk::Box::builder().spacing(12).build();
    content.append(
        &gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    if let Some(accel) = accel {
        content.append(
            &gtk::Label::builder()
                .label(accel)
                .css_classes(["menu-accel", "monospace"])
                .build(),
        );
    }
    let mut classes = vec!["flat", "menu-item"];
    if destructive {
        classes.push("destructive");
    }
    let button = gtk::Button::builder()
        .child(&content)
        .css_classes(classes)
        .build();
    // With both a label and a key hint inside, GTK cannot pick a name for it,
    // so spell it out or a screen reader announces an unnamed button.
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    clickable(&button);
    let popover = popover.downgrade();
    // The action rebuilds the row this popover hangs off, so run it once the
    // popover is done emitting rather than tearing it down under itself.
    let f = Rc::new(f);
    button.connect_clicked(move |_| {
        if let Some(popover) = popover.upgrade() {
            popover.popdown();
        }
        let f = f.clone();
        glib::idle_add_local_once(move || f());
    });
    button
}

pub(super) fn menu_separator() -> gtk::Separator {
    let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
    separator.add_css_class("menu-sep");
    separator
}
