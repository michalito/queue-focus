//! Dragging tasks between buckets. GTK draws no feedback of its own, so where
//! a task would land is spelt out here: a line before a row or after the last
//! one, a ring around a target that takes the task whole, and a fade on the
//! row it came from.
use super::placement::Destination;
use super::widgets::row_id;
use super::Ui;
use adw::prelude::*;
use gtk::{gdk, glib};
use qf_core::Bucket;
use std::cell::RefCell;
use std::rc::Rc;

impl Ui {
    /// Dropping on a bucket's header appends to it — this is the only way into
    /// a collapsed or empty bucket. The line shows after the last row it holds.
    pub(super) fn header_drop(
        self: &Rc<Self>,
        header: &impl IsA<gtk::Widget>,
        bucket: Bucket,
        list: &gtk::ListBox,
    ) {
        self.append_drop(header, bucket, Highlight::End(list.downgrade()));
    }

    /// A list is zero-height while empty, so its placeholder has to accept the
    /// drop that would otherwise have landed on the list.
    pub(super) fn empty_drop(self: &Rc<Self>, placeholder: &impl IsA<gtk::Widget>, bucket: Bucket) {
        self.append_drop(placeholder, bucket, Highlight::Ring);
    }

    pub(super) fn append_drop(
        self: &Rc<Self>,
        widget: &impl IsA<gtk::Widget>,
        bucket: Bucket,
        highlight: Highlight,
    ) {
        let (this, takes) = (self.clone(), self.takes_drop(false));
        widget.add_controller(drop_target(highlight, takes, move |id, _, _| {
            this.request(|s| Destination::Append(bucket).apply(s, id))
                .accepted()
        }));
    }

    /// Drop on a list → wherever the insertion line was promising.
    pub(super) fn list_drop(self: &Rc<Self>, list: &gtk::ListBox, bucket: Bucket) {
        let (this, takes) = (self.clone(), self.takes_drop(false));
        list.add_controller(drop_target(
            Highlight::Before,
            takes,
            move |id, target, y| {
                let Some(list) = target.downcast_ref::<gtk::ListBox>() else {
                    return false;
                };
                // Rows a rebuild has just put here have no place yet, so no
                // row is under the pointer, and that is not the end of the
                // list. Refused: GTK hands the drag back, to be dropped again.
                if !laid_out(list) {
                    return false;
                }
                let before = anchor_at(list, y).and_then(|r| row_id(&r));
                this.request(|s| Destination::List { bucket, before }.apply(s, id))
                    .accepted()
            },
        ));
    }

    /// Dropping on the current task's panel, or on what stands for it, makes
    /// the task current: it takes over, and the one shown steps back to the
    /// front of Next.
    pub(super) fn current_drop(
        self: &Rc<Self>,
        widget: &impl IsA<gtk::Widget>,
        highlight: Highlight,
    ) {
        let (this, takes) = (self.clone(), self.takes_drop(true));
        widget.add_controller(drop_target(highlight, takes, move |id, _, _| {
            this.request(|s| Destination::Current.apply(s, id))
                .accepted()
        }));
    }

    /// Whether a target takes a drop of the task dragged, known or not. A
    /// drop that changes Now — onto the current task's panel, or the current
    /// task dragged out of it — is offered only while a shared queue can
    /// send such a change, like every other control that changes Now.
    fn takes_drop(self: &Rc<Self>, into_now: bool) -> impl Fn(Option<u64>) -> bool + 'static {
        let this = self.clone();
        move |dragged| {
            this.focus_available()
                || !into_now && dragged.is_some_and(|id| Some(id) != this.current_id())
        }
    }
}

/// Read the task at pickup time: a hero survives rebuilds and may now show a
/// different task, or be empty. Asking the controller avoids a widget cycle.
pub(super) fn task_drag_source() -> gtk::DragSource {
    let drag = gtk::DragSource::builder()
        .actions(gdk::DragAction::MOVE)
        .build();
    drag.connect_prepare(|source, _, _| {
        let id = row_id(&source.widget()?)?;
        Some(gdk::ContentProvider::for_value(&id.to_value()))
    });
    drag.connect_drag_begin(|source, _| {
        if let Some(widget) = source.widget() {
            source.set_icon(Some(&pick_up(&widget)), 0, 0);
        }
    });
    drag.connect_drag_end(|source, _, _| match source.widget() {
        Some(widget) => put_down(&widget),
        // A rebuild may have taken the row away mid-drag; what the drag left
        // behind still goes.
        None => end_drag(),
    });
    drag
}

/// Pick a row up: the icon the drag carries away, and the fade left on the row
/// it came from so the copy under the pointer is plainly the one being moved.
/// The order is the point — a live paintable would take the fade with it and
/// dim the card under the pointer too — so both happen here, together.
pub(super) fn pick_up(widget: &gtk::Widget) -> gdk::Paintable {
    match still_picture(widget) {
        Some(picture) => {
            widget.add_css_class("dragging");
            picture.upcast()
        }
        // Nothing drawn yet to picture, so nothing to spoil by fading either.
        None => gtk::WidgetPaintable::new(Some(widget)).upcast(),
    }
}

/// Put a row back down, however the drag ended. A drop and a pointer leaving
/// clear the mark themselves, but a drag cancelled in place — Escape — emits
/// neither, and a line left pointing nowhere would outlive the drag.
pub(super) fn put_down(widget: &gtk::Widget) {
    widget.remove_css_class("dragging");
    end_drag();
}

/// Whatever ended the drag, nothing it was pointing at is promised any more.
fn end_drag() {
    set_hover(None);
    unmark();
}

/// A still picture of a widget, for a drag icon that has to keep looking like
/// the row did when it was picked up. None before the widget has been drawn.
pub(super) fn still_picture(widget: &gtk::Widget) -> Option<gdk::Texture> {
    let renderer = widget.native()?.renderer()?;
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(widget)).snapshot(
        &snapshot,
        widget.width() as f64,
        widget.height() as f64,
    );
    Some(renderer.render_texture(&snapshot.to_node()?, None))
}

/// What a drop target draws while a drag is over it.
pub(super) enum Highlight {
    /// Ring the target itself: the hero, or an empty bucket's placeholder.
    Ring,
    /// The target is a list: mark the row the task would land in front of.
    Before,
    /// The line after the bucket's last row — for the targets that append: a
    /// header, or the space under the rows.
    End(glib::WeakRef<gtk::ListBox>),
    /// The Now heading: the task would take the hero's place, so ring that.
    Hero(glib::WeakRef<gtk::Box>),
}

thread_local! {
    /// Where the drag is pointing right now. One drag means one mark, and
    /// clearing it has to reach whatever was marked last — which is not always
    /// something the target under the pointer can see. A bucket's header and
    /// the space under its rows both draw on the list, and the Now heading
    /// draws on the hero, so the mark can be on a widget other than the target.
    static MARKED: RefCell<Vec<(gtk::Widget, &'static str)>> = const { RefCell::new(Vec::new()) };
}

fn mark(widget: &impl IsA<gtk::Widget>, class: &'static str) {
    widget.add_css_class(class);
    MARKED.with(|marked| marked.borrow_mut().push((widget.clone().upcast(), class)));
}

/// Take the mark away, wherever it is. A rebuild does this too: it can come
/// in the middle of a drag, from another client, and the marked row with it.
pub(super) fn unmark() {
    let marked = MARKED.with(|marked| std::mem::take(&mut *marked.borrow_mut()));
    for (widget, class) in marked {
        widget.remove_css_class(class);
    }
}

impl Highlight {
    /// Whether where this mark goes depends on how the rows are laid out: a
    /// line before a row, or after the last.
    fn follows_layout(&self) -> bool {
        matches!(self, Highlight::Before | Highlight::End(_))
    }

    /// The list this highlight draws in, if it draws in one. `Before` never
    /// holds its list: the list owns the controller that owns this, and holding
    /// it back would be a cycle nothing could break.
    fn list(&self, target: &gtk::Widget) -> Option<gtk::ListBox> {
        match self {
            Highlight::Ring | Highlight::Hero(_) => None,
            Highlight::Before => target.downcast_ref::<gtk::ListBox>().cloned(),
            // A line drawn on an empty list, zero pixels tall, or on one the
            // collapsed Later shelf hides, would not show: the target rings
            // instead.
            Highlight::End(list) => list
                .upgrade()
                .filter(|l| l.first_child().is_some() && l.is_drawable()),
        }
    }

    pub(super) fn show(&self, target: &gtk::Widget, y: f64, dragged: Option<u64>) {
        unmark();
        if let Highlight::Hero(hero) = self {
            if let Some(hero) = hero.upgrade() {
                mark(&hero, "drop-into");
            }
            return;
        }
        let Some(list) = self.list(target) else {
            mark(target, "drop-into");
            return;
        };
        if matches!(self, Highlight::Before) {
            // Rows not yet laid out have no place to draw a line by.
            if !laid_out(&list) {
                return;
            }
            if let Some(row) = anchor_at(&list, y) {
                // Over the row it came from there is nothing to promise: the
                // drop is a no-op, so it gets the fade and no line.
                if row_id(&row) != dragged {
                    mark(&row, "drop-before");
                }
                return;
            }
        }
        // Anywhere else on a bucket: the task lands at the end.
        mark(&list, "drop-end");
    }
}

/// Whether every row in `list` has its place: one a rebuild has just put
/// there has none until GTK lays the list out.
fn laid_out(list: &gtk::ListBox) -> bool {
    list.first_child().is_none_or(|row| row.height() > 0)
}

/// The row a drop at `y` would land in front of: the one under the pointer
/// while the pointer is in its top half, the one after it below that, and none
/// at all past the last row's middle — which means the end of the list.
fn anchor_at(list: &gtk::ListBox, y: f64) -> Option<gtk::ListBoxRow> {
    let row = list.row_at_y(y as i32)?;
    let Some(bounds) = row.compute_bounds(list) else {
        return Some(row);
    };
    if y < f64::from(bounds.y() + bounds.height() / 2.0) {
        return Some(row);
    }
    row.next_sibling().and_downcast::<gtk::ListBoxRow>()
}

/// How a target answers a drag over it at a height: by marking where the task
/// would land and offering a move, or by marking nothing and offering none.
type Answer = Rc<dyn Fn(&gtk::DropTarget, f64, Layout) -> gdk::DragAction>;

/// Whether the layout under the pointer is the one it last saw.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// The pointer moved, or nothing has been laid out again since it did.
    AsSeen,
    /// The rows have been rebuilt, or the Later shelf opened or closed, since:
    /// what is under the pointer now is not known until it moves.
    Changed,
}

/// The target a drag is over, where, how it answers, and the layout it was
/// over then.
struct Hover {
    target: glib::WeakRef<gtk::DropTarget>,
    y: f64,
    answer: Answer,
    layout: u64,
}

thread_local! {
    /// The target the drag is over. Its answer can change while the pointer
    /// is held still — sync going stale, or coming back — and GTK asks again
    /// only when the pointer moves, so a change of status asks for it.
    static HOVER: RefCell<Option<Hover>> = const { RefCell::new(None) };
    /// How many times the windows have been laid out afresh.
    static LAYOUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The rows have been rebuilt, or the Later shelf opened or closed: what a
/// pointer held still is over may have moved.
pub(super) fn laid_out_again() {
    LAYOUT.with(|l| l.set(l.get().wrapping_add(1)));
    unmark();
}

fn layout() -> u64 {
    LAYOUT.with(std::cell::Cell::get)
}

fn set_hover(hover: Option<Hover>) {
    HOVER.with(|h| *h.borrow_mut() = hover);
}

/// Forget the hover if it is over `target`, and answer whether the mark is
/// `target`'s to take away. A target's leave must not undo another's: the
/// pointer can be over a new one, and its mark drawn, by then.
fn leave_hover(target: &gtk::DropTarget) -> bool {
    HOVER.with(|h| {
        let mut hover = h.borrow_mut();
        let owner = match hover.as_ref() {
            None => true,
            Some(h) => h.target.upgrade().as_ref() == Some(target),
        };
        if owner {
            *hover = None;
        }
        owner
    })
}

/// Ask the target a drag is over to answer again with the pointer held still,
/// and tell the drag, so the pointer's look follows either way. With nothing
/// laid out again since the pointer moved, that is as if it had moved where
/// it is, and every mark comes back. Otherwise only the marks that do not
/// hang on the layout do: a line waits for the pointer to move over what is
/// there now.
pub(super) fn recheck_hover() {
    let hover = HOVER.with(|h| {
        h.borrow()
            .as_ref()
            .map(|h| (h.target.upgrade(), h.y, h.answer.clone(), h.layout))
    });
    let Some((target, y, answer, seen)) = hover else {
        return;
    };
    let Some(target) = target else {
        set_hover(None);
        return;
    };
    let layout = if seen == layout() {
        Layout::AsSeen
    } else {
        Layout::Changed
    };
    let action = answer(&target, y, layout);
    if let Some(drop) = target.current_drop() {
        drop.status(action, action);
    }
}

/// A drop target accepting a dragged task id. `takes(id)` says whether a
/// drop would be taken now, the id unknown until the drag has carried it in;
/// `f(id, target_widget, y)` makes the drop and answers whether it was taken.
fn drop_target(
    highlight: Highlight,
    takes: impl Fn(Option<u64>) -> bool + 'static,
    f: impl Fn(u64, gtk::Widget, f64) -> bool + 'static,
) -> gtk::DropTarget {
    let target = gtk::DropTarget::new(u64::static_type(), gdk::DragAction::MOVE);
    // Read the id while the pointer is still moving, so the feedback can tell
    // which row the drag came from, and whether it can land here at all.
    target.set_preload(true);
    let takes = Rc::new(takes);
    let answer: Answer = {
        let takes = takes.clone();
        Rc::new(move |t: &gtk::DropTarget, y: f64, layout: Layout| {
            let dragged = t.value().and_then(|v| v.get::<u64>().ok());
            if !takes(dragged) {
                // Nothing to promise: no mark, and a pointer that says so.
                unmark();
                return gdk::DragAction::empty();
            }
            if layout == Layout::AsSeen || !highlight.follows_layout() {
                if let Some(w) = t.widget() {
                    highlight.show(&w, y, dragged);
                }
            }
            gdk::DragAction::MOVE
        })
    };
    // The pointer coming in and moving over: GTK would offer a move on
    // entering whatever the target takes, so both ask.
    let over = move |t: &gtk::DropTarget, y: f64| {
        set_hover(Some(Hover {
            target: t.downgrade(),
            y,
            answer: answer.clone(),
            layout: layout(),
        }));
        answer(t, y, Layout::AsSeen)
    };
    let over = Rc::new(over);
    let entering = over.clone();
    target.connect_enter(move |t, _x, y| entering(t, y));
    target.connect_motion(move |t, _x, y| over(t, y));
    target.connect_leave(|t| {
        if leave_hover(t) {
            unmark();
        }
    });
    target.connect_drop(
        move |t, value, _x, y| match (value.get::<u64>(), t.widget()) {
            (Ok(id), Some(w)) => {
                // A drop emits no leave of its own.
                leave_hover(t);
                unmark();
                takes(Some(id)) && f(id, w, y)
            }
            _ => false,
        },
    );
    target
}
