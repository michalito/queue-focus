//! The Queue and Board pages: the same tasks laid out twice, rebuilt from the
//! store on every change (task counts are small; rebuilding is simpler and
//! always correct).
//!
//! The queue page is three fixed bands: the current task's banner, a scrolling
//! card holding Side and Next, and a Later shelf pinned to the bottom. The
//! board is four quadrants. Now holds the one current task, which lives in
//! each page's hero, so it is never a list.
//!
//! What a rebuild draws is built by `hero`, `rows` and `rename`, which alone
//! with this module see what it drew.
mod hero;
mod rename;
mod rows;

use super::dnd::Highlight;
use super::placement::{Focus, Placement};
use super::widgets::{clickable, placeholder_label, row_id, section_header};
use super::{Page, Ui};
use adw::prelude::*;
use gtk::glib;
use qf_core::{long_elapsed, Bucket, Tag};
pub(super) use rename::Rename;
pub(super) use rows::RowStyle;
use std::collections::HashMap;
use std::rc::Rc;

/// The widgets both pages keep for their whole life, which every rebuild
/// fills again.
pub(super) struct TaskPages {
    pub(super) queue: TaskPage,
    pub(super) board: TaskPage,
    /// The queue's Later shelf, collapsed until it is opened.
    pub(super) later: LaterShelf,
}

/// One page's share of them.
pub(super) struct TaskPage {
    /// The current task's panel.
    pub(super) hero: gtk::Box,
    /// One list per bucket the page lists.
    pub(super) lists: Vec<BucketList>,
    /// One header per bucket on the page.
    pub(super) sections: Vec<Section>,
}

/// One ListBox showing one bucket.
pub(super) struct BucketList {
    pub(super) bucket: Bucket,
    pub(super) style: RowStyle,
    pub(super) list: gtk::ListBox,
}

/// A bucket's header: the count beside it, and the "empty" line shown while
/// the bucket is empty. The board's Now header has no such line — the hero
/// carries its own empty state.
pub(super) struct Section {
    pub(super) bucket: Bucket,
    pub(super) count: gtk::Label,
    pub(super) placeholder: Option<gtk::Label>,
}

pub(super) struct LaterShelf {
    pub(super) revealer: gtk::Revealer,
    caret: gtk::Image,
}

/// What one rebuild drew that later code has to find again. The next rebuild
/// replaces it whole, so nothing in it outlives the rows it came with.
#[derive(Default)]
pub(super) struct Rendered {
    /// The tasks as they were placed.
    placement: Placement,
    /// Every label showing the current task's elapsed time.
    timers: Vec<gtk::Label>,
    /// The controls that change Now or its timer, which a shared queue only
    /// offers while it can send such a change. Held weakly: each goes with
    /// its row, or with its menu when that closes.
    focus_controls: Vec<glib::WeakRef<gtk::Widget>>,
    /// The entry standing in for the title being renamed.
    rename_entry: Option<gtk::Entry>,
}

impl TaskPages {
    pub(super) fn page(&self, page: Page) -> Option<&TaskPage> {
        match page {
            Page::Queue => Some(&self.queue),
            Page::Board => Some(&self.board),
            Page::Settings => None,
        }
    }

    fn pages(&self) -> [(Page, &TaskPage); 2] {
        [(Page::Queue, &self.queue), (Page::Board, &self.board)]
    }
}

impl TaskPage {
    fn new(hero: gtk::Box) -> TaskPage {
        TaskPage {
            hero,
            lists: Vec::new(),
            sections: Vec::new(),
        }
    }
}

impl Ui {
    // ---- building the pages -------------------------------------------

    /// Both pages, and what a rebuild needs to fill them.
    pub(super) fn build_task_pages(self: &Rc<Self>) -> (gtk::Widget, gtk::Widget, TaskPages) {
        let (queue_page, queue, later) = self.build_queue_page();
        let (board_page, board) = self.build_board_page();
        (
            queue_page,
            board_page,
            TaskPages {
                queue,
                board,
                later,
            },
        )
    }

    /// Queue page: the current task, then one card of Side + Next, then Later.
    fn build_queue_page(self: &Rc<Self>) -> (gtk::Widget, TaskPage, LaterShelf) {
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        let mut parts = TaskPage::new(self.make_hero(Page::Queue, &["current-banner"]));
        page.append(&parts.hero);

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Start)
            .css_classes(["queue-card"])
            .build();
        self.add_queue_section(&mut parts, &card, Bucket::Side, false);
        self.add_queue_section(&mut parts, &card, Bucket::Next, true);

        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["queue-column"])
            .build();
        column.append(&card);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column)
            .vexpand(true)
            .build();
        follow_scrolling(&scroll);
        page.append(&scroll);

        let (shelf, later) = self.build_later_shelf(&mut parts);
        page.append(&shelf);
        (page.upcast(), parts, later)
    }

    fn add_queue_section(
        self: &Rc<Self>,
        parts: &mut TaskPage,
        card: &gtk::Box,
        bucket: Bucket,
        divided: bool,
    ) {
        let (head_box, count) = section_header(bucket, divided);
        let placeholder = placeholder_label();
        let list = self.make_list(parts, Page::Queue, bucket);

        self.header_drop(&head_box, bucket, &list);
        self.empty_drop(&placeholder, bucket);
        card.append(&head_box);
        card.append(&placeholder);
        card.append(&list);
        parts.sections.push(Section {
            bucket,
            count,
            placeholder: Some(placeholder),
        });
    }

    /// Later hangs below the scroll area so it never pushes the queue around.
    fn build_later_shelf(self: &Rc<Self>, parts: &mut TaskPage) -> (gtk::Widget, LaterShelf) {
        let shelf = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["later-footer"])
            .build();

        let label = gtk::Label::builder()
            .label(Bucket::Later.label())
            .css_classes(["bucket-header"])
            .build();
        let count = gtk::Label::builder()
            .css_classes(["section-count"])
            .hexpand(true)
            .xalign(0.0)
            .build();
        let caret = gtk::Image::from_icon_name("pan-end-symbolic");
        caret.add_css_class("later-caret");
        let head_box = gtk::Box::builder().spacing(8).build();
        head_box.append(&label);
        head_box.append(&count);
        head_box.append(&caret);
        let toggle = gtk::Button::builder()
            .child(&head_box)
            .css_classes(["flat", "later-toggle"])
            .build();
        clickable(&toggle);
        let this = self.clone();
        toggle.connect_clicked(move |_| this.toggle_later());
        shelf.append(&toggle);

        let placeholder = placeholder_label();
        let list = self.make_list(parts, Page::Queue, Bucket::Later);
        self.header_drop(&toggle, Bucket::Later, &list);
        self.empty_drop(&placeholder, Bucket::Later);
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["later-list"])
            .build();
        body.append(&placeholder);
        body.append(&list);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(180)
            .child(&body)
            .build();
        follow_scrolling(&scroll);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(150)
            .child(&scroll)
            .build();
        shelf.append(&revealer);

        parts.sections.push(Section {
            bucket: Bucket::Later,
            count,
            placeholder: Some(placeholder),
        });
        (shelf.upcast(), LaterShelf { revealer, caret })
    }

    /// Board page: four quadrants. Now and Next take the wide left half, Side
    /// and Later the narrow right one, and the bottom row grows.
    fn build_board_page(self: &Rc<Self>) -> (gtk::Widget, TaskPage) {
        let grid = gtk::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(14)
            .row_spacing(6)
            .css_classes(["board"])
            .build();
        let mut parts = TaskPage::new(self.make_hero(Page::Board, &["now-hero"]));
        // GTK has no proportional columns, so the design's 1.5fr : 1fr is five
        // equal ones, spanned three and two.
        for (bucket, x, width, y) in [
            (Bucket::Now, 0, 3, 0),
            (Bucket::Side, 3, 2, 0),
            (Bucket::Next, 0, 3, 1),
            (Bucket::Later, 3, 2, 1),
        ] {
            let quadrant = self.build_board_quadrant(&mut parts, bucket);
            // The top row is as tall as it needs to be; the bottom takes what
            // is left, so Next and Later are the two that scroll.
            quadrant.set_vexpand(y == 1);
            grid.attach(&quadrant, x, y, width, 1);
        }
        (grid.upcast(), parts)
    }

    /// One quadrant: the bucket's header over a body shaped to suit it.
    fn build_board_quadrant(self: &Rc<Self>, parts: &mut TaskPage, bucket: Bucket) -> gtk::Box {
        let (head_box, count) = section_header(bucket, false);
        let quadrant = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["board-column"])
            .build();
        head_box.add_css_class(bucket.as_str());
        quadrant.append(&head_box);

        if bucket == Bucket::Now {
            // Now holds one task and the hero shows it, so this quadrant has
            // no list, and no "empty" line of its own either.
            parts.hero.set_vexpand(true);
            quadrant.append(&parts.hero);
            // The heading is part of the panel: dropping on it takes over as
            // the current task too, and rings the hero to say so.
            self.current_drop(&head_box, Highlight::Hero(parts.hero.downgrade()));
            parts.sections.push(Section {
                bucket,
                count,
                placeholder: None,
            });
            return quadrant;
        }

        let placeholder = placeholder_label();
        placeholder.add_css_class(&format!("{}-empty", bucket.as_str()));
        if bucket == Bucket::Side {
            // Side's is a box of its own rather than a line of text.
            placeholder.set_xalign(0.5);
            placeholder.set_valign(gtk::Align::Center);
        }
        let list = self.make_list(parts, Page::Board, bucket);

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            // Fill the viewport rather than only the rows, so the space under
            // the last one still belongs to the bucket.
            .vexpand(true)
            .build();
        body.append(&placeholder);
        body.append(&list);
        self.header_drop(&head_box, bucket, &list);
        self.empty_drop(&placeholder, bucket);
        // A sibling target covers spare space without seeing motion events
        // that bubble from the list or placeholder and replacing their marks.
        let drop_space = gtk::Box::builder()
            .vexpand(true)
            .css_classes(["board-drop-space"])
            .build();
        body.append(&drop_space);
        self.append_drop(&drop_space, bucket, Highlight::End(list.downgrade()));

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .build();
        follow_scrolling(&scroll);
        match bucket {
            // Side sits in the top row: it takes the room it needs, between a
            // card's worth and a screenful.
            Bucket::Side => {
                scroll.set_propagate_natural_height(true);
                scroll.set_min_content_height(72);
                scroll.set_max_content_height(196);
            }
            // Next is a card of its own; Later is a bare column.
            Bucket::Next => {
                scroll.add_css_class("board-card");
                scroll.set_vexpand(true);
            }
            _ => scroll.set_vexpand(true),
        }
        quadrant.append(&scroll);
        parts.sections.push(Section {
            bucket,
            count,
            placeholder: Some(placeholder),
        });
        quadrant
    }

    fn make_list(
        self: &Rc<Self>,
        parts: &mut TaskPage,
        page: Page,
        bucket: Bucket,
    ) -> gtk::ListBox {
        let style = RowStyle::of(page, bucket);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(false) // double-click / Enter = make current
            .valign(gtk::Align::Start)
            .css_classes(["bucket-list", style.css()])
            .build();

        let this = self.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(id) = row_id(row) {
                this.request(|s| s.promote(id));
            }
        });
        self.list_drop(&list, bucket);

        parts.lists.push(BucketList {
            bucket,
            style,
            list: list.clone(),
        });
        list
    }

    // ---- rebuilding ---------------------------------------------------

    pub(super) fn rebuild(self: &Rc<Self>) {
        let Some(main) = self.main.get() else {
            return;
        };
        if self.rebuilding.get() {
            // A change landed mid-rebuild; catch up once this one unwinds.
            self.dirty.set(true);
            return;
        }
        self.rebuilding.set(true);
        self.dirty.set(false);

        let focused = self
            .focused_row()
            .and_then(|r| row_id(&r))
            .and_then(|id| Focus::capture(&self.visible_ids(), id));

        // A copy, so no borrow of the engine is held while GTK builds and
        // tears down rows, sending signals whose handlers may make requests.
        let store = self.service.store().clone();
        self.drop_stale_rename(&store);
        // A rebuild can come in the middle of a drag, from another client.
        super::dnd::forget_hover();

        let placement = Placement::new(&store);
        let mut rendered = Rendered::default();
        let current = store.current();
        for (page, parts) in main.tasks.pages() {
            self.build_hero(page, &parts.hero, current, &mut rendered);
            for bl in &parts.lists {
                bl.list.remove_all();
                for id in placement.rows(bl.bucket) {
                    let task = store.get(*id).expect("placement comes from this store");
                    let row = self.build_row(task, page, bl.style, &mut rendered);
                    bl.list.append(&row);
                }
            }
            for section in &parts.sections {
                let n = placement.rows(section.bucket).len();
                section.count.set_label(&n.to_string());
                if let Some(placeholder) = &section.placeholder {
                    placeholder.set_visible(n == 0);
                }
            }
        }
        rendered.placement = placement;
        let rename_entry = rendered.rename_entry.clone();
        // The last drawing is let go of outside the borrow: dropping it may
        // finalize widgets, and their handlers may read what replaced it.
        let drawn = self.rendered.replace(rendered);
        drop(drawn);

        // Window tint follows the current task's tag.
        for tag in [Tag::Work, Tag::Personal] {
            main.window
                .remove_css_class(&format!("tag-{}", tag.as_str()));
        }
        if let Some(tag) = current.and_then(|t| t.tag) {
            main.window.add_css_class(&format!("tag-{}", tag.as_str()));
        }
        // The clocks are new, and the reminder may hold for an empty Now.
        self.tick();
        self.rebuilding.set(false);
        if self.dirty.replace(false) {
            let this = self.clone();
            glib::idle_add_local_once(move || this.rebuild());
            return;
        }

        if let Some(entry) = rename_entry {
            self.focus_rename_entry(entry);
            return;
        }
        // Keep keyboard focus on the same task, or the same position.
        if let Some(id) = focused.and_then(|focus| focus.restore(&self.visible_ids())) {
            if let Some(row) = self.row_for(id) {
                row.grab_focus();
            }
        }
    }

    /// Register a control that changes Now or its timer: as available as the
    /// sync status says it is, now and after every change to it.
    fn focus_control(&self, rendered: &mut Rendered, widget: &impl IsA<gtk::Widget>) {
        widget.set_sensitive(self.focus_available());
        rendered
            .focus_controls
            .push(widget.upcast_ref::<gtk::Widget>().downgrade());
    }

    /// As `focus_control`, for one built after the rows: a menu's item,
    /// built as the menu opens, which may stay open while the status changes.
    fn menu_focus_control(&self, widget: &impl IsA<gtk::Widget>) {
        widget.set_sensitive(self.focus_available());
        let mut rendered = self.rendered.borrow_mut();
        rendered.focus_controls.retain(|w| w.upgrade().is_some());
        rendered
            .focus_controls
            .push(widget.upcast_ref::<gtk::Widget>().downgrade());
    }

    /// Offer the controls that change Now or its timer, or hold them back.
    /// They are collected first, so nothing is borrowed while GTK runs
    /// their handlers.
    pub(super) fn set_focus_controls_enabled(&self, enabled: bool) {
        let controls: Vec<gtk::Widget> = {
            let mut rendered = self.rendered.borrow_mut();
            rendered.focus_controls.retain(|w| w.upgrade().is_some());
            rendered
                .focus_controls
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .collect()
        };
        for control in controls {
            control.set_sensitive(enabled);
        }
    }

    /// How many such controls are registered, gone or not.
    #[cfg(test)]
    pub(super) fn focus_control_count(&self) -> usize {
        self.rendered.borrow().focus_controls.len()
    }

    /// Move every clock showing the current task's elapsed time on.
    pub(super) fn tick_timers(&self) {
        let timers = self.rendered.borrow().timers.clone();
        if timers.is_empty() {
            return;
        }
        let elapsed = self
            .service
            .store()
            .current()
            .and_then(|t| t.elapsed_secs(qf_core::unix_now()))
            .map(long_elapsed)
            .unwrap_or_default();
        for label in timers {
            label.set_label(&elapsed);
        }
    }

    // ---- the Later shelf ----------------------------------------------

    pub(super) fn toggle_later(self: &Rc<Self>) {
        self.set_later_open(!self.later_open());
        self.focus_first_row();
    }

    pub(super) fn set_later_open(&self, open: bool) {
        let Some(main) = self.main.get() else {
            return;
        };
        let later = &main.tasks.later;
        if later.revealer.reveals_child() != open {
            super::dnd::forget_hover();
        }
        later.revealer.set_reveal_child(open);
        later.caret.set_icon_name(Some(if open {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        }));
    }

    fn later_open(&self) -> bool {
        self.main
            .get()
            .is_some_and(|m| m.tasks.later.revealer.reveals_child())
    }

    // ---- the keyboard's way around ------------------------------------

    /// The task the keyboard is on: the nearest ancestor carrying a task id.
    /// That is a row in a list, or the hero — which is not a row at all.
    pub(super) fn focused_row(&self) -> Option<gtk::Widget> {
        let main = self.main.get()?;
        let mut widget = GtkWindowExt::focus(&main.window);
        while let Some(w) = widget {
            if row_id(&w).is_some() {
                return Some(w);
            }
            widget = w.parent();
        }
        None
    }

    pub(super) fn current_id(&self) -> Option<u64> {
        self.service.store().current().map(|t| t.id)
    }

    /// Tasks the user can see on the visible page, in visual order. The hero
    /// leads: it is the current task's "row".
    fn visible_ids(&self) -> Vec<u64> {
        self.rendered
            .borrow()
            .placement
            .visible(self.current_page(), self.later_open())
    }

    pub(super) fn visible_rows(&self) -> Vec<gtk::Widget> {
        let Some(parts) = self
            .main
            .get()
            .and_then(|m| m.tasks.page(self.current_page()))
        else {
            return Vec::new();
        };
        let mut widgets = HashMap::new();
        if let Some(id) = row_id(&parts.hero) {
            widgets.insert(id, parts.hero.clone().upcast());
        }
        for bl in &parts.lists {
            let mut child = bl.list.first_child();
            while let Some(row) = child {
                if let Some(id) = row_id(&row) {
                    widgets.insert(id, row.clone());
                }
                child = row.next_sibling();
            }
        }
        self.visible_ids()
            .iter()
            .filter_map(|id| widgets.remove(id))
            .collect()
    }

    pub(super) fn row_for(&self, id: u64) -> Option<gtk::Widget> {
        self.visible_rows()
            .into_iter()
            .find(|r| row_id(r) == Some(id))
    }

    pub(super) fn focus_first_row(&self) {
        if let Some(r) = self.visible_rows().first() {
            r.grab_focus();
        }
    }

    pub(super) fn focus_relative(&self, delta: i32) {
        let rows = self.visible_rows();
        if rows.is_empty() {
            return;
        }
        let cur = self
            .focused_row()
            .and_then(|r| rows.iter().position(|x| *x == r));
        let next = match cur {
            Some(i) => (i as i32 + delta).clamp(0, rows.len() as i32 - 1) as usize,
            None => 0,
        };
        rows[next].grab_focus();
    }
}

/// A view of lists scrolled under a drag withdraws what the drag was promised
/// once its line scrolls out of sight.
fn follow_scrolling(scroll: &gtk::ScrolledWindow) {
    scroll
        .vadjustment()
        .connect_value_changed(|_| super::dnd::scrolled());
}
