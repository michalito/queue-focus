//! The Settings page: the reminder first, then the rules that keep it quiet,
//! then the small things, and sync when it is set up. One scrolling column of
//! cards in the queue's clothes. Every change applies at once; the service
//! writes it a moment later.
mod sync;

use super::widgets::clickable;
use super::Ui;
use adw::prelude::*;
use gtk::{gdk, glib, pango};
use qf_core::{
    long_elapsed, Bucket, FlashColor, FlashStatus, Hold, Intensity, Settings, Theme, TimeOfDay,
    INTERVAL_MAX, INTERVAL_MIN,
};
use std::cell::Cell;
use std::rc::Rc;

/// Bucket order in the "⏎ adds to" control: the usual answer comes first.
const BUCKET_ORDER: [Bucket; 4] = [Bucket::Next, Bucket::Now, Bucket::Side, Bucket::Later];

/// Puts one stored setting into the control that shows it.
type Follow = Box<dyn Fn(&Settings)>;

pub(super) struct SettingsPage {
    /// Set while stored values go into the controls, so the handlers they
    /// fire do not write the same value straight back.
    syncing: Rc<Cell<bool>>,
    controls: Vec<Follow>,
    /// "Next flash in …" under "Try it", and the button for one now.
    countdown: gtk::Label,
    flash_now: gtk::Button,
}

impl SettingsPage {
    /// Put the stored settings into every control on the page.
    fn show(&self, settings: &Settings) {
        if self.syncing.replace(true) {
            return;
        }
        for follow in &self.controls {
            follow(settings);
        }
        self.syncing.set(false);
    }

    fn show_countdown(&self, status: &FlashStatus) {
        match status.remaining {
            Some(secs) => self
                .countdown
                .set_label(&format!("Next flash in {}", long_elapsed(secs))),
            None => self
                .countdown
                .set_label(&format!("No flash: {}", status.hold.reason())),
        }
        // Nothing in Now is the one hold a flash cannot be asked for either.
        self.flash_now
            .set_sensitive(status.hold != Hold::NoCurrentTask);
    }
}

/// The page while it is built: its controls so far, the settings they start
/// from, and the guard their handlers check.
struct Builder {
    ui: Rc<Ui>,
    syncing: Rc<Cell<bool>>,
    settings: Settings,
    follows: Vec<Follow>,
}

impl Ui {
    pub(super) fn build_settings_page(self: &Rc<Self>) -> (gtk::Widget, SettingsPage) {
        let mut page = Builder {
            ui: self.clone(),
            syncing: Rc::new(Cell::new(false)),
            settings: self.service.settings().clone(),
            follows: Vec::new(),
        };
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(22)
            .css_classes(["settings-page"])
            .build();
        self.sync_settings_card(&column);

        let card = settings_card(
            &column,
            "Reminder",
            Some(
                "The screen flashes the current task and its time. Never while Now is empty. \
                 The GNOME Shell extension draws the flash.",
            ),
        );
        page.interval_row(&card);
        page.switch_row(
            &card,
            "Vary the flash",
            Some("Picks one of six styles at random, so you do not learn to ignore the one."),
            |s| s.vary,
            |s, on| s.vary = on,
        );
        page.choice_row(
            &card,
            "Intensity",
            None,
            &Intensity::ALL.map(|i| (i, i.label())),
            |s| s.intensity,
            |s, v| s.intensity = v,
        );
        page.choice_row(
            &card,
            "Color",
            None,
            &FlashColor::ALL.map(|c| (c, c.label())),
            |s| s.color,
            |s, v| s.color = v,
        );
        let (countdown, flash_now) = self.try_it_row(&card);

        let card = settings_card(&column, "Quiet", Some("When the reminder holds back."));
        page.switch_row(
            &card,
            "While the timer is paused",
            Some("A paused task is a deliberate break."),
            |s| s.quiet_paused,
            |s, on| s.quiet_paused = on,
        );
        page.switch_row(
            &card,
            "Outside hours",
            None,
            |s| s.quiet_hours,
            |s, on| s.quiet_hours = on,
        );
        page.quiet_hours_row(&card);

        let card = settings_card(&column, "Appearance", None);
        page.choice_row(
            &card,
            "Theme",
            None,
            &Theme::ALL.map(|t| (t, t.label())),
            |s| s.theme,
            |s, v| s.theme = v,
        );

        let card = settings_card(&column, "Top bar", None);
        page.switch_row(
            &card,
            "Show elapsed time",
            Some("Off keeps the title alone: <tt>● ship v0.1</tt>"),
            |s| s.show_timer,
            |s, on| s.show_timer = on,
        );

        let card = settings_card(&column, "Quick add", None);
        page.choice_row(
            &card,
            "⏎ adds to",
            Some(if self.service.engine().sync_status().is_some() {
                "Uses this queue even while Now is empty. Now changes need a connection; @markers still win."
            } else {
                "To Now while Now is empty. Ctrl+⏎ always goes to Now; @markers still win."
            }),
            &BUCKET_ORDER.map(|b| (b, b.label())),
            |s| s.default_bucket,
            |s, v| s.default_bucket = v,
        );

        let page = SettingsPage {
            syncing: page.syncing,
            controls: page.follows,
            countdown,
            flash_now,
        };
        page.show_countdown(&self.service.flash_status());
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column)
            .vexpand(true)
            .build();
        (root.upcast(), page)
    }

    /// Put the stored settings back into every control on the page.
    pub(super) fn sync_settings(&self) {
        if let Some(main) = self.main.get() {
            let settings = self.service.settings().clone();
            main.settings.show(&settings);
        }
        self.refresh_countdown();
    }

    /// The line under "Try it", once a second and after every change.
    pub(super) fn refresh_countdown(&self) {
        if let Some(main) = self.main.get() {
            main.settings.show_countdown(&self.service.flash_status());
        }
    }

    /// "Try it": how long until the next flash, and a button for one now.
    fn try_it_row(self: &Rc<Self>, card: &gtk::Box) -> (gtk::Label, gtk::Button) {
        let row = settings_row(card);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        text.append(&gtk::Label::builder().label("Try it").xalign(0.0).build());
        let countdown = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["settings-subtitle"])
            .build();
        text.append(&countdown);
        row.append(&text);

        let button = gtk::Button::builder()
            .label("Flash now")
            .valign(gtk::Align::Center)
            .build();
        clickable(&button);
        let this = self.clone();
        button.connect_clicked(move |_| {
            if !this.service.flash_now() {
                this.alert(
                    "Nothing to flash",
                    "The reminder shows the current task, and Now is empty.",
                );
            }
        });
        row.append(&button);
        (countdown, button)
    }
}

impl Builder {
    /// Have `f` put the stored settings into a control: now, and after every
    /// change. Behind the guard, since putting a value into a control makes
    /// the control report it.
    fn follow(&mut self, f: impl Fn(&Settings) + 'static) {
        let was = self.syncing.replace(true);
        f(&self.settings);
        self.syncing.set(was);
        self.follows.push(Box::new(f));
    }

    /// "Flash every": the value, the slider, and the marks along it.
    fn interval_row(&mut self, card: &gtk::Box) {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["settings-row", "settings-slider-row"])
            .build();

        let top = gtk::Box::builder().spacing(8).build();
        top.append(
            &gtk::Label::builder()
                .label("Flash every")
                .xalign(0.0)
                .hexpand(true)
                .build(),
        );
        let value = gtk::Label::builder()
            .css_classes(["settings-value", "monospace", "numeric"])
            .build();
        top.append(&value);
        row.append(&top);

        let scale = gtk::Scale::with_range(
            gtk::Orientation::Horizontal,
            INTERVAL_MIN as f64,
            INTERVAL_MAX as f64,
            1.0,
        );
        scale.set_draw_value(false);
        scale.set_round_digits(0);
        scale.set_hexpand(true);
        for (at, label) in [
            (INTERVAL_MIN as f64, "1m"),
            (15.0, "15"),
            (30.0, "30"),
            (60.0, "60"),
            (INTERVAL_MAX as f64, "90"),
        ] {
            scale.add_mark(at, gtk::PositionType::Bottom, Some(label));
        }
        scale.update_property(&[gtk::accessible::Property::Label("Flash every, in minutes")]);
        clickable(&scale);
        row.append(&scale);
        card.append(&row);

        let (this, syncing) = (self.ui.clone(), self.syncing.clone());
        scale.connect_value_changed(move |s| {
            if syncing.get() {
                return;
            }
            let minutes = s.value().round().max(0.0) as u32;
            this.service.update_settings(|s| s.interval_min = minutes);
        });

        self.follow(move |s| {
            scale.set_value(s.interval_min as f64);
            value.set_label(&format!("{} min", s.interval_min));
        });
    }

    /// A row whose control is a switch.
    fn switch_row(
        &mut self,
        card: &gtk::Box,
        title: &str,
        subtitle: Option<&str>,
        get: impl Fn(&Settings) -> bool + 'static,
        set: impl Fn(&mut Settings, bool) + 'static,
    ) {
        let row = settings_row(card);
        row.append(&row_label(title, subtitle));
        let switch = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .css_classes(["settings-switch"])
            .build();
        clickable(&switch);
        // Named for a screen reader: the switch itself carries no text.
        switch.update_property(&[gtk::accessible::Property::Label(title)]);
        row.append(&switch);

        let (this, syncing) = (self.ui.clone(), self.syncing.clone());
        switch.connect_active_notify(move |s| {
            if syncing.get() {
                return;
            }
            let on = s.is_active();
            this.service.update_settings(|settings| set(settings, on));
        });

        self.follow(move |s| switch.set_active(get(s)));
    }

    /// A row whose control is a segmented button group.
    fn choice_row<T: Copy + PartialEq + 'static>(
        &mut self,
        card: &gtk::Box,
        title: &str,
        subtitle: Option<&str>,
        options: &[(T, &str)],
        get: impl Fn(&Settings) -> T + 'static,
        set: impl Fn(&mut Settings, T) + 'static,
    ) {
        let row = settings_row(card);
        row.append(&row_label(title, subtitle));

        // Four choices only fit across a 400px window at a tighter padding.
        let classes: Vec<&str> = if options.len() > 3 {
            vec!["view-switch", "narrow"]
        } else {
            vec!["view-switch"]
        };
        let group = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes(classes)
            .build();
        let set = Rc::new(set);
        let mut buttons: Vec<(T, gtk::ToggleButton)> = Vec::new();
        for (value, label) in options {
            let button = gtk::ToggleButton::builder().label(*label).build();
            if let Some((_, first)) = buttons.first() {
                button.set_group(Some(first));
            }
            clickable(&button);
            group.append(&button);

            let (this, syncing, set) = (self.ui.clone(), self.syncing.clone(), set.clone());
            let value = *value;
            button.connect_toggled(move |b| {
                if !b.is_active() || syncing.get() {
                    return;
                }
                this.service
                    .update_settings(|settings| set(settings, value));
            });
            buttons.push((value, button));
        }
        row.append(&group);

        self.follow(move |s| {
            let active = get(s);
            for (value, button) in &buttons {
                if *value == active {
                    button.set_active(true);
                }
            }
        });
    }

    /// The hours the reminder is allowed to flash in, shown only while the
    /// switch above it is on.
    fn quiet_hours_row(&mut self, card: &gtk::Box) {
        let row = settings_row(card);
        row.append(
            &gtk::Label::builder()
                .label("Flash only between")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["settings-dim"])
                .build(),
        );
        row.append(&self.time_entry("Flash from", |s| s.quiet_from, |s, t| s.quiet_from = t));
        row.append(
            &gtk::Label::builder()
                .label("–")
                .css_classes(["settings-dim"])
                .build(),
        );
        row.append(&self.time_entry("Flash until", |s| s.quiet_to, |s, t| s.quiet_to = t));

        // The row is built into the card and then revealed, so turning the
        // switch on does not have to rebuild anything.
        card.remove(&row);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(150)
            .child(&row)
            .build();
        card.append(&revealer);

        self.follow(move |s| revealer.set_reveal_child(s.quiet_hours));
    }

    /// A five-character clock face. Anything that is not a time is refused and
    /// the entry goes back to the value it is showing for.
    fn time_entry(
        &mut self,
        name: &str,
        get: impl Fn(&Settings) -> TimeOfDay + 'static,
        set: impl Fn(&mut Settings, TimeOfDay) + 'static,
    ) -> gtk::Entry {
        let entry = gtk::Entry::builder()
            .width_chars(5)
            .max_width_chars(5)
            .max_length(5)
            .xalign(0.5)
            .valign(gtk::Align::Center)
            .css_classes(["time-entry", "monospace", "numeric"])
            .build();
        entry.update_property(&[gtk::accessible::Property::Label(name)]);

        let get = Rc::new(get);
        // The stored value, as the entry shows it.
        let stored = {
            let (this, get) = (self.ui.clone(), get.clone());
            move || get(&this.service.settings()).to_string()
        };
        // Commit on Enter and when the entry is left; a value that will not
        // parse is dropped rather than half-applied.
        let commit = {
            let (this, syncing, stored) = (self.ui.clone(), self.syncing.clone(), stored.clone());
            move |e: &gtk::Entry| {
                if syncing.get() {
                    return;
                }
                if let Some(time) = TimeOfDay::parse(&e.text()) {
                    this.service.update_settings(|s| set(s, time));
                }
                // A time the store rounded or refused must not stay on screen.
                e.set_text(&stored());
            }
        };
        let commit = Rc::new(commit);
        let activate = commit.clone();
        entry.connect_activate(move |e| activate(e));
        let focus = gtk::EventControllerFocus::new();
        let weak = entry.downgrade();
        focus.connect_leave(move |_| {
            if let Some(entry) = weak.upgrade() {
                commit(&entry);
            }
        });
        entry.add_controller(focus);
        let this = self.ui.clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |c, key, _, _| {
            let Some(entry) = c.widget().and_downcast::<gtk::Entry>() else {
                return glib::Propagation::Proceed;
            };
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            let shown = stored();
            if entry.text() == shown {
                this.hide();
            } else {
                entry.set_text(&shown);
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);

        let field = entry.clone();
        self.follow(move |s| field.set_text(&get(s).to_string()));
        entry
    }
}

/// A heading, an optional line of explanation, and the card the rows go in.
fn settings_card(column: &gtk::Box, title: &str, description: Option<&str>) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();
    let heading = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .css_classes(["settings-heading"])
        .build();
    heading.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .css_classes(["settings-group-title"])
            .build(),
    );
    if let Some(description) = description {
        heading.append(
            &gtk::Label::builder()
                .label(description)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["settings-description"])
                .build(),
        );
    }
    section.append(&heading);

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["settings-card"])
        .build();
    section.append(&card);
    column.append(&section);
    card
}

/// One row of a settings card: a label on the left, a control on the right.
/// Every row but a card's first has a hairline over it.
fn settings_row(card: &gtk::Box) -> gtk::Box {
    let classes: Vec<&str> = if card.first_child().is_some() {
        vec!["settings-row", "divided"]
    } else {
        vec!["settings-row"]
    };
    let row = gtk::Box::builder().spacing(12).css_classes(classes).build();
    card.append(&row);
    row
}

/// The label and its explanation. Subtitles may carry Pango markup so a
/// setting can quote what it changes.
fn row_label(title: &str, subtitle: Option<&str>) -> gtk::Box {
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    text.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build(),
    );
    if let Some(subtitle) = subtitle {
        text.append(
            &gtk::Label::builder()
                .label(subtitle)
                .use_markup(true)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .css_classes(["settings-subtitle"])
                .build(),
        );
    }
    text
}
