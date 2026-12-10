//! Dragging tasks between buckets. GTK draws no feedback of its own, so where
//! a task would land is spelt out here: a line before a row or after the last
//! one, a ring around a target that takes the task whole, and a fade on the
//! row it came from.
//!
//! The mark is the promise. Drawing it records where a drop would land, by
//! task and bucket rather than by place on the screen, and letting go makes
//! that move and no other: with nothing marked the pointer offers no move,
//! and a drop is refused. The layout can shift under a pointer held still —
//! the sync line wrapping, the window resized — and a line moves with its row,
//! so the drop still lands where the line shows. A promise holds only while
//! its line is in sight: one carried out of view — scrolled away, or cut off
//! as the view shrinks or the rows reflow — is withdrawn once the window has
//! been laid out again, and none is made for a line that would be drawn
//! there. What rebuilds the rows, opens the Later shelf or changes the page
//! forgets the promise, and the pointer has to move before it makes another.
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
        let target = self.drop_target(highlight, false, move |_| Destination::Append(bucket));
        widget.add_controller(target);
    }

    /// Drop on a list → wherever the insertion line was promising.
    pub(super) fn list_drop(self: &Rc<Self>, list: &gtk::ListBox, bucket: Bucket) {
        let target = self.drop_target(Highlight::Before, false, move |mark| Destination::List {
            bucket,
            before: match mark {
                Mark::Before(id) => Some(id),
                Mark::End | Mark::Into => None,
            },
        });
        list.add_controller(target);
    }

    /// Dropping on the current task's panel, or on what stands for it, makes
    /// the task current: it takes over, and the one shown steps back to the
    /// front of Next.
    pub(super) fn current_drop(
        self: &Rc<Self>,
        widget: &impl IsA<gtk::Widget>,
        highlight: Highlight,
    ) {
        let target = self.drop_target(highlight, true, |_| Destination::Current);
        widget.add_controller(target);
    }

    /// Whether a target takes a drop of the task dragged, known or not. A
    /// drop that changes Now — onto the current task's panel, or the current
    /// task dragged out of it — is offered only while a shared queue can
    /// send such a change, like every other control that changes Now. A task
    /// not known yet is not refused a queue: the drop decides, knowing it.
    fn takes_drop(&self, into_now: bool, dragged: Option<u64>) -> bool {
        self.focus_available()
            || !into_now && dragged.is_none_or(|id| Some(id) != self.current_id())
    }

    /// A drop target accepting a dragged task id. `highlight` marks where a
    /// drop would land, and `to` turns the mark into the move it promises;
    /// `into_now` says whether a drop here makes the task current.
    fn drop_target(
        self: &Rc<Self>,
        highlight: Highlight,
        into_now: bool,
        to: impl Fn(Mark) -> Destination + 'static,
    ) -> gtk::DropTarget {
        let target = gtk::DropTarget::new(u64::static_type(), gdk::DragAction::MOVE);
        // Read the id while the pointer is still moving, so the feedback can
        // tell which row the drag came from, and whether it can land here.
        target.set_preload(true);
        let answer: Answer = {
            let this = self.clone();
            Rc::new(
                move |t: &gtk::DropTarget, y: f64, shown: Option<Destination>| {
                    let dragged = t.value().and_then(|v| v.get::<u64>().ok());
                    if !this.takes_drop(into_now, dragged) {
                        unmark();
                        return None;
                    }
                    // Still taken: what the user was shown stands, rather than a
                    // line worked out afresh from where the pointer last moved,
                    // which the layout may have reflowed under since.
                    if shown.is_some() {
                        if marks_in_view() {
                            return shown;
                        }
                        unmark();
                        return None;
                    }
                    let widget = t.widget()?;
                    highlight.show(&widget, y, dragged).map(&to)
                },
            )
        };
        // The pointer coming in and moving over: GTK would offer a move on
        // entering whatever the target takes, so both ask.
        let over = Rc::new(move |t: &gtk::DropTarget, x: f64, y: f64| {
            let at = on_screen(t, x, y);
            // A promise forgotten under a pointer held still is not made again
            // until it moves: GTK can report it where it was — Wayland does,
            // on being told there is no move — and it has not moved.
            let promise = if still_resting(at) {
                unmark();
                None
            } else {
                answer(t, y, None)
            };
            set_hover(Some(Hover {
                target: t.downgrade(),
                y,
                at,
                answer: answer.clone(),
                promise,
            }));
            offer(promise)
        });
        let entering = over.clone();
        target.connect_enter(move |t, x, y| entering(t, x, y));
        target.connect_motion(move |t, x, y| over(t, x, y));
        target.connect_leave(|t| {
            if leave_hover(t).is_some() {
                unmark();
            }
        });
        let this = self.clone();
        target.connect_drop(move |t, value, _x, _y| {
            // A drop emits no leave of its own. What it was promised holds
            // only if its line is still where the user can see it.
            let promise = leave_hover(t).flatten().filter(|_| marks_in_view());
            unmark();
            let (Ok(id), Some(destination)) = (value.get::<u64>(), promise) else {
                return false;
            };
            this.takes_drop(into_now, Some(id))
                && this.request(|s| destination.apply(s, id)).accepted()
        });
        target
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
    RESTING.with(|r| r.set(None));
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

/// Take the mark away, wherever it is.
pub(super) fn unmark() {
    let marked = MARKED.with(|marked| std::mem::take(&mut *marked.borrow_mut()));
    for (widget, class) in marked {
        widget.remove_css_class(class);
    }
}

/// What a mark says a drop would come to, before it is turned into a move.
#[derive(Clone, Copy)]
pub(super) enum Mark {
    /// In front of the row with this task.
    Before(u64),
    /// After the last row.
    End,
    /// Into what is ringed.
    Into,
}

impl Highlight {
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
            Highlight::End(list) => list.upgrade().filter(|l| {
                l.first_child().is_some() && line_in_view(l.upcast_ref(), LineAt::Bottom)
            }),
        }
    }

    /// Mark where a drop at `y` would land, and say what the mark promises:
    /// nothing, when there is nothing to promise.
    pub(super) fn show(&self, target: &gtk::Widget, y: f64, dragged: Option<u64>) -> Option<Mark> {
        unmark();
        if let Highlight::Hero(hero) = self {
            mark(&hero.upgrade()?, "drop-into");
            return Some(Mark::Into);
        }
        let Some(list) = self.list(target) else {
            mark(target, "drop-into");
            return Some(Mark::Into);
        };
        if matches!(self, Highlight::Before) {
            // Rows a rebuild has just put here have no place yet: no row is
            // under the pointer, and that is not the end of the list.
            if !laid_out(&list) {
                return None;
            }
            if let Some(row) = anchor_at(&list, y) {
                let id = row_id(&row)?;
                // Over the row it came from there is nothing to promise: the
                // drop is a no-op, so it gets the fade and no line.
                if Some(id) == dragged {
                    return None;
                }
                // A line nobody can see promises a place nobody is shown.
                if !line_in_view(row.upcast_ref(), line_before(row.upcast_ref())) {
                    return None;
                }
                mark(&row, "drop-before");
                return Some(Mark::Before(id));
            }
        }
        // Anywhere else on a bucket: the task lands at the end, if its line
        // can be seen there.
        if !line_in_view(list.upcast_ref(), LineAt::Bottom) {
            return None;
        }
        mark(&list, "drop-end");
        Some(Mark::End)
    }
}

/// Where a widget's line is painted, as the stylesheet paints it, two pixels
/// thick.
#[derive(Clone, Copy)]
enum LineAt {
    /// Inside the top of a row, under the hairline Board's rows draw there:
    /// a line inset into a box, as a shadow or a background image, is painted
    /// inside its border, which is where a row's content starts, rows having
    /// no padding.
    Top,
    /// In the gap above a Side card, outside it.
    Above,
    /// Inside the bottom of a list, which has no border.
    Bottom,
}

/// The thickness of a line, as the stylesheet paints it.
const LINE: f32 = 2.0;

/// Where the line in front of `row` is painted: Side's cards stand apart, so
/// theirs goes in the gap above the card.
fn line_before(row: &gtk::Widget) -> LineAt {
    match row.parent() {
        Some(list) if list.has_css_class("side-cards") => LineAt::Above,
        _ => LineAt::Top,
    }
}

/// Whether the line `widget` paints is wholly where the user can see it:
/// drawn, not in a shelf still opening or closing, and inside the view of the
/// scrolled window it scrolls in.
///
/// Its place is reckoned from painted boxes, and within what scrolls against
/// how far that is scrolled now: GTK lays the content out at minus the
/// scroll, so the content's own top says how far it was scrolled when last
/// laid out, and a scroll counts the moment it is made. GTK lays it out on
/// whole pixels, dropping a scroll's fraction, and so is it reckoned here.
fn line_in_view(widget: &gtk::Widget, at: LineAt) -> bool {
    if !widget.is_drawable() || !fully_revealed(widget) {
        return false;
    }
    let Some(view) = widget
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
    else {
        return true;
    };
    let Some(viewport) = view.child() else {
        return false;
    };
    let content = viewport
        .downcast_ref::<gtk::Viewport>()
        .and_then(gtk::Viewport::child)
        .unwrap_or_else(|| viewport.clone());
    let (Some((top, bottom)), Some(laid_out_at)) = (
        painted_band(widget, at, &viewport),
        content.compute_bounds(&viewport),
    ) else {
        return false;
    };
    let scrolled = view.vadjustment();
    let scroll = scrolled.value().trunc();
    let now = |y: f32| f64::from(y - laid_out_at.y()) - scroll;
    now(top) >= 0.0 && now(bottom) <= scrolled.page_size()
}

/// The band `widget` paints its line in, top and bottom, in the coordinates
/// of `within`. A widget's bounds are its border box, and its own origin is
/// where its content starts.
fn painted_band(widget: &gtk::Widget, at: LineAt, within: &gtk::Widget) -> Option<(f32, f32)> {
    let bounds = widget.compute_bounds(within)?;
    Some(match at {
        LineAt::Top => {
            let top = widget
                .compute_point(within, &gtk::graphene::Point::zero())?
                .y();
            (top, top + LINE)
        }
        LineAt::Above => (bounds.y() - LINE, bounds.y()),
        LineAt::Bottom => (
            bounds.y() + bounds.height() - LINE,
            bounds.y() + bounds.height(),
        ),
    })
}

/// The line a mark of `class` on `widget` paints, if it paints one rather
/// than a ring.
fn line_of(widget: &gtk::Widget, class: &str) -> Option<LineAt> {
    match class {
        "drop-before" => Some(line_before(widget)),
        "drop-end" => Some(LineAt::Bottom),
        _ => None,
    }
}

/// Where a mark of `class` on `widget` is reckoned to paint its line, for a
/// test to hold against the pixels the stylesheet paints.
#[cfg(test)]
pub(super) fn reckoned_band(
    widget: &gtk::Widget,
    class: &str,
    within: &gtk::Widget,
) -> Option<(f32, f32)> {
    painted_band(widget, line_of(widget, class)?, within)
}

/// Whether no shelf `widget` is in is shut, or opening or closing, which
/// clips it in ways no scroll accounts for.
fn fully_revealed(widget: &gtk::Widget) -> bool {
    let mut ancestor = widget.parent();
    while let Some(w) = ancestor {
        if let Some(revealer) = w.downcast_ref::<gtk::Revealer>() {
            if !revealer.reveals_child() || !revealer.is_child_revealed() {
                return false;
            }
        }
        ancestor = w.parent();
    }
    true
}

/// Whether every line marked now is still in sight; a ring always is, while
/// what it rings is drawn.
fn marks_in_view() -> bool {
    MARKED.with(|marked| {
        marked
            .borrow()
            .iter()
            .all(|(widget, class)| match line_of(widget, class) {
                Some(at) => line_in_view(widget, at),
                None => widget.is_drawable(),
            })
    })
}

/// Where a point over a drop target is on screen, in its window's
/// coordinates, which scrolling and reflowing beneath it leave alone.
fn on_screen(target: &gtk::DropTarget, x: f64, y: f64) -> Option<(f64, f64)> {
    let widget = target.widget()?;
    let root = widget.root()?;
    let point = widget.compute_point(&root, &gtk::graphene::Point::new(x as f32, y as f32))?;
    Some((f64::from(point.x()), f64::from(point.y())))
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
/// would land and promising that move, or by marking nothing.
/// A promise already shown is given back, and kept while the target still
/// takes the drag.
type Answer = Rc<dyn Fn(&gtk::DropTarget, f64, Option<Destination>) -> Option<Destination>>;

/// What the pointer is offered for a promise: a move, or none.
fn offer(promise: Option<Destination>) -> gdk::DragAction {
    match promise {
        Some(_) => gdk::DragAction::MOVE,
        None => gdk::DragAction::empty(),
    }
}

/// The target a drag is over, where, how it answers, and what it promised.
struct Hover {
    target: glib::WeakRef<gtk::DropTarget>,
    y: f64,
    /// Where the pointer was on screen, in its window's coordinates.
    at: Option<(f64, f64)>,
    answer: Answer,
    promise: Option<Destination>,
}

thread_local! {
    /// The target the drag is over. Its answer can change while the pointer
    /// is held still — sync going stale, or coming back — and GTK asks again
    /// only when the pointer moves, so a change of status asks for it.
    static HOVER: RefCell<Option<Hover>> = const { RefCell::new(None) };
    /// Where the pointer was when its promise was forgotten, until it moves.
    static RESTING: std::cell::Cell<Option<(f64, f64)>> = const { std::cell::Cell::new(None) };
}

fn set_hover(hover: Option<Hover>) {
    HOVER.with(|h| *h.borrow_mut() = hover);
}

/// The rows have been rebuilt, the Later shelf opened or closed, or the page
/// changed: what a pointer held still is over may have moved, so its promise
/// is forgotten until the pointer moves over what is there now.
pub(super) fn forget_hover() {
    let hover = HOVER.with(|h| h.borrow_mut().take());
    unmark();
    let Some(hover) = hover else {
        return;
    };
    // Until the pointer moves from here, nothing is promised again.
    RESTING.with(|r| r.set(hover.at));
    // GTK keeps offering the move it was last told until the pointer moves.
    if let Some(drop) = hover.target.upgrade().and_then(|t| t.current_drop()) {
        drop.status(gdk::DragAction::empty(), gdk::DragAction::empty());
    }
}

/// The window has been laid out and drawn. Whatever moved under a drag held
/// still is where it shows now — scrolled, or cut off by a view that shrank
/// or rows that reflowed, with or without a scroll — and a promise whose line
/// is still in sight stands, while one now out of it is forgotten. Asked
/// sooner, on a scroll, the rows can still be where they were laid out last.
pub(super) fn window_drawn() {
    let promised = HOVER.with(|h| h.borrow().as_ref().is_some_and(|h| h.promise.is_some()));
    if promised && !marks_in_view() {
        forget_hover();
    }
}

/// Whether the pointer is still where a promise was forgotten under it. Once
/// it has moved, it is no longer resting, and can promise again.
fn still_resting(at: Option<(f64, f64)>) -> bool {
    RESTING.with(|r| {
        let resting = match (r.get(), at) {
            (Some((x, y)), Some((ax, ay))) => (x - ax).abs() < 1.0 && (y - ay).abs() < 1.0,
            _ => false,
        };
        if !resting {
            r.set(None);
        }
        resting
    })
}

/// Forget the hover if `target` has it, and give back what it promised. A
/// target's leave must not undo another's: the pointer can be over a new one,
/// and its mark drawn, by then. `None` when another target has the hover;
/// with no hover at all, whatever is marked is a leftover, and goes.
fn leave_hover(target: &gtk::DropTarget) -> Option<Option<Destination>> {
    HOVER.with(|h| {
        let mut hover = h.borrow_mut();
        match hover.as_ref() {
            None => Some(None),
            Some(h) if h.target.upgrade().as_ref() == Some(target) => {
                hover.take().map(|h| h.promise)
            }
            Some(_) => None,
        }
    })
}

/// Ask the target a drag is over to answer again where the pointer is held,
/// and tell the drag, so the mark, the promise and the pointer's look follow
/// when whether it takes the drag changes. While it still does, the promise
/// shown stands.
pub(super) fn recheck_hover() {
    let hover = HOVER.with(|h| {
        h.borrow()
            .as_ref()
            .map(|h| (h.target.upgrade(), h.y, h.answer.clone(), h.promise))
    });
    let Some((target, y, answer, shown)) = hover else {
        return;
    };
    let Some(target) = target else {
        set_hover(None);
        return;
    };
    // Nor does a change of status make one for a pointer resting where its
    // promise was forgotten; it may only withdraw one.
    let resting = RESTING.with(|r| r.get().is_some());
    let promise = if resting && shown.is_none() {
        None
    } else {
        answer(&target, y, shown)
    };
    HOVER.with(|h| {
        if let Some(hover) = h.borrow_mut().as_mut() {
            hover.promise = promise;
        }
    });
    if let Some(drop) = target.current_drop() {
        let action = offer(promise);
        drop.status(action, action);
    }
}
