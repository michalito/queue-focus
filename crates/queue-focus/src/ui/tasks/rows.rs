//! A task's row in a bucket's list, and the menu every task carries.
use super::Rendered;
use crate::ui::dnd::task_drag_source;
use crate::ui::placement::ORDER;
use crate::ui::widgets::{
    chip_label, clickable, icon_button, menu_item, menu_separator, tooltip_when_cut,
};
use crate::ui::{Page, Ui};
use adw::prelude::*;
use gtk::pango;
use qf_core::{Bucket, Task};
use std::rc::Rc;

/// How much furniture a row carries, and how it is dressed. The board's
/// quadrants are each shaped differently, so each gets its own style: Side is a
/// stack of free-standing cards, Next a card of hairline-separated rows, and
/// Later a bare column of dim single lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum RowStyle {
    /// Queue page: title, a "make current" button, and the menu.
    Queue,
    /// Queue page's Later shelf: dim, with a "→ next" shortcut.
    Later,
    /// Board's Side quadrant: a card of its own, tag chip leading.
    SideCard,
    /// Board's Next quadrant: a row in a card, under a hairline.
    BoardRow,
    /// Board's Later quadrant: one dim line, ellipsised.
    BoardLater,
}

impl RowStyle {
    pub(super) fn of(page: Page, bucket: Bucket) -> RowStyle {
        match (page, bucket) {
            (Page::Board, Bucket::Side) => RowStyle::SideCard,
            (Page::Board, Bucket::Later) => RowStyle::BoardLater,
            (Page::Board, _) => RowStyle::BoardRow,
            (_, Bucket::Later) => RowStyle::Later,
            _ => RowStyle::Queue,
        }
    }

    /// How many lines a title may take. Nothing wraps on the queue, whose rows
    /// are one line cut short; the board's quadrants are narrow enough to need
    /// the room. Later is cold storage either way: one line.
    fn wrap_lines(self) -> Option<i32> {
        match self {
            RowStyle::SideCard => Some(2),
            RowStyle::BoardRow => Some(3),
            _ => None,
        }
    }

    /// The space between a row's parts. Side's cards are the roomier ones.
    fn gap(self) -> i32 {
        match self {
            RowStyle::SideCard => 10,
            _ => 8,
        }
    }

    /// Whether rows in this style carry buttons beside the menu. The board's
    /// quadrants are too narrow for them, so there the menu carries everything.
    fn inline_buttons(self) -> bool {
        matches!(self, RowStyle::Queue | RowStyle::Later)
    }

    /// The class its list carries. Rows are dressed through it — `row` is
    /// GTK's own node name for a GtkListBoxRow — so they need none of their own.
    pub(in crate::ui) fn css(self) -> &'static str {
        match self {
            RowStyle::Queue => "queue-rows",
            RowStyle::Later => "later-rows",
            RowStyle::SideCard => "side-cards",
            RowStyle::BoardRow => "board-rows",
            RowStyle::BoardLater => "board-later-rows",
        }
    }
}

impl Ui {
    pub(super) fn build_row(
        self: &Rc<Self>,
        task: &Task,
        page: Page,
        style: RowStyle,
        rendered: &mut Rendered,
    ) -> gtk::ListBoxRow {
        let id = task.id;
        let renaming = self.renames_on(id, page);
        let row = gtk::ListBoxRow::builder()
            // Double-clicking inside the rename entry must not promote the row.
            .activatable(!renaming)
            .name(format!("task-{id}"))
            .css_classes(["task-row"])
            .build();
        row.update_property(&[gtk::accessible::Property::Label(&task.title)]);
        // Every row can be picked up and dragged, and says so. GTK CSS has no
        // `cursor` property, so it is a per-widget call.
        row.set_cursor_from_name(Some("grab"));
        let content = gtk::Box::builder()
            .spacing(style.gap())
            .css_classes(["row-box"])
            .build();
        row.set_child(Some(&content));

        // Side's cards lead with the tag: they are the ones read out of order.
        if style == RowStyle::SideCard {
            if let Some(tag) = task.tag {
                content.append(&chip_label(Some(tag)));
            }
        }
        if renaming {
            content.append(&self.rename_entry(id, rendered));
        } else {
            let title = gtk::Label::builder()
                .label(&task.title)
                .xalign(0.0)
                .hexpand(true)
                .valign(gtk::Align::Center)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(["row-title"])
                .build();
            if let Some(lines) = style.wrap_lines() {
                // Break inside words too, so one long URL cannot set the
                // quadrant's minimum width.
                title.set_wrap(true);
                title.set_wrap_mode(pango::WrapMode::WordChar);
                title.set_lines(lines);
            }
            tooltip_when_cut(&title);
            content.append(&title);
        }
        if style != RowStyle::SideCard {
            if let Some(tag) = task.tag {
                content.append(&chip_label(Some(tag)));
            }
        }
        if style.inline_buttons() {
            let this = self.clone();
            let promote = icon_button(
                "go-top-symbolic",
                "Make current (⏎)",
                &["flat", "row-btn"],
                move || {
                    this.request(|s| s.promote(id));
                },
            );
            self.focus_control(rendered, &promote);
            content.append(&promote);
        }
        if style == RowStyle::Later {
            let this = self.clone();
            let to_next = gtk::Button::builder()
                .label("→ next")
                .tooltip_text("Move to Next")
                .valign(gtk::Align::Center)
                .focusable(false)
                .css_classes(["flat", "to-next-btn"])
                .build();
            clickable(&to_next);
            to_next.connect_clicked(move |_| {
                this.request(|s| s.move_to(id, Bucket::Next, None));
            });
            content.append(&to_next);
        }
        content.append(&self.task_menu(id, task.bucket, &["flat", "row-btn"]));

        row.add_controller(task_drag_source());
        row
    }

    /// The ⋮ menu. Mirrors every keyboard action so the mouse never loses out.
    /// Its popover is built each time it opens, so a rebuild costs one button
    /// a task rather than a menu, and what it offers is what can be done then.
    pub(super) fn task_menu(
        self: &Rc<Self>,
        id: u64,
        bucket: Bucket,
        classes: &[&str],
    ) -> gtk::MenuButton {
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Menu")
            .valign(gtk::Align::Center)
            .focusable(false)
            .css_classes(classes.to_vec())
            .build();
        clickable(&menu);
        let this = self.clone();
        menu.set_create_popup_func(move |menu| {
            menu.set_popover(Some(&this.task_popover(id, bucket)));
        });
        menu
    }

    fn task_popover(self: &Rc<Self>, id: u64, bucket: Bucket) -> gtk::Popover {
        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .build();
        popover.add_css_class("task-menu");
        let items = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();

        if bucket != Bucket::Now {
            let this = self.clone();
            let promote = menu_item(&popover, "Make current", Some("⏎"), false, move || {
                this.request(|s| s.promote(id));
            });
            self.menu_focus_control(&promote);
            items.append(&promote);
        }
        let this = self.clone();
        items.append(&menu_item(
            &popover,
            "Cycle tag",
            Some("t"),
            false,
            move || {
                this.request(|s| s.cycle_tag(id));
            },
        ));
        // Completing, moving or deleting the current task changes Now, which
        // a shared queue only offers while it can send such a change; the
        // tag and the title are queue edits, saved whatever the connection.
        let changes_now = |item: &gtk::Button| {
            if bucket == Bucket::Now {
                self.menu_focus_control(item);
            }
        };
        let this = self.clone();
        let done = menu_item(&popover, "Done", Some("d"), false, move || {
            this.complete(id);
        });
        changes_now(&done);
        items.append(&done);

        items.append(&menu_separator());
        // Moving to Now is "Make current", which leads the menu already.
        for b in ORDER
            .into_iter()
            .filter(|&b| b != bucket && b != Bucket::Now)
        {
            let this = self.clone();
            let move_to = menu_item(
                &popover,
                &format!("Move to {}", b.label()),
                None,
                false,
                move || {
                    this.request(|s| s.move_to(id, b, None));
                },
            );
            changes_now(&move_to);
            items.append(&move_to);
        }

        items.append(&menu_separator());
        let this = self.clone();
        items.append(&menu_item(
            &popover,
            "Rename…",
            Some("r"),
            false,
            move || {
                this.begin_rename(id);
            },
        ));
        let this = self.clone();
        let delete = menu_item(&popover, "Delete", None, true, move || {
            this.request(|s| s.remove(id));
        });
        changes_now(&delete);
        items.append(&delete);

        popover.set_child(Some(&items));
        popover
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which list a row is in decides how it is dressed, and two of the
    /// board's four quadrants look nothing like each other. Nothing else
    /// checks the mapping, so a swap here would silently reshape the page.
    #[test]
    fn row_style_dresses_each_bucket_for_the_page_it_is_on() {
        let of = RowStyle::of;
        // The queue is one card of one-line rows, whatever the bucket — except
        // the Later shelf, which is dim and offers a way back out.
        for bucket in [Bucket::Next, Bucket::Side] {
            assert_eq!(of(Page::Queue, bucket), RowStyle::Queue);
        }
        assert_eq!(of(Page::Queue, Bucket::Later), RowStyle::Later);
        // The board dresses every listed quadrant differently.
        assert_eq!(of(Page::Board, Bucket::Side), RowStyle::SideCard);
        assert_eq!(of(Page::Board, Bucket::Next), RowStyle::BoardRow);
        assert_eq!(of(Page::Board, Bucket::Later), RowStyle::BoardLater);

        for (style, lines, buttons, gap, class) in [
            (RowStyle::Queue, None, true, 8, "queue-rows"),
            (RowStyle::Later, None, true, 8, "later-rows"),
            (RowStyle::SideCard, Some(2), false, 10, "side-cards"),
            (RowStyle::BoardRow, Some(3), false, 8, "board-rows"),
            (RowStyle::BoardLater, None, false, 8, "board-later-rows"),
        ] {
            assert_eq!(style.wrap_lines(), lines, "{style:?} title lines");
            assert_eq!(style.inline_buttons(), buttons, "{style:?} inline buttons");
            assert_eq!(style.gap(), gap, "{style:?} gap");
            assert_eq!(style.css(), class, "{style:?} class");
            // Every style's class is its own, or the stylesheet crosses wires.
            assert_eq!(
                [
                    RowStyle::Queue,
                    RowStyle::Later,
                    RowStyle::SideCard,
                    RowStyle::BoardRow,
                    RowStyle::BoardLater,
                ]
                .into_iter()
                .filter(|other| other.css() == class)
                .count(),
                1,
                "{class} is shared"
            );
        }
    }
}
