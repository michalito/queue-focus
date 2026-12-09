//! The current task's panel: the loudest thing on either page. The queue wears
//! it as a full-width band under the header bar; the board as a card in its
//! own quadrant, with the word "Done" spelt out and a tag chip standing by
//! even when there is no tag to show.
use super::Rendered;
use crate::ui::dnd::{task_drag_source, Highlight};
use crate::ui::widgets::{chip_label, clickable, icon_button, placeholder_label, tooltip_when_cut};
use crate::ui::{Page, Ui};
use adw::prelude::*;
use gtk::pango;
use qf_core::{Bucket, Tag, Task};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeroStyle {
    Banner,
    Card,
}

impl HeroStyle {
    fn of(page: Page) -> HeroStyle {
        match page {
            Page::Board => HeroStyle::Card,
            Page::Queue | Page::Settings => HeroStyle::Banner,
        }
    }
}

impl Ui {
    /// The panel itself, filled by every rebuild. Dropping on it promotes:
    /// the task takes over and the one shown steps back to the front of Next.
    pub(super) fn make_hero(self: &Rc<Self>, page: Page, classes: &[&str]) -> gtk::Box {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(match HeroStyle::of(page) {
                HeroStyle::Card => 8,
                HeroStyle::Banner => 6,
            })
            .css_classes(classes.to_vec())
            .build();
        self.current_drop(&root, Highlight::Ring);
        if page == Page::Board {
            root.add_controller(task_drag_source());
        }
        root
    }

    /// The one task you're doing right now, or how to get one.
    pub(super) fn build_hero(
        self: &Rc<Self>,
        page: Page,
        root: &gtk::Box,
        current: Option<&Task>,
        rendered: &mut Rendered,
    ) {
        let style = HeroStyle::of(page);
        while let Some(child) = root.first_child() {
            root.remove(&child);
        }

        let Some(task) = current else {
            root.add_css_class("empty");
            // Not a task, so not a stop for the keyboard either.
            root.set_widget_name("hero");
            root.set_cursor_from_name(None);
            root.set_focusable(false);
            // The board's header names the quadrant already.
            if style == HeroStyle::Banner {
                root.append(
                    &gtk::Label::builder()
                        .label(Bucket::Now.label())
                        .xalign(0.0)
                        .css_classes(["bucket-header"])
                        .build(),
                );
            }
            let empty = placeholder_label();
            let text = match style {
                HeroStyle::Banner => "empty — promote one ↑",
                HeroStyle::Card => "empty — drop a task here",
            };
            empty.set_label(text);
            // The last task's title was written here; it has to go with it.
            root.update_property(&[gtk::accessible::Property::Label(text)]);
            if style == HeroStyle::Card {
                empty.set_vexpand(true);
                empty.set_valign(gtk::Align::Center);
                empty.set_halign(gtk::Align::Center);
            }
            root.append(&empty);
            return;
        };
        root.remove_css_class("empty");
        let id = task.id;
        // The hero stands in for the current task's row: j/k reach it, and
        // `row_id` finds it, so d/t/r act on it like any other task.
        root.set_widget_name(&format!("task-{id}"));
        if page == Page::Board {
            root.set_cursor_from_name(Some("grab"));
        }
        root.set_focusable(true);
        root.update_property(&[gtk::accessible::Property::Label(&task.title)]);

        let top = gtk::Box::builder().spacing(8).build();
        if style == HeroStyle::Banner {
            top.append(
                &gtk::Label::builder()
                    .label(Bucket::Now.label())
                    .css_classes(["now-label"])
                    .build(),
            );
        }
        // The board keeps a chip standing even when there is no tag, so the
        // click that gives a task one is always in the same place.
        if task.tag.is_some() || style == HeroStyle::Card {
            top.append(&self.chip_button(id, task.tag));
        }
        top.append(&self.hero_timer(task.is_paused(), rendered));
        root.append(&top);

        let title = if self.renames_on(id, page) {
            let entry = self.rename_entry(id, rendered);
            // Keep the title's weight while editing so the hero does not jump.
            entry.add_css_class("rename-title");
            entry.upcast::<gtk::Widget>()
        } else {
            let title = gtk::Label::builder()
                .label(&task.title)
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                // Break inside words: a bare URL must not widen the window.
                .wrap_mode(pango::WrapMode::WordChar)
                .lines(if style == HeroStyle::Banner { 3 } else { -1 })
                .ellipsize(if style == HeroStyle::Banner {
                    pango::EllipsizeMode::End
                } else {
                    pango::EllipsizeMode::None
                })
                .css_classes(["current-title"])
                .build();
            tooltip_when_cut(&title);
            title.upcast()
        };
        let done = self.done_button(id, style);
        self.focus_control(rendered, &done);
        let menu = self.task_menu(id, Bucket::Now, &["flat", "hero-btn"]);

        match style {
            // The queue's band is one line of title with its buttons beside it.
            HeroStyle::Banner => {
                let row = gtk::Box::builder().spacing(8).build();
                row.append(&title);
                row.append(&done);
                row.append(&menu);
                root.append(&row);
            }
            // The board spells the title out large, over a line of actions.
            HeroStyle::Card => {
                // Keep all of a long title reachable without making the top
                // quadrant taller than the window and hiding Next/Later.
                let title_scroll = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .min_content_height(60)
                    .max_content_height(196)
                    .propagate_natural_height(true)
                    .vexpand(true)
                    .child(&title)
                    .build();
                root.append(&title_scroll);
                menu.set_hexpand(true);
                menu.set_halign(gtk::Align::End);
                // 4px on top of the panel's 8px gap: the actions sit a little
                // further from the title than the title does from the clock.
                let row = gtk::Box::builder().spacing(6).margin_top(4).build();
                row.append(&done);
                row.append(&menu);
                root.append(&row);
            }
        }
    }

    /// The tag chip as a button: one click cycles the tag.
    fn chip_button(self: &Rc<Self>, id: u64, tag: Option<Tag>) -> gtk::Button {
        let button = gtk::Button::builder()
            .child(&chip_label(tag))
            .tooltip_text("Cycle tag (t)")
            .valign(gtk::Align::Center)
            .focusable(false)
            .css_classes(["flat", "chip-btn"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label("Cycle tag")]);
        clickable(&button);
        let this = self.clone();
        button.connect_clicked(move |_| {
            this.request(|s| s.cycle_tag(id));
        });
        button
    }

    /// The clock. The pause glyph keeps its space so the time never shifts.
    fn hero_timer(self: &Rc<Self>, paused: bool, rendered: &mut Rendered) -> gtk::Button {
        let timer = gtk::Label::builder()
            .css_classes(["timer", "monospace", "numeric"])
            .build();
        let glyph = gtk::Image::from_icon_name(if paused {
            "media-playback-start-symbolic"
        } else {
            "media-playback-pause-symbolic"
        });
        glyph.add_css_class("pause-glyph");
        let clock = gtk::Box::builder().spacing(6).build();
        clock.append(&glyph);
        clock.append(&timer);
        let mut classes = vec!["flat", "timer-btn"];
        if paused {
            classes.push("paused");
        }
        let button = gtk::Button::builder()
            .child(&clock)
            .tooltip_text(if paused { "Resume (p)" } else { "Pause (p)" })
            .halign(gtk::Align::End)
            .hexpand(true)
            .focusable(false)
            .css_classes(classes)
            .build();
        button.update_property(&[gtk::accessible::Property::Label(if paused {
            "Resume"
        } else {
            "Pause"
        })]);
        clickable(&button);
        let this = self.clone();
        button.connect_clicked(move |_| {
            this.request(|s| s.toggle_pause());
        });
        self.focus_control(rendered, &button);
        rendered.timers.push(timer);
        button
    }

    /// Done: delete the current task and pull the next one up. The board has
    /// the room to say so in words.
    fn done_button(self: &Rc<Self>, id: u64, style: HeroStyle) -> gtk::Button {
        const TIP: &str = "Done — delete and pull the next task (d)";
        let this = self.clone();
        if style == HeroStyle::Banner {
            return icon_button(
                "object-select-symbolic",
                TIP,
                &["flat", "hero-btn"],
                move || this.complete(id),
            );
        }
        let content = gtk::Box::builder().spacing(8).build();
        content.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        content.append(&gtk::Label::new(Some("Done")));
        let button = gtk::Button::builder()
            .child(&content)
            .tooltip_text(TIP)
            .valign(gtk::Align::Center)
            .focusable(false)
            .css_classes(["hero-done"])
            .build();
        clickable(&button);
        button.connect_clicked(move |_| this.complete(id));
        button
    }
}
