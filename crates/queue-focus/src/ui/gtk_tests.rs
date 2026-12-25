//! Run with `make test-ui`: a real GTK window on a private X display.
use super::dnd::{pick_up, put_down, reckoned_band, still_picture, unmark, Highlight};
use super::tasks::{RowStyle, TaskPage};
use super::widgets::row_id;
use super::*;
use gtk::{gdk, pango};
use qf_core::Bucket;

fn settle() {
    let context = glib::MainContext::default();
    let until = std::time::Instant::now() + std::time::Duration::from_millis(200);
    while std::time::Instant::now() < until {
        while context.pending() {
            context.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn drop_target_of(widget: &impl IsA<gtk::Widget>) -> gtk::DropTarget {
    let controllers = widget.observe_controllers();
    (0..controllers.n_items())
        .find_map(|i| controllers.item(i)?.downcast::<gtk::DropTarget>().ok())
        .unwrap()
}

/// Drop as a real drag does: over the target, then let go there.
fn emit_drop(widget: &impl IsA<gtk::Widget>, id: u64, y: f64) {
    emit_motion(widget, y);
    let target = drop_target_of(widget);
    assert!(target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(id.to_value()), &0.0f64, &y]));
    settle();
}

fn drag_payload(widget: &impl IsA<gtk::Widget>) -> Option<u64> {
    let controllers = widget.observe_controllers();
    let source = (0..controllers.n_items())
        .find_map(|i| controllers.item(i)?.downcast::<gtk::DragSource>().ok())
        .expect("task widget has a drag source");
    source
        .emit_by_name::<Option<gdk::ContentProvider>>("prepare", &[&0.0f64, &0.0f64])
        .map(|provider| {
            provider
                .value(u64::static_type())
                .unwrap()
                .get::<u64>()
                .unwrap()
        })
}

/// Drive the pointer over a drop target the way a real drag would.
fn emit_motion(widget: &impl IsA<gtk::Widget>, y: f64) {
    drop_target_of(widget).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &y]);
}

fn emit_leave(widget: &impl IsA<gtk::Widget>) {
    drop_target_of(widget).emit_by_name::<()>("leave", &[]);
}

/// Drive the X pointer through XTest: GTK sees what a hand would do, and a
/// drag begun so is a real one, whose drop is told what it may do.
fn xtest(args: &[String]) {
    const XTEST: &str = r#"
import ctypes, sys
x11, xtest = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
display = ctypes.c_void_p(x11.XOpenDisplay(None))
assert display
if sys.argv[1] == "move":
    assert xtest.XTestFakeMotionEvent(display, -1, int(sys.argv[2]), int(sys.argv[3]), 0)
else:
    assert xtest.XTestFakeButtonEvent(display, 1, sys.argv[1] == "press", 0)
x11.XSync(display, False)
"#;
    let status = std::process::Command::new("python3")
        .args(["-c", XTEST])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "XTest {args:?}");
    settle();
}

/// Move the X pointer to `(x, y)` in `widget`. The window is the only one on
/// the display, at its origin.
fn move_pointer(widget: &impl IsA<gtk::Widget>, x: f32, y: f32) {
    let widget = widget.as_ref();
    let native = widget.native().unwrap();
    let (left, top) = native.surface_transform();
    let at = widget
        .compute_point(&native, &gtk::graphene::Point::new(x, y))
        .unwrap();
    let (x, y) = (at.x() as f64 + left, at.y() as f64 + top);
    xtest(&[
        "move".into(),
        (x as i32).to_string(),
        (y as i32).to_string(),
    ]);
}

/// Press the pointer's first button, or let go of it, wherever it is.
fn press_pointer(press: bool) {
    xtest(&[if press { "press" } else { "release" }.into()]);
}

/// Put the user in `window`, as a click on it would. With no window manager,
/// GTK asks X for the focus itself: a window it shows asks dated now, but one
/// already shown asks dated by the last real input. Once the real drag has
/// been, that date is older than the focus the last window shown took, and X
/// refuses it. On this test's display, asked for dated now, it is granted.
fn activate(window: &impl IsA<gtk::Window>) {
    let window = window.upcast_ref::<gtk::Window>();
    window.present();
    window
        .surface()
        .and_downcast::<gdk::Toplevel>()
        .unwrap()
        .focus(gdk::CURRENT_TIME);
    settle();
}

/// The windows' `Ui`, told what the service has to say as the app has it.
fn ui_for(app: adw::Application, service: &crate::service::SharedService) -> Rc<Ui> {
    let ui = Ui::new(app, service.clone());
    crate::app::listen_for_problems(service, &ui, None);
    ui
}

/// GTK may only be initialised from one thread, so the whole of this module is
/// one test: everything it drives needs a real window.
#[test]
#[ignore = "requires an isolated display; run make test-ui"]
fn real_widgets_drive_placement_drops_focus_and_drag_feedback() {
    adw::init().unwrap();
    compatible_styles_and_task_colors();
    placement_drops_and_focus();
    drag_feedback();
    hero_dressing();
    entries_add_to_now_while_it_is_empty();
    menus_are_built_when_they_open();
    receipts_settle_what_the_window_sent();
    a_shared_queue_takes_drops_and_adds_the_server_decides();
    a_long_journal_goes_out_without_waiting_for_the_tick();
}

/// Check the stylesheet with the real parser, then the actual widgets' colors:
/// parsing alone accepts undefined named colors and misses broken theme/tag
/// propagation. This runs on the oldest supported native runtime in CI.
fn compatible_styles_and_task_colors() {
    for legacy in [true, false] {
        if !legacy && styles::legacy_runtime() {
            continue;
        }
        for dark in [false, true] {
            let provider = gtk::CssProvider::new();
            let errors = Rc::new(RefCell::new(Vec::new()));
            let captured = errors.clone();
            provider.connect_parsing_error(move |_, _, error| {
                captured.borrow_mut().push(error.to_string());
            });
            provider.load_from_string(&styles::stylesheet(legacy, dark));
            assert!(
                errors.borrow().is_empty(),
                "CSS diagnostics: {:?}",
                errors.borrow()
            );
        }
    }

    load_css();
    let app = adw::Application::new(
        Some("org.queuefocus.ColorTest"),
        gtk::gio::ApplicationFlags::NON_UNIQUE,
    );
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let window = adw::ApplicationWindow::new(&app);
    let label = gtk::Label::new(Some("NOW"));
    label.add_css_class("now-label");
    let toggle = gtk::ToggleButton::with_label("Queue");
    toggle.set_active(true);
    let switcher = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    switcher.add_css_class("view-switch");
    switcher.append(&toggle);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&label);
    content.append(&switcher);
    window.set_content(Some(&content));
    window.present();
    let manager = adw::StyleManager::default();
    let mut work = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        apply_theme(theme);
        settle();
        assert_eq!(manager.is_dark(), theme == Theme::Dark);
        window.add_css_class("tag-work");
        settle();
        let blue = label.color();
        assert!(
            blue.blue() > blue.red(),
            "work accent should be blue: {blue}"
        );
        work.push(blue);
        window.remove_css_class("tag-work");
        window.add_css_class("tag-personal");
        settle();
        let orange = label.color();
        assert!(
            orange.red() > orange.blue(),
            "personal accent should be orange: {orange}"
        );
        assert_ne!(
            blue, orange,
            "changing the task tag must update the actual label"
        );
        window.remove_css_class("tag-personal");
        settle();
        let untagged = label.color();
        assert_ne!(
            untagged, orange,
            "clearing the tag restores the native accent"
        );

        // Selected segment colors need the fallback on libadwaita 1.5/1.6.
        #[allow(deprecated)]
        let background = toggle
            .style_context()
            .lookup_color("qf_toggle_bg")
            .expect("selected segment fallback must resolve");
        assert!((background.alpha() - if manager.is_dark() { 0.2 } else { 1.0 }).abs() < 0.01);
    }
    assert_ne!(
        work[0], work[1],
        "standalone accents must adapt to the theme"
    );
    apply_theme(Theme::System);
    settle();
    window.destroy();
}

/// Every widget under `root`, depth first.
fn descendants(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    let mut stack = vec![root.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = stack.pop() {
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next.clone());
            found.push(next);
        }
    }
    found
}

fn has_label(root: &impl IsA<gtk::Widget>, text: &str) -> bool {
    descendants(root)
        .into_iter()
        .any(|w| w.downcast::<gtk::Label>().is_ok_and(|l| l.label() == text))
}

fn has_class(root: &impl IsA<gtk::Widget>, class: &str) -> bool {
    descendants(root)
        .into_iter()
        .any(|w| w.has_css_class(class))
}

fn find_class(root: &impl IsA<gtk::Widget>, class: &str) -> Option<gtk::Widget> {
    descendants(root)
        .into_iter()
        .find(|w| w.has_css_class(class))
}

/// Ask a title for its tooltip the way a resting pointer would. `true` means
/// it has one to show.
fn offers_tooltip(title: &gtk::Label) -> bool {
    let tooltip = glib::Object::new::<gtk::Tooltip>();
    title.emit_by_name::<bool>("query-tooltip", &[&0i32, &0i32, &false, &tooltip])
}

/// A picture of what `widget` draws, at its own size: its border box, from
/// the box's top left. A widget's `width()` and `height()` are its content's,
/// which a border or padding makes smaller, and a picture taken at those
/// would be squeezed to fit.
fn widget_picture(widget: &impl IsA<gtk::Widget>) -> gdk::Texture {
    let widget = widget.as_ref();
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let (width, height) = (paintable.intrinsic_width(), paintable.intrinsic_height());
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width as f64, height as f64);
    // Keep widget coordinates fixed: shadow/gradient drawing bounds can change.
    let viewport = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    widget
        .native()
        .unwrap()
        .renderer()
        .unwrap()
        .render_texture(snapshot.to_node().unwrap(), Some(&viewport))
}

fn picture_pixels(widget: &impl IsA<gtk::Widget>) -> (Vec<u8>, usize, usize) {
    let texture = widget_picture(widget);
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let mut pixels = vec![0; width * height * 4];
    texture.download(&mut pixels, width * 4);
    (pixels, width, height)
}

fn save_picture(widget: &impl IsA<gtk::Widget>, name: &str) {
    if let Some(directory) = std::env::var_os("QF_UI_TEST_SHOTS") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        widget_picture(widget)
            .save_to_png(directory.join(format!("{name}.png")))
            .unwrap();
    }
}

/// Board insertion lines must be inset, without a second full-width shadow.
/// Check rendered pixels so CSS specificity/order regressions are caught.
fn board_lines_are_inset(window: &adw::ApplicationWindow, list: &gtk::ListBox) {
    for tag in [None, Some("tag-work"), Some("tag-personal")] {
        window.remove_css_class("tag-work");
        window.remove_css_class("tag-personal");
        if let Some(tag) = tag {
            window.add_css_class(tag);
        }
        settle();
        for (widget, class, bottom) in [
            (
                list.row_at_index(0).unwrap().upcast::<gtk::Widget>(),
                "drop-before",
                false,
            ),
            (list.clone().upcast::<gtk::Widget>(), "drop-end", true),
        ] {
            for hovered in [false, true] {
                if hovered {
                    widget.set_state_flags(gtk::StateFlags::PRELIGHT, false);
                    settle();
                }
                let (before, width, height) = picture_pixels(&widget);
                widget.add_css_class(class);
                settle();
                let (after, _, _) = picture_pixels(&widget);
                let y = if bottom { height - 2 } else { 1 };
                let pixel =
                    |bytes: &[u8], x| bytes[(y * width + x) * 4..(y * width + x) * 4 + 4].to_vec();
                assert_eq!(
                    pixel(&before, 2),
                    pixel(&after, 2),
                    "{tag:?} {class} hovered={hovered} must leave the inset edge untouched"
                );
                assert_ne!(
                    pixel(&before, width / 2),
                    pixel(&after, width / 2),
                    "{tag:?} {class} hovered={hovered} must draw an insertion line"
                );
                widget.remove_css_class(class);
                widget.unset_state_flags(gtk::StateFlags::PRELIGHT);
                settle();
            }
        }
    }
    window.remove_css_class("tag-personal");
    settle();
}

/// Each insertion line in `list` is painted in the very band the drag reckons
/// it in when it asks whether the line is in sight: under the hairline above
/// a Board row, in the gap above a Side card, and at the foot of the list,
/// clear of the last row.
fn lines_are_painted_where_reckoned(list: &gtk::ListBox) {
    // Pictures start at the list's border box, the band where its content does.
    let origin = list.compute_bounds(list).unwrap().y();
    let marks: Vec<(gtk::Widget, &str)> = (0..2)
        .map(|i| (list.row_at_index(i).unwrap().upcast(), "drop-before"))
        .chain([(list.clone().upcast(), "drop-end")])
        .collect();
    for (widget, class) in marks {
        let (before, width, height) = picture_pixels(list);
        widget.add_css_class(class);
        settle();
        let (after, _, _) = picture_pixels(list);
        widget.remove_css_class(class);
        settle();
        let x = width / 2;
        let at = |y: usize| (y * width + x) * 4..(y * width + x) * 4 + 4;
        let painted: Vec<usize> = (0..height)
            .filter(|&y| before[at(y)] != after[at(y)])
            .collect();
        let (top, bottom) = reckoned_band(&widget, class, list.upcast_ref()).unwrap();
        let reckoned: Vec<usize> = ((top - origin) as usize..(bottom - origin) as usize).collect();
        assert_eq!(painted, reckoned, "{class} on {}", widget.type_());
    }
}

/// A row scrolled up against its view's top edge — past it, by the hairline
/// Board draws above the row, and by a fraction of a pixel more, which GTK
/// drops — shows its whole line: a drag over it is promised the place.
fn promise_at_the_top_edge(list: &gtk::ListBox, row: i32, fraction: f64) {
    let view = list
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let viewport = view.child().unwrap();
    let content = viewport
        .downcast_ref::<gtk::Viewport>()
        .and_then(gtk::Viewport::child)
        .unwrap();
    let adjustment = view.vadjustment();
    adjustment.set_value(0.0);
    settle();
    let row = list.row_at_index(row).unwrap();
    let origin = gtk::graphene::Point::zero();
    let inside = row.compute_point(&content, &origin).unwrap().y();
    let border = row.compute_bounds(&content).unwrap().y();
    assert!(inside > border, "the row draws a hairline above its line");
    adjustment.set_value(f64::from(inside) + fraction);
    settle();
    let laid_out_at = content.compute_bounds(&viewport).unwrap().y();
    assert_eq!(
        laid_out_at, -inside,
        "GTK lays the content out on whole pixels"
    );
    assert!(
        row.compute_bounds(&viewport).unwrap().y() < 0.0,
        "the hairline is cut off"
    );
    let pointer = f64::from(row.compute_bounds(list).unwrap().y()) + 3.0;
    let over = drop_target_of(list).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &pointer]);
    assert_eq!(
        over,
        gdk::DragAction::MOVE,
        "scrolled {fraction} past, the line is in sight"
    );
    assert!(row.has_css_class("drop-before"));
    emit_leave(list);
}

/// A promise made over the lower half of row `row`, for the next row's line
/// four pixels above the bottom edge of the list's view, is withdrawn when
/// `cut` moves the line past that edge under the pointer held still, with the
/// scroll left where it was; `restore` undoes it.
fn withdrawn_when_cut_off(list: &gtk::ListBox, row: i32, cut: impl Fn(), restore: impl Fn()) {
    let view = list
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let viewport = view.child().unwrap();
    let adjustment = view.vadjustment();
    let shown = |y: f64| {
        f64::from(
            list.compute_point(&viewport, &gtk::graphene::Point::new(0.0, y as f32))
                .unwrap()
                .y(),
        )
    };
    let next = list.row_at_index(row + 1).unwrap();
    let line_top = || {
        f64::from(
            next.compute_point(list, &gtk::graphene::Point::zero())
                .unwrap()
                .y(),
        )
    };
    let pointer = f64::from(next.compute_bounds(list).unwrap().y()) - 10.0;
    let page = adjustment.page_size();
    adjustment.set_value(adjustment.value() + shown(line_top()) + 2.0 - (page - 4.0));
    settle();
    let over = drop_target_of(list).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &pointer]);
    assert_eq!(over, gdk::DragAction::MOVE);
    assert!(next.has_css_class("drop-before"));

    // Where the list is on screen, which the pointer held still is not.
    let root = list.root().unwrap();
    let on_screen = || {
        list.compute_point(&root, &gtk::graphene::Point::zero())
            .unwrap()
            .y()
    };
    let (scrolled, was) = (adjustment.value(), on_screen());
    cut();
    settle();
    let held = pointer - f64::from(on_screen() - was);
    assert_eq!(
        adjustment.value(),
        scrolled,
        "the scroll is left where it was"
    );
    assert!(
        shown(line_top()) + 2.0 > adjustment.page_size(),
        "the line is cut off"
    );
    assert!(
        (0.0..adjustment.page_size()).contains(&shown(held)),
        "the pointer is over what can still be seen"
    );
    assert!(
        !next.has_css_class("drop-before"),
        "the promise is withdrawn"
    );
    let over = drop_target_of(list).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &held]);
    assert!(
        over.is_empty(),
        "and not made again under the pointer held still"
    );
    emit_leave(list);
    // The drag ends there; the next starts afresh.
    put_down(list.upcast_ref());
    restore();
    settle();
}

/// The end of a list's rows, promised from its header with the view
/// scrolled to its foot, is still promised when a row above shrinks: GTK
/// pulls the scroll back before it lays the rows out afresh, and the line is
/// in sight all the same once it has.
fn kept_through_a_clamp(list: &gtk::ListBox, header: &gtk::Widget) {
    let adjustment = list
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap()
        .vadjustment();
    let row = list.row_at_index(2).unwrap();
    row.set_size_request(-1, row.height() + 60);
    settle();
    adjustment.set_value(adjustment.upper() - adjustment.page_size());
    settle();
    emit_motion(header, 0.0);
    assert!(list.has_css_class("drop-end"), "the end is promised");
    let scrolled = adjustment.value();
    row.set_size_request(-1, -1);
    settle();
    assert!(adjustment.value() < scrolled, "the scroll is pulled back");
    assert!(
        list.has_css_class("drop-end"),
        "and the end, still in sight, is still promised"
    );
    emit_leave(header);
    put_down(list.upcast_ref());
}

/// A real drag from `from`, held still over the lower half of row 6 of
/// `list` with the next row's line four pixels above the view's bottom edge,
/// is offered the move; the entry above the view growing cuts the line off,
/// and the move is withdrawn from the drag itself. Let go there, nothing
/// moves.
fn native_drag_withdrawn_when_cut_off(ui: &Ui, list: &gtk::ListBox, from: &gtk::ListBox) {
    let view = list
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let viewport = view.child().unwrap();
    let adjustment = view.vadjustment();
    adjustment.set_value(0.0);
    settle();
    let next = list.row_at_index(7).unwrap();
    let line_top = next
        .compute_point(&viewport, &gtk::graphene::Point::zero())
        .unwrap()
        .y();
    adjustment.set_value(f64::from(line_top) + 2.0 - (adjustment.page_size() - 4.0));
    settle();
    let source = from.row_at_index(0).unwrap();
    let moved = row_id(&source).unwrap();
    let (x, y) = (40.0, source.height() as f32 / 2.0);
    move_pointer(&source, x, y);
    press_pointer(true);
    // Past GTK's threshold for a drag, then over the cut row's lower half.
    move_pointer(&source, x - 10.0, y);
    move_pointer(&source, x - 30.0, y);
    let over = next.compute_bounds(list).unwrap().y() - 10.0;
    move_pointer(list, 40.0, over);
    let drag = drop_target_of(list)
        .current_drop()
        .and_then(|drop| drop.drag())
        .expect("a drag from this window over the list");
    assert!(next.has_css_class("drop-before"));
    assert_eq!(drag.selected_action(), gdk::DragAction::MOVE);

    let entry = &main_of(ui).entry;
    entry.set_size_request(-1, entry.height() + 8);
    settle();
    assert!(
        !next.has_css_class("drop-before"),
        "the promise is withdrawn"
    );
    assert!(
        drag.selected_action().is_empty(),
        "and the drag is offered no move"
    );
    // Let go where it was held, which the list has since moved from under.
    press_pointer(false);
    assert_eq!(
        ui.service.store().get(moved).map(|t| t.bucket),
        Some(Bucket::Later),
        "let go, nothing moves"
    );
    entry.set_size_request(-1, -1);
    settle();
}

fn title_in(root: &impl IsA<gtk::Widget>, class: &str) -> gtk::Label {
    find_class(root, class)
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap()
}

fn main_of(ui: &Ui) -> &MainWindow {
    ui.main.get().expect("the main window was shown")
}

fn page_of(ui: &Ui, page: Page) -> &TaskPage {
    main_of(ui).tasks.page(page).expect("a task page")
}

fn hero_of(ui: &Ui, page: Page) -> gtk::Box {
    page_of(ui, page).hero.clone()
}

fn section_count(ui: &Ui, page: Page, bucket: Bucket) -> gtk::Label {
    page_of(ui, page)
        .sections
        .iter()
        .find(|s| s.bucket == bucket)
        .unwrap()
        .count
        .clone()
}

fn list_of(ui: &Ui, page: Page, bucket: Bucket) -> gtk::ListBox {
    page_of(ui, page)
        .lists
        .iter()
        .find(|l| l.bucket == bucket)
        .unwrap()
        .list
        .clone()
}

fn later_open(ui: &Ui) -> bool {
    main_of(ui).tasks.later.revealer.reveals_child()
}

fn placement_drops_and_focus() {
    let dir = std::env::temp_dir().join(format!("qf-placement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (service, _) = crate::service::Service::open_in(&dir).unwrap();
    let mut ids = Vec::new();
    service
        .update(|s| {
            for (name, bucket) in [
                ("current", Bucket::Now),
                ("queued", Bucket::Next),
                ("next", Bucket::Next),
                ("side", Bucket::Side),
                ("later", Bucket::Later),
            ] {
                ids.push(s.add(name, bucket, None));
            }
        })
        .unwrap();
    let [current, queued, next, side, later] = ids.try_into().unwrap();
    let app = adw::Application::builder()
        .application_id("org.queuefocus.PlacementTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Queue);
    settle();
    // Inspect GTK's actual row order, independently of Placement::visible.
    let rendered_ids = || {
        let mut ids = Vec::new();
        let Some(parts) = main_of(&ui).tasks.page(ui.current_page()) else {
            return ids;
        };
        // Both pages lead with a hero holding the current task.
        ids.extend(row_id(&parts.hero));
        for list in &parts.lists {
            if list.style == RowStyle::Later && !later_open(&ui) {
                continue;
            }
            let mut child = list.list.first_child();
            while let Some(row) = child {
                ids.push(row_id(&row).unwrap());
                child = row.next_sibling();
            }
        }
        ids
    };
    let in_bucket =
        |bucket: Bucket| -> Vec<u64> { service.store().in_bucket(bucket).map(|t| t.id).collect() };
    let section = |page: Page, bucket: Bucket| section_count(&ui, page, bucket);
    let list_of = |page: Page, bucket: Bucket| list_of(&ui, page, bucket);
    assert_eq!(rendered_ids(), [current, side, queued, next]);
    assert_eq!(section(Page::Queue, Bucket::Next).text(), "2");
    // Now holds one task and the hero shows it: neither page lists the bucket.
    for page in [Page::Queue, Page::Board] {
        assert!(page_of(&ui, page)
            .lists
            .iter()
            .all(|l| l.bucket != Bucket::Now));
    }

    // A drop on a row's top half lands in front of it, and focus follows the task.
    ui.row_for(next).unwrap().grab_focus();
    let next_list = list_of(Page::Queue, Bucket::Next);
    assert_eq!(row_id(&next_list.row_at_y(1).unwrap()), Some(queued));
    emit_drop(&next_list, next, 1.0);
    assert_eq!(service.store().current().unwrap().id, current);
    assert_eq!(in_bucket(Bucket::Next), [next, queued]);
    assert_eq!(rendered_ids(), [current, side, next, queued]);
    assert_eq!(ui.focused_row().as_ref().and_then(row_id), Some(next));
    // The header appends to the bucket it names.
    let next_header = section(Page::Queue, Bucket::Next).parent().unwrap();
    emit_drop(&next_header, next, 0.0);
    assert_eq!(in_bucket(Bucket::Next), [queued, next]);
    ui.row_for(queued).unwrap().grab_focus();
    ui.request(|s| s.move_to(queued, Bucket::Later, None))
        .done()
        .unwrap();
    assert_eq!(ui.focused_row().as_ref().and_then(row_id), Some(next));
    // While the shelf is shut its rows cannot be seen, so a line after them
    // would not show: dragged over, its header rings instead.
    let later_header = section_count(&ui, Page::Queue, Bucket::Later)
        .parent()
        .and_then(|head| head.parent())
        .unwrap();
    let later_list = list_of(Page::Queue, Bucket::Later);
    emit_motion(&later_header, 0.0);
    assert!(later_header.has_css_class("drop-into"));
    assert!(!later_list.has_css_class("drop-end"));
    emit_leave(&later_header);
    ui.set_later_open(true);
    settle();
    assert_eq!(rendered_ids(), [current, side, next, later, queued]);
    emit_motion(&later_header, 0.0);
    assert!(later_list.has_css_class("drop-end"), "open, the line shows");
    assert!(!later_header.has_css_class("drop-into"));
    emit_leave(&later_header);

    // Dropping on the queue's banner takes over as the current task, and the
    // task it replaces steps back to the front of Next.
    emit_drop(&hero_of(&ui, Page::Queue), next, 0.0);
    assert_eq!(in_bucket(Bucket::Now), [next]);
    assert_eq!(in_bucket(Bucket::Next), [current]);
    ui.set_page(Page::Board);
    settle();
    // Later needs no opening on the board.
    assert_eq!(rendered_ids(), [next, side, current, later, queued]);
    assert_eq!(section(Page::Board, Bucket::Now).text(), "1");
    assert_eq!(section(Page::Board, Bucket::Next).text(), "1");
    assert_eq!(section(Page::Board, Bucket::Later).text(), "2");
    assert!(list_of(Page::Board, Bucket::Next).has_css_class(RowStyle::BoardRow.css()));
    assert!(list_of(Page::Board, Bucket::Side).has_css_class(RowStyle::SideCard.css()));
    assert!(list_of(Page::Board, Bucket::Later).has_css_class(RowStyle::BoardLater.css()));
    // The Now quadrant has no "empty" line of its own — the hero carries one.
    assert!(page_of(&ui, Page::Board)
        .sections
        .iter()
        .find(|s| s.bucket == Bucket::Now)
        .unwrap()
        .placeholder
        .is_none());
    // Dropping on the board's Next header appends to Next.
    emit_drop(
        &section(Page::Board, Bucket::Next).parent().unwrap(),
        queued,
        0.0,
    );
    assert_eq!(in_bucket(Bucket::Next), [current, queued]);
    assert_eq!(rendered_ids(), [next, side, current, queued, later]);
    // Dropping on the board's hero takes over as the current task.
    emit_drop(&hero_of(&ui, Page::Board), queued, 0.0);
    assert_eq!(in_bucket(Bucket::Now), [queued]);
    assert_eq!(rendered_ids(), [queued, side, next, current, later]);
    // The Now heading is part of that panel, so it does exactly the same.
    let now_header = section(Page::Board, Bucket::Now).parent().unwrap();
    emit_drop(&now_header, side, 0.0);
    assert_eq!(in_bucket(Bucket::Now), [side]);
    assert_eq!(rendered_ids(), [side, queued, next, current, later]);
    assert_eq!(section(Page::Board, Bucket::Now).text(), "1");
    assert_eq!(section(Page::Board, Bucket::Next).text(), "3");
    assert_eq!(section(Page::Board, Bucket::Side).text(), "0");
    // Moving the current task out leaves Now empty; nothing is pulled in.
    ui.request(|s| s.move_to(side, Bucket::Side, None))
        .done()
        .unwrap();
    settle();
    assert!(service.store().current().is_none());
    assert_eq!(section(Page::Board, Bucket::Now).text(), "0");
    assert_eq!(rendered_ids(), [side, queued, next, current, later]);
    ui.row_for(side).unwrap().grab_focus();
    ui.request(|s| s.remove(side)).done().unwrap();
    assert_eq!(rendered_ids(), [queued, next, current, later]);
    // Side led the page, so focus falls to whatever took its place.
    assert_eq!(ui.focused_row().as_ref().and_then(row_id), Some(queued));
    ui.set_page(Page::Settings);
    assert!(rendered_ids().is_empty());
    main_of(&ui).window.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The board's panel and the queue's band are one hero in two sets of clothes,
/// and the clothes are the point of the redesign.
fn hero_dressing() {
    let dir = std::env::temp_dir().join(format!("qf-hero-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (service, _) = crate::service::Service::open_in(&dir).unwrap();
    service
        .update(|s| {
            s.add("untagged current", Bucket::Now, None);
            s.add("queued", Bucket::Next, None);
        })
        .unwrap();
    let app = adw::Application::builder()
        .application_id("org.queuefocus.HeroTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Board);
    settle();
    let (band, card) = (hero_of(&ui, Page::Queue), hero_of(&ui, Page::Board));

    // Both stand in for the current task's row, so the keyboard reaches either.
    assert!(row_id(&card).is_some());
    assert_eq!(row_id(&band), row_id(&card));
    // The board's quadrant header already says "Now"; the card must not repeat it.
    assert!(has_label(&band, Bucket::Now.label()));
    assert!(!has_label(&card, Bucket::Now.label()));
    // The card has the room to spell the action out; the band takes an icon.
    // (Both heroes' menus carry a "Done" item, so this asks about the button.)
    let done = find_class(&card, "hero-done").expect("the card spells Done out");
    assert!(has_label(&done, "Done"));
    assert!(find_class(&band, "hero-done").is_none());
    // The card keeps a chip standing even with no tag to show, so the click
    // that gives a task one is always in the same place.
    assert!(has_class(&card, "untagged"));
    assert!(!has_class(&band, "chip"));
    // Both carry the clock, and both are pausable.
    for hero in [&band, &card] {
        assert!(has_class(hero, "timer"));
        assert!(has_class(hero, "timer-btn"));
    }

    // A title that fits has nothing to add, so it offers no tooltip.
    let queued_id = service.store().in_bucket(Bucket::Next).next().unwrap().id;
    let queued_row = ui.row_for(queued_id).unwrap();
    assert!(!offers_tooltip(&title_in(&card, "current-title")));
    assert!(!offers_tooltip(&title_in(&queued_row, "row-title")));

    // Board titles remain complete even when the Queue banner truncates them.
    let long_title = "W".repeat(256);
    let current_id = service.store().current().unwrap().id;
    ui.service
        .update(|s| {
            s.rename(current_id, &long_title);
            s.rename(queued_id, &long_title);
        })
        .unwrap();
    settle();
    // The panel scrolls rather than cuts, so it still has nothing to add; the
    // row under it is cut at three lines, and says the rest in a tooltip.
    let queued_title = title_in(&ui.row_for(queued_id).unwrap(), "row-title");
    assert!(queued_title.layout().is_ellipsized());
    assert!(offers_tooltip(&queued_title));
    assert!(!offers_tooltip(&title_in(&card, "current-title")));
    // The queue's band cuts the same title at three lines, so there it does.
    ui.set_page(Page::Queue);
    settle();
    assert!(offers_tooltip(&title_in(&band, "current-title")));
    ui.set_page(Page::Board);
    ui.request(|s| s.rename(queued_id, "queued"))
        .done()
        .unwrap();
    settle();
    let title = title_in(&card, "current-title");
    assert_eq!(title.text(), long_title);
    assert_eq!(title.ellipsize(), pango::EllipsizeMode::None);
    assert!(!title.layout().is_ellipsized());
    assert!(title.layout().line_count() > 3);
    assert!(card.height() < main_of(&ui).window.height());
    let scroll = title
        .ancestor(gtk::ScrolledWindow::static_type())
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    assert!(scroll.vadjustment().upper() > scroll.vadjustment().page_size());

    // A Board hero supplies the current task, including after a promotion.
    let current = service.store().current().unwrap().id;
    assert_eq!(drag_payload(&card), Some(current));
    let queued = service.store().in_bucket(Bucket::Next).next().unwrap().id;
    ui.request(|s| s.promote(queued)).done().unwrap();
    settle();
    assert_eq!(drag_payload(&card), Some(queued));
    let side_header = section_count(&ui, Page::Board, Bucket::Side)
        .parent()
        .unwrap();
    // Dragged out of its panel the current task leaves Now empty: the task it
    // replaced waits at the front of Next, and only completing pulls from there.
    emit_drop(&side_header, drag_payload(&card).unwrap(), 0.0);
    assert_eq!(service.store().get(queued).unwrap().bucket, Bucket::Side);
    assert!(service.store().current().is_none());
    assert_eq!(
        service.store().in_bucket(Bucket::Next).next().unwrap().id,
        current
    );

    // Emptied, each says how to fill itself and refuses to start a drag.
    assert!(row_id(&card).is_none());
    assert_eq!(drag_payload(&card), None);
    for hero in [&band, &card] {
        assert!(hero.has_css_class("empty"));
        assert!(!hero.is_focusable());
    }
    assert!(has_label(&card, "empty — drop a task here"));
    assert!(has_label(&band, "empty — promote one ↑"));

    main_of(&ui).window.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}

/// GTK draws no drag feedback of its own, so the board draws it: a line where
/// the task would land, a ring on the hero, and a faded origin. None of it may
/// be left behind when the pointer moves on.
fn drag_feedback() {
    // The feedback is drawn by the stylesheet, so this half needs it installed.
    load_css();
    let dir = std::env::temp_dir().join(format!("qf-drag-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (service, _) = crate::service::Service::open_in(&dir).unwrap();
    service
        .update(|s| {
            s.add("current", Bucket::Now, None);
            for bucket in [Bucket::Next, Bucket::Later] {
                for name in ["first", "second"] {
                    s.add(name, bucket, None);
                }
            }
        })
        .unwrap();
    let app = adw::Application::builder()
        .application_id("org.queuefocus.DragTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Board);
    settle();

    let list = |bucket: Bucket| list_of(&ui, Page::Board, bucket);
    let header = |bucket: Bucket| section_count(&ui, Page::Board, bucket).parent().unwrap();
    let hero = hero_of(&ui, Page::Board);
    let next = list(Bucket::Next);
    let window = main_of(&ui).window.clone();
    board_lines_are_inset(&window, &next);
    lines_are_painted_where_reckoned(&next);
    lines_are_painted_where_reckoned(&list(Bucket::Later));
    let sides = service
        .update(|s| {
            [
                s.add("aside", Bucket::Side, None),
                s.add("beside", Bucket::Side, None),
            ]
        })
        .unwrap()
        .into_parts()
        .0;
    settle();
    lines_are_painted_where_reckoned(&list(Bucket::Side));
    service
        .update(|s| sides.iter().for_each(|id| _ = s.remove(*id)))
        .unwrap();
    settle();
    save_picture(&window, "board");
    let (first, second) = (next.row_at_index(0).unwrap(), next.row_at_index(1).unwrap());
    let band = |row: &gtk::ListBoxRow| {
        let bounds = row.compute_bounds(&next).unwrap();
        let (top, height) = (f64::from(bounds.y()), f64::from(bounds.height()));
        (top + 2.0, top + height - 2.0)
    };
    let (first_top, first_bottom) = band(&first);
    let (_, second_bottom) = band(&second);
    // The Now heading is part of the hero's panel: a task dropped there takes
    // over as current, so it is the hero that rings, not the heading or a row.
    let now_header = header(Bucket::Now);
    emit_motion(&now_header, 0.0);
    assert!(hero.has_css_class("drop-into"));
    assert!(!now_header.has_css_class("drop-into"));
    assert!(!first.has_css_class("drop-before"));
    emit_leave(&now_header);
    assert!(!hero.has_css_class("drop-into"));
    // A target's leave takes away only its own mark: the pointer can be over
    // the next target, its mark drawn, before the last one hears it left.
    emit_motion(&next, first_top);
    assert!(first.has_css_class("drop-before"));
    emit_leave(&now_header);
    assert!(
        first.has_css_class("drop-before"),
        "not the heading's to take"
    );
    emit_leave(&next);
    assert!(!first.has_css_class("drop-before"));

    // A row's top half means "in front of this one"; its bottom half means the
    // one after it. The line follows the pointer rather than piling up behind.
    emit_motion(&next, first_top);
    assert!(first.has_css_class("drop-before"));
    emit_motion(&next, first_bottom);
    assert!(!first.has_css_class("drop-before"));
    assert!(
        second.has_css_class("drop-before"),
        "a row's bottom half points at the row after it"
    );
    emit_leave(&next);
    assert!(!second.has_css_class("drop-before"));

    // Past the last row's middle there is no row left to land in front of, so
    // the line goes to the end — and so does the drop.
    emit_motion(&next, second_bottom);
    assert!(!second.has_css_class("drop-before"));
    assert!(
        next.has_css_class("drop-end"),
        "below the last row's middle is the end of the bucket"
    );
    // Over the row a drag came from there is nothing to promise: it already
    // carries the fade, and dropping on itself does nothing. Knowing which row
    // that is needs the id read while the pointer is still moving.
    assert!(
        drop_target_of(&next).is_preload(),
        "without preload, motion cannot tell which row the drag came from"
    );
    Highlight::Before.show(next.upcast_ref(), first_top, row_id(&first));
    assert!(!first.has_css_class("drop-before"));
    unmark();

    // The space under the last row is still the bucket: the line goes at the
    // end, and dropping there appends. The line is drawn on the list rather
    // than on the space, so the mark has to be cleared wherever it was last
    // put, not only on the target.
    let body = next.parent().unwrap();
    let space = find_class(&body, "board-drop-space").unwrap();
    // GTK bubbles drag motion: no ancestor of a row target may also append,
    // or its feedback would replace the insertion line after the row draws it.
    let mut ancestor = next.parent();
    while let Some(widget) = ancestor {
        let controllers = widget.observe_controllers();
        assert!(!(0..controllers.n_items()).any(|i| controllers
            .item(i)
            .is_some_and(|c| c.is::<gtk::DropTarget>())));
        ancestor = widget.parent();
    }
    assert_eq!(space.parent(), next.parent());
    emit_motion(&space, 0.0);
    assert!(next.has_css_class("drop-end"));
    emit_motion(&next, first_top);
    assert!(
        !next.has_css_class("drop-end"),
        "the end line must go when the pointer moves to a row"
    );
    assert!(first.has_css_class("drop-before"));
    emit_leave(&next);
    let later_second = list(Bucket::Later)
        .row_at_index(1)
        .and_then(|r| row_id(&r))
        .unwrap();
    let order = || {
        service
            .store()
            .in_bucket(Bucket::Next)
            .map(|t| t.id)
            .collect::<Vec<_>>()
    };
    let queued = order();
    emit_drop(&space, later_second, 0.0);
    assert_eq!(
        order(),
        [queued.as_slice(), &[later_second]].concat(),
        "a drop under the last row appends"
    );
    // And a drop lands where the line promised: a row's bottom half means
    // after that row, not in front of it. The rows above were destroyed by
    // that drop's rebuild, so this measures the list as it stands now.
    let fresh = list(Bucket::Next);
    let head = fresh.row_at_index(0).unwrap();
    let head_id = row_id(&head).unwrap();
    let head_bounds = head.compute_bounds(&fresh).unwrap();
    let head_bottom = f64::from(head_bounds.y() + head_bounds.height()) - 2.0;
    emit_drop(&fresh, later_second, head_bottom);
    assert_eq!(
        order()[..2],
        [head_id, later_second],
        "a drop in a row's bottom half lands after it, where the line was"
    );

    // The hero rings as a whole: dropping on it takes over as current.
    emit_motion(&hero, 0.0);
    assert!(hero.has_css_class("drop-into"));
    emit_leave(&hero);
    assert!(!hero.has_css_class("drop-into"));

    // Picking a row up has to picture it before fading it, or the icon under
    // the pointer — a live paintable of the same row — fades with its origin.
    let row = next.row_at_index(0).unwrap();
    let bright = |paintable: &gdk::Paintable| {
        let texture = paintable
            .clone()
            .downcast::<gdk::Texture>()
            .expect("a still picture, not a live paintable of the fading row");
        let mut pixels = vec![0u8; texture.width() as usize * texture.height() as usize * 4];
        texture.download(&mut pixels, texture.width() as usize * 4);
        pixels.iter().map(|b| u64::from(*b)).sum::<u64>()
    };
    let unfaded = bright(&still_picture(row.upcast_ref()).unwrap().upcast());
    let icon = pick_up(row.upcast_ref());
    assert!(row.has_css_class("dragging"), "the row it came from fades");
    assert_eq!(
        bright(&icon),
        unfaded,
        "the icon is the row as it was before the fade"
    );
    settle();
    assert!(
        bright(&still_picture(row.upcast_ref()).unwrap().upcast()) < unfaded,
        "and the fade is real"
    );
    // Putting it down again takes the fade and the line with it, whether or not
    // the pointer ever left a target — a drag cancelled in place emits no leave.
    emit_motion(&next, first_top);
    assert!(row.has_css_class("drop-before"));
    put_down(row.upcast_ref());
    assert!(!row.has_css_class("dragging"));
    assert!(
        !row.has_css_class("drop-before"),
        "no line outlives the drag"
    );

    // A header promises the end of its bucket, like the space under the rows.
    // An empty list is zero pixels tall, so a line drawn on it would show
    // nothing at all: with nothing in Next, both ring themselves instead.
    let next_header = header(Bucket::Next);
    emit_motion(&next_header, 0.0);
    assert!(list(Bucket::Next).has_css_class("drop-end"));
    assert!(!next_header.has_css_class("drop-into"));
    emit_leave(&next_header);
    ui.service
        .update(|s| {
            let queued: Vec<u64> = s.in_bucket(Bucket::Next).map(|t| t.id).collect();
            for id in queued {
                s.move_to(id, Bucket::Later, None);
            }
        })
        .unwrap();
    settle();
    emit_motion(&space, 0.0);
    assert!(
        space.has_css_class("drop-into"),
        "an empty target still gives feedback"
    );
    emit_leave(&space);
    emit_motion(&next_header, 0.0);
    assert!(next_header.has_css_class("drop-into"));
    emit_leave(&next_header);

    // A drop on the Now heading lands where the ring was: the task takes over,
    // and the one it replaces leads Next rather than staying in Now.
    let was_current = service.store().current().unwrap().id;
    let to_now = service.store().in_bucket(Bucket::Later).next().unwrap().id;
    emit_drop(&now_header, to_now, 0.0);
    assert_eq!(service.store().in_bucket(Bucket::Now).count(), 1);
    assert_eq!(service.store().current().unwrap().id, to_now);
    assert_eq!(
        service.store().in_bucket(Bucket::Next).next().unwrap().id,
        was_current
    );
    assert!(!hero.has_css_class("drop-into"));

    // With no current task the heading still rings the hero, and fills it.
    ui.request(|s| s.remove(to_now)).done().unwrap();
    settle();
    assert!(row_id(&hero).is_none());
    emit_motion(&now_header, 0.0);
    assert!(hero.has_css_class("drop-into"));
    emit_drop(&now_header, was_current, 0.0);
    assert_eq!(service.store().current().unwrap().id, was_current);
    assert!(!hero.has_css_class("drop-into"));

    // A rebuild while the pointer is held still over a row — another client's
    // change — puts rows under it that GTK has yet to lay out. Asked again as
    // the status changes with it, the target draws no line where the rows
    // are not; the line waits for the pointer to move, and the drop lands
    // where the pointer is.
    let later = list(Bucket::Later);
    let moving = row_id(&later.row_at_index(0).unwrap()).unwrap();
    service
        .update(|s| {
            s.add("one", Bucket::Next, None);
            s.add("two", Bucket::Next, None);
        })
        .unwrap();
    settle();
    let next = list(Bucket::Next);
    let head = next.row_at_index(0).unwrap();
    let head_bounds = head.compute_bounds(&next).unwrap();
    let head_top = f64::from(head_bounds.y()) + 2.0;
    emit_motion(&next, head_top);
    assert!(head.has_css_class("drop-before"));
    service
        .update(|s| s.add("incoming", Bucket::Next, None))
        .unwrap();
    ui.update_sync_status();
    let marked = |list: &gtk::ListBox| {
        list.has_css_class("drop-end")
            || descendants(list)
                .iter()
                .any(|w| w.has_css_class("drop-before"))
    };
    assert!(!marked(&next), "no line drawn on rows not yet laid out");
    // The rebuild forgot the promise under a pointer held still, and GTK can
    // report the pointer where it was — Wayland does, on being told there is
    // no move. It has not moved, so nothing is promised again.
    let over =
        drop_target_of(&next).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &head_top]);
    assert!(over.is_empty(), "the pointer has not moved");
    assert!(!marked(&next));
    // Moved, but over rows that have no place yet, it is offered no move
    // either: with nothing marked, nothing is promised.
    let head_top = head_top + 2.0;
    let over =
        drop_target_of(&next).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &head_top]);
    assert!(over.is_empty(), "no mark, no move");
    assert!(!marked(&next));
    // Nor is a drop let go of then taken as one at the end of the list: no
    // row is under the pointer only because none has its place yet.
    let before: Vec<u64> = service
        .store()
        .in_bucket(Bucket::Next)
        .map(|t| t.id)
        .collect();
    assert!(!drop_target_of(&next).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(moving.to_value()), &0.0f64, &head_top]
    ));
    let after: Vec<u64> = service
        .store()
        .in_bucket(Bucket::Next)
        .map(|t| t.id)
        .collect();
    assert_eq!(after, before, "refused, not appended");
    settle();
    emit_motion(&next, head_top);
    let head = next.row_at_index(0).unwrap();
    assert!(head.has_css_class("drop-before"), "the next move draws it");
    // Asked again while it still takes the drag — a status change — a
    // target keeps the line it showed, even where the rows have reflowed
    // under the pointer since: the head grown tall enough to sit under where
    // the pointer was over the next row.
    let second = next.row_at_index(1).unwrap();
    let second_top = f64::from(second.compute_bounds(&next).unwrap().y()) + 2.0;
    emit_motion(&next, second_top);
    assert!(second.has_css_class("drop-before"));
    head.set_size_request(-1, (second_top * 3.0) as i32);
    settle();
    ui.update_sync_status();
    assert!(second.has_css_class("drop-before"), "the line shown stands");
    assert!(!head.has_css_class("drop-before"));
    let second_id = row_id(&second).unwrap();
    assert!(drop_target_of(&next).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(moving.to_value()), &0.0f64, &second_top]
    ));
    settle();
    let order: Vec<u64> = service
        .store()
        .in_bucket(Bucket::Next)
        .map(|t| t.id)
        .collect();
    let at = order.iter().position(|id| *id == moving).unwrap();
    assert_eq!(order[at + 1], second_id, "and lands there");
    let head = next.row_at_index(0).unwrap();
    // After a rebuild, even once laid out, what a pointer held still is over
    // may have moved — rows grown into the space under the last one — so the
    // line after them waits for the pointer as well.
    emit_motion(&space, 0.0);
    assert!(next.has_css_class("drop-end"));
    service
        .update(|s| s.add("grows", Bucket::Next, None))
        .unwrap();
    settle();
    ui.update_sync_status();
    assert!(!next.has_css_class("drop-end"), "it waits for the pointer");
    emit_leave(&space);

    // The layout can also shift under a pointer held still without any
    // rebuild — the sync line wrapping above the lists, the window resized —
    // so GTK can let go over another row than the line was drawn by. The line
    // moved with its row, and the drop lands where the line is.
    settle();
    let rows: Vec<gtk::ListBoxRow> = (0..2).map(|i| next.row_at_index(i).unwrap()).collect();
    let top = |row: &gtk::ListBoxRow| f64::from(row.compute_bounds(&next).unwrap().y()) + 2.0;
    let (first_top, second_top) = (top(&rows[0]), top(&rows[1]));
    let second_id = row_id(&rows[1]).unwrap();
    let mover = service
        .store()
        .in_bucket(Bucket::Later)
        .next()
        .expect("a task to move")
        .id;
    emit_motion(&next, second_top);
    assert!(rows[1].has_css_class("drop-before"));
    assert!(drop_target_of(&next).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(mover.to_value()), &0.0f64, &first_top]
    ));
    settle();
    let order: Vec<u64> = service
        .store()
        .in_bucket(Bucket::Next)
        .map(|t| t.id)
        .collect();
    let at = order.iter().position(|id| *id == mover).unwrap();
    assert_eq!(
        order[at + 1],
        second_id,
        "in front of the row the line was by"
    );
    let head_id = row_id(&head).unwrap();
    emit_drop(&next, moving, head_top);
    let order: Vec<u64> = service
        .store()
        .in_bucket(Bucket::Next)
        .map(|t| t.id)
        .collect();
    assert_eq!(order[..2], [moving, head_id], "it lands where the line was");

    // A header promises the end of its bucket, but a line after rows
    // scrolled out of sight would promise it unseen: the header rings
    // instead, until the end is in view.
    service
        .update(|s| {
            for n in 0..40 {
                s.add(&format!("filler {n}"), Bucket::Next, None);
            }
        })
        .unwrap();
    settle();
    let next = list(Bucket::Next);
    let next_header = header(Bucket::Next);
    let view = next
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    view.vadjustment().set_value(0.0);
    settle();
    emit_motion(&next_header, 0.0);
    assert!(
        next_header.has_css_class("drop-into"),
        "the end is out of sight"
    );
    assert!(!next.has_css_class("drop-end"));
    emit_leave(&next_header);
    let adjustment = view.vadjustment();
    adjustment.set_value(adjustment.upper() - adjustment.page_size());
    settle();
    emit_motion(&next_header, 0.0);
    assert!(next.has_css_class("drop-end"), "in sight, the line shows");
    emit_leave(&next_header);

    // A promise holds only while its line can be seen. Scrolled out of
    // sight under the pointer, the line's row takes the promise with it, and
    // a drop let go of then is refused.
    adjustment.set_value(0.0);
    settle();
    let row_top = |row: &gtk::ListBoxRow| f64::from(row.compute_bounds(&next).unwrap().y());
    let third = next.row_at_index(2).unwrap();
    let third_top = row_top(&third) + 2.0;
    emit_motion(&next, third_top);
    assert!(third.has_css_class("drop-before"));
    adjustment.set_value(adjustment.upper() - adjustment.page_size());
    settle();
    assert!(
        !third.has_css_class("drop-before"),
        "scrolled away, withdrawn"
    );
    assert!(!drop_target_of(&next).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(mover.to_value()), &0.0f64, &third_top]
    ));
    // And none is made for a line that would be drawn out of sight.
    no_promise_past_the_edge(&next, 10);
    // But a line in sight is promised, though the hairline above it is cut
    // off, and however finely the view is scrolled.
    promise_at_the_top_edge(&next, 10, 0.0);
    promise_at_the_top_edge(&next, 10, 0.5);
    // A view shrinking under the pointer cuts a line off as surely as a
    // scroll does — here as the entry above it grows, as the sync line does
    // wrapping — and so do the rows above the line growing, pushing it past
    // the edge.
    adjustment.set_value(0.0);
    settle();
    let entry = main_of(&ui).entry.clone();
    withdrawn_when_cut_off(
        &next,
        6,
        || entry.set_size_request(-1, entry.height() + 8),
        || entry.set_size_request(-1, -1),
    );
    let grown = next.row_at_index(6).unwrap();
    withdrawn_when_cut_off(
        &next,
        6,
        || grown.set_size_request(-1, grown.height() + 20),
        || grown.set_size_request(-1, -1),
    );
    // Rows can reflow with the view's measures all left as they were: a row
    // above the line grows as one below it shrinks, and nothing scrolls.
    let below = next.row_at_index(9).unwrap();
    below.set_size_request(-1, below.height() + 20);
    settle();
    withdrawn_when_cut_off(
        &next,
        6,
        || {
            grown.set_size_request(-1, grown.height() + 20);
            below.set_size_request(-1, -1);
        },
        || grown.set_size_request(-1, -1),
    );
    // And a line still in sight keeps its promise, whatever GTK does on the
    // way to laying the rows out afresh.
    kept_through_a_clamp(&next, &next_header);
    // What the pointer itself is offered follows the promise.
    native_drag_withdrawn_when_cut_off(&ui, &next, &list(Bucket::Later));

    // Changing the page forgets what was promised on the one left, however
    // the page changed — here as the switcher changes it — and a drop let go
    // of now is refused.
    // Scrolled to the top, so that hiding the page moves no scrolling, which
    // would withdraw the promise on its own.
    adjustment.set_value(0.0);
    settle();
    emit_motion(&next_header, 0.0);
    let header_marked = || next_header.has_css_class("drop-into") || next.has_css_class("drop-end");
    assert!(header_marked());
    main_of(&ui)
        .stack()
        .set_visible_child_name(Page::Queue.name());
    settle();
    assert!(!header_marked(), "the mark went with the page");
    // The Queue page's column is padded inside its scrolling, which the
    // reckoning of what is in sight must not lose.
    no_promise_past_the_edge(&list_of(&ui, Page::Queue, Bucket::Next), 10);

    // A promise forgotten under a pointer held still is not made again until
    // it moves — not by GTK reporting it where it was, as Wayland does, nor
    // by a change of status asking the target again meanwhile.
    let queued = list_of(&ui, Page::Queue, Bucket::Next);
    let view = queued
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    view.vadjustment().set_value(0.0);
    settle();
    let row = queued.row_at_index(1).unwrap();
    let at = f64::from(row.compute_bounds(&queued).unwrap().y()) + 2.0;
    emit_motion(&queued, at);
    assert!(row.has_css_class("drop-before"));
    service
        .update(|s| s.add("resting", Bucket::Later, None))
        .unwrap();
    settle();
    let marked = || {
        descendants(&queued)
            .iter()
            .any(|w| w.has_css_class("drop-before"))
    };
    let over = drop_target_of(&queued).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &at]);
    assert!(over.is_empty() && !marked(), "reported where it rested");
    ui.update_sync_status();
    assert!(!marked(), "nor asked again by a change of status");
    emit_motion(&queued, at + 3.0);
    assert!(marked(), "moved, it promises again");
    drop_target_of(&queued).emit_by_name::<()>("leave", &[]);
    assert!(!drop_target_of(&next_header).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(mover.to_value()), &0.0f64, &0.0f64]
    ));

    main_of(&ui).window.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Enter in the window's entry, and in the quick add window's, adds where the
/// engine says: to Now while nothing is being done, whatever Settings chose,
/// and to that bucket after.
fn entries_add_to_now_while_it_is_empty() {
    let dir = std::env::temp_dir().join(format!("qf-entries-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (service, _) = crate::service::Service::open_in(&dir).unwrap();
    service.update_settings(|s| s.default_bucket = Bucket::Later);
    let app = adw::Application::builder()
        .application_id("org.queuefocus.EntryTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Queue);
    settle();
    let titles = |bucket: Bucket| -> Vec<String> {
        let store = service.store();
        store.in_bucket(bucket).map(|t| t.title.clone()).collect()
    };
    let enter = |entry: &gtk::Entry, text: &str| {
        entry.set_text(text);
        entry.emit_by_name::<()>("activate", &[]);
        settle();
    };

    let entry = main_of(&ui).entry.clone();
    enter(&entry, "first");
    assert_eq!(titles(Bucket::Now), ["first"]);
    enter(&entry, "second");
    assert_eq!(titles(Bucket::Now), ["first"]);
    assert_eq!(titles(Bucket::Later), ["second"]);
    enter(&entry, "third @next");
    assert_eq!(titles(Bucket::Next), ["third"]);

    // Now emptied by hand: the quick add window fills it the same way.
    let first = service.store().current().unwrap().id;
    ui.request(|s| s.remove(first)).done().unwrap();
    assert!(service.store().current().is_none());
    ui.quick_add_dialog();
    settle();
    let quick = ui.quick.get().unwrap().entry.clone();
    enter(&quick, "fourth @side");
    assert!(service.store().current().is_none(), "a marker is kept");
    ui.quick_add_dialog();
    settle();
    enter(&quick, "fifth");
    assert_eq!(titles(Bucket::Now), ["fifth"]);
    assert_eq!(titles(Bucket::Side), ["fourth"]);

    main_of(&ui).window.destroy();
    ui.quick.get().unwrap().window.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A change sent to the sync server is decided later, and its receipt comes
/// as an event and again in every status after. No server runs here, so the
/// window is handed the waits and receipts a shared queue would produce.
fn receipts_settle_what_the_window_sent() {
    use qf_core::sync::{Id, ReceiptOutcome, Rejection, Settlement};
    let dir = std::env::temp_dir().join(format!("qf-receipts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (service, _) = crate::service::Service::open_in(&dir).unwrap();
    service
        .update(|s| {
            s.add("current", Bucket::Now, None);
            s.add("queued", Bucket::Next, None);
        })
        .unwrap();
    let app = adw::Application::builder()
        .application_id("org.queuefocus.ReceiptTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Queue);
    settle();
    let window = main_of(&ui).window.clone();
    let alerted = |heading: &str| has_label(&window, heading);
    let received = |command: Id, outcome: ReceiptOutcome| {
        ui.settle(&Settlement { command, outcome });
        settle();
    };
    let refused = || ReceiptOutcome::Rejected {
        reason: Rejection::Conflict,
    };

    // Rebuilding replaces the rows, and the controls registered with them go
    // too: a long-lived service does not collect one per row per change.
    let registered = ui.focus_control_count();
    for _ in 0..3 {
        ui.rebuild();
    }
    assert_eq!(ui.focus_control_count(), registered);

    // An entry whose task was sent stays locked until the receipt. Then it is
    // cleared and given the keyboard back, which the lock took from it.
    let entry = main_of(&ui).entry.clone();
    entry.set_text("shared add !now");
    entry.grab_focus();
    settle();
    let command = Id::new_v4();
    ui.wait(
        command,
        Waiter::Add {
            entry: entry.clone(),
            text: entry.text().into(),
            focused: entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN),
        },
    );
    settle();
    assert!(
        GtkWindowExt::focus(&window).is_none(),
        "the lock took the keyboard"
    );
    assert!(
        !ui.submit(&entry, None),
        "a locked entry does not send again"
    );
    received(command, ReceiptOutcome::Applied { revision: 1 });
    assert!(entry.is_sensitive());
    assert_eq!(entry.text(), "");
    assert!(entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
    // The status repeats the receipt; it was told already.
    entry.set_text("typed since");
    received(command, ReceiptOutcome::Applied { revision: 1 });
    assert_eq!(entry.text(), "typed since");

    // A refused change made with a button or a key is told once.
    let command = Id::new_v4();
    ui.wait(command, Waiter::Change);
    received(command, refused());
    assert!(alerted("Shared change was not applied"));
    close_alert(&window);
    received(command, refused());
    assert!(window.visible_dialog().is_none(), "told once");
    // Over the main window, where it was made, though the quick add window
    // has come up in front since.
    ui.quick_add_dialog();
    settle();
    let quick = ui.quick.get().unwrap();
    assert!(quick.window.is_active());
    let command = Id::new_v4();
    ui.wait(command, Waiter::Change);
    received(command, refused());
    assert!(
        alerted("Shared change was not applied"),
        "over the main window"
    );
    assert!(!quick.alerting());
    close_alert(&window);
    quick.window.close();
    settle();
    // A receipt for a change sent from elsewhere is not this window's to tell.
    received(Id::new_v4(), refused());
    assert!(window.visible_dialog().is_none());
    // A warning that came with it is told all the same: it is about the
    // device's storage, whoever sent the command.
    service.announce(
        crate::service::Changes {
            tasks: false,
            settings: false,
            status: false,
        },
        qf_sync::WorkerUpdate {
            settlement: Some(Settlement {
                command: Id::new_v4(),
                outcome: ReceiptOutcome::Applied { revision: 1 },
            }),
            warnings: vec!["The receipt was saved, but not durably.".into()],
        },
    );
    settle();
    assert!(alerted("Queue Focus needs attention"));
    close_alert(&window);
    // Problems told while no window shows are each kept for one, though they
    // share a heading, and told once though told again; a window shown later
    // shows them all.
    ui.hide();
    settle();
    let heading = "Queue Focus needs attention";
    for message in [
        "The credentials were refused.",
        "Not crash-safe.",
        "The credentials were refused.",
    ] {
        ui.tell(heading, message);
    }
    ui.show(Page::Queue);
    settle();
    assert!(alerted("The credentials were refused.") && alerted("Not crash-safe."));
    close_alert(&window);
    close_alert(&window);
    assert!(window.visible_dialog().is_none(), "each told once");

    // A refused add keeps its draft, and the entry has the keyboard back by
    // the time the alert closes: a key typed then edits the draft rather than
    // reaching the window, where `d` would complete the current task.
    entry.set_text("refused add !now");
    entry.grab_focus();
    settle();
    let command = Id::new_v4();
    ui.wait(
        command,
        Waiter::Add {
            entry: entry.clone(),
            text: entry.text().into(),
            focused: true,
        },
    );
    received(command, refused());
    assert!(alerted("Shared task was not added"));
    assert_eq!(entry.text(), "refused add !now");
    close_alert(&window);
    assert!(entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));

    // With both windows open, a refusal of what the quick add window sent is
    // told over it rather than over the main window, and goes with it.
    ui.quick_add_dialog();
    settle();
    let quick = ui.quick.get().unwrap().entry.clone();
    quick.set_text("both open !now");
    let command = Id::new_v4();
    ui.wait(
        command,
        Waiter::Add {
            entry: quick.clone(),
            text: quick.text().into(),
            focused: false,
        },
    );
    received(command, refused());
    assert!(
        window.visible_dialog().is_none(),
        "not over the main window"
    );
    assert_eq!(visible_toplevels(), 3, "both windows, and the alert");
    ui.quick.get().unwrap().window.close();
    settle();
    assert_eq!(visible_toplevels(), 1, "the alert went with its window");

    // So is an add refused at once, before anything is sent: here, one that
    // cannot be saved.
    std::fs::remove_file(dir.join("tasks.json")).unwrap();
    std::fs::create_dir(dir.join("tasks.json")).unwrap();
    ui.quick_add_dialog();
    settle();
    quick.set_text("cannot be saved");
    quick.emit_by_name::<()>("activate", &[]);
    settle();
    assert!(
        window.visible_dialog().is_none(),
        "not over the main window"
    );
    assert_eq!(visible_toplevels(), 3, "both windows, and the alert");
    ui.quick.get().unwrap().window.close();
    settle();
    assert_eq!(visible_toplevels(), 1);
    std::fs::remove_dir(dir.join("tasks.json")).unwrap();

    // A refusal that comes while no window shows waits for the next one, and
    // the quick add window keeps its draft for another try.
    ui.quick_add_dialog();
    settle();
    let quick = ui.quick.get().unwrap().entry.clone();
    quick.set_text("draft !now");
    let command = Id::new_v4();
    ui.wait(
        command,
        Waiter::Add {
            entry: quick.clone(),
            text: quick.text().into(),
            focused: false,
        },
    );
    ui.hide();
    received(command, refused());
    assert_eq!(quick.text(), "draft !now");
    assert!(quick.is_sensitive());
    assert_eq!(
        ui.untold.borrow().len(),
        1,
        "kept for a window to show it in"
    );
    ui.quick_add_dialog();
    settle();
    assert!(ui.untold.borrow().is_empty(), "told once a window shows");
    // A plain window cannot hold the alert, so it is a window of its own, and
    // hiding the quick add window must not leave it behind on the desktop.
    assert!(
        visible_toplevels() > 1,
        "the quick add window and its alert"
    );
    ui.hide();
    settle();
    assert_eq!(visible_toplevels(), 0, "the alert went with the window");

    window.destroy();
    ui.quick.get().unwrap().window.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}

/// How many windows are on the desktop, alerts over a plain window included.
fn visible_toplevels() -> usize {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter(|w| w.is_visible())
        .count()
}

/// The item of an open menu that says `label`.
fn menu_item_in(popover: &gtk::Popover, label: &str) -> gtk::Button {
    descendants(popover)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| has_label(b, label))
        .unwrap_or_else(|| panic!("no {label} item"))
}

/// The menu a task's widget carries.
fn menu_in(root: &impl IsA<gtk::Widget>) -> gtk::MenuButton {
    descendants(root)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::MenuButton>().ok())
        .expect("a menu")
}

/// Over the lower half of the row a list's view cuts through at its bottom
/// edge, a drop would land before the next row, whose line reaches past the
/// edge — by one pixel, less than any border or padding a careless reckoning
/// could lose — out of sight: no move is offered and nothing is marked.
fn no_promise_past_the_edge(list: &gtk::ListBox, row: i32) {
    let view = list
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let viewport = view.child().unwrap();
    let adjustment = view.vadjustment();
    let page = adjustment.page_size();
    let bounds = |i: i32| list.row_at_index(i).unwrap().compute_bounds(list).unwrap();
    let (cut, next) = (bounds(row), bounds(row + 1));
    let next_top = f64::from(next.y());
    // The line is painted where the row's content starts, under any hairline.
    let line_top = f64::from(
        list.row_at_index(row + 1)
            .unwrap()
            .compute_point(list, &gtk::graphene::Point::zero())
            .unwrap()
            .y(),
    );
    let pointer = next_top - 10.0;
    assert!(
        pointer > f64::from(cut.y() + cut.height() / 2.0),
        "the pointer is over the cut row's lower half"
    );
    let shown = |y: f64| {
        f64::from(
            list.compute_point(&viewport, &gtk::graphene::Point::new(0.0, y as f32))
                .unwrap()
                .y(),
        )
    };
    // Scroll so the next row's line reaches one pixel past the bottom edge.
    adjustment.set_value(adjustment.value() + shown(line_top) - (page - 1.0));
    settle();
    assert_eq!(
        shown(line_top) + 2.0,
        page + 1.0,
        "the line reaches a pixel past the edge"
    );
    assert!(
        shown(pointer) < page,
        "the pointer is over what can be seen"
    );
    let over = drop_target_of(list).emit_by_name::<gdk::DragAction>("motion", &[&0.0f64, &pointer]);
    assert!(over.is_empty(), "the line would be out of sight");
    assert!(
        !list.has_css_class("drop-end")
            && descendants(list)
                .iter()
                .all(|w| !w.has_css_class("drop-before")),
        "and nothing is marked"
    );
    drop_target_of(list).emit_by_name::<()>("leave", &[]);
}

/// Close the alert the window is showing, as its button would.
fn close_alert(window: &adw::ApplicationWindow) {
    window
        .visible_dialog()
        .expect("an alert is showing")
        .force_close();
    settle();
}

/// Every task carries a menu, built when it opens: a rebuild makes one button
/// a task, not a popover of nine, and the menu offers what can be done then.
fn menus_are_built_when_they_open() {
    let dir = std::env::temp_dir().join(format!("qf-menus-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (service, _) = crate::service::Service::open_in(&dir).unwrap();
    let queued = service
        .update(|s| {
            s.add("current", Bucket::Now, None);
            s.add("queued", Bucket::Next, None)
        })
        .unwrap()
        .value;
    let app = adw::Application::builder()
        .application_id("org.queuefocus.MenuTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Queue);
    settle();
    let row = ui.row_for(queued).unwrap();
    let menu = menu_in(&row);
    assert!(menu.popover().is_none(), "nothing is built until it opens");
    menu.popup();
    settle();
    let popover = menu.popover().expect("built as it opened");
    // "Make current" follows the sync status for as long as the menu is open.
    let make_current = menu_item_in(&popover, "Make current");
    assert!(make_current.is_sensitive());
    ui.set_focus_controls_enabled(false);
    assert!(!make_current.is_sensitive());
    ui.set_focus_controls_enabled(true);
    assert!(make_current.is_sensitive());
    assert!(has_label(&popover, "Move to Later"));
    assert!(
        !has_label(&popover, "Move to Next"),
        "it is in Next already"
    );
    menu.popdown();
    settle();
    // Each opening registers its item again; the ones gone with the menus
    // they were in are not kept.
    let registered = ui.focus_control_count();
    for _ in 0..5 {
        menu.popup();
        settle();
        menu.popdown();
        settle();
    }
    assert!(ui.focus_control_count() <= registered + 2);
    // The current task is current already. Completing, moving or deleting it
    // changes Now, and is held back with Done; its tag and title are not.
    let hero_menu = menu_in(&hero_of(&ui, Page::Queue));
    hero_menu.popup();
    settle();
    let popover = hero_menu.popover().unwrap();
    assert!(!has_label(&popover, "Make current"));
    ui.set_focus_controls_enabled(false);
    for held in [
        "Done",
        "Move to Next",
        "Move to Later",
        "Move to Side",
        "Delete",
    ] {
        assert!(!menu_item_in(&popover, held).is_sensitive(), "{held}");
    }
    for free in ["Cycle tag", "Rename…"] {
        assert!(menu_item_in(&popover, free).is_sensitive(), "{free}");
    }
    ui.set_focus_controls_enabled(true);
    assert!(menu_item_in(&popover, "Done").is_sensitive());
    // An item runs once its popover has closed.
    menu_item_in(&popover, "Done").emit_clicked();
    settle();
    assert!(!popover.is_visible());
    assert_eq!(service.store().current().unwrap().id, queued);

    // A rename that changes nothing takes its editor down all the same.
    ui.begin_rename(queued);
    settle();
    let editor = find_class(&hero_of(&ui, Page::Queue), "rename-entry")
        .and_downcast::<gtk::Entry>()
        .expect("the title is an editor");
    editor.emit_by_name::<()>("activate", &[]);
    settle();
    assert!(ui.rename.borrow().is_none());
    assert!(editor.root().is_none(), "the editor is gone");
    assert!(find_class(&hero_of(&ui, Page::Queue), "current-title").is_some());

    let editor_in_hero =
        || find_class(&hero_of(&ui, Page::Queue), "rename-entry").and_downcast::<gtk::Entry>();
    // Another client's change can redraw the rows while a title is typed:
    // the rename goes on in the editor that replaces the old one, with what
    // was typed and the keyboard.
    ui.begin_rename(queued);
    settle();
    editor_in_hero().unwrap().set_text("half typed");
    ui.rebuild();
    settle();
    assert!(ui.rename.borrow().is_some(), "the rename goes on");
    let editor = editor_in_hero().expect("a new editor");
    assert_eq!(editor.text(), "half typed");
    assert!(editor.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
    // And between Enter and the request it sends, a redraw cannot take the
    // rename back. The title changes, and the keyboard stays on the task.
    editor.set_text("renamed");
    editor.emit_by_name::<()>("activate", &[]);
    ui.rebuild();
    assert!(
        editor_in_hero().is_none(),
        "Enter ended the rename: the redraw draws the title, not an editor"
    );
    settle();
    assert_eq!(service.store().get(queued).unwrap().title, "renamed");
    assert!(ui.rename.borrow().is_none());
    assert!(editor_in_hero().is_none());
    assert_eq!(ui.focused_row().as_ref().and_then(row_id), Some(queued));

    // The last drawing is let go of outside the borrow that replaces it: a
    // widget finalized with it may read what replaced it.
    let timer = find_class(&hero_of(&ui, Page::Queue), "timer").unwrap();
    let read = Rc::new(Cell::new(None));
    let (seen, weak) = (read.clone(), Rc::downgrade(&ui));
    let _ = timer.add_weak_ref_notify_local(move || {
        seen.set(weak.upgrade().map(|ui| ui.rendered.try_borrow().is_ok()));
    });
    drop(timer);
    ui.rebuild();
    settle();
    assert_eq!(read.get(), Some(true), "finalized, and could read");

    // A task added from the quick add window while it shows an alert leaves
    // the window, emptied, for the alert to be read: a warning about that
    // very add would otherwise go with it unread.
    ui.hide();
    ui.quick_add_dialog();
    settle();
    ui.tell("Something to read", "The quick add window shows this.");
    settle();
    let quick = ui.quick.get().unwrap();
    assert!(quick.alerting());
    quick.entry.set_text("added while alerting");
    quick.entry.emit_by_name::<()>("activate", &[]);
    settle();
    assert!(service
        .store()
        .tasks
        .iter()
        .any(|t| t.title == "added while alerting"));
    assert!(quick.window.is_visible(), "it stays for the alert");
    assert_eq!(quick.entry.text(), "", "the added draft goes");
    assert!(quick.alerting());
    ui.hide();
    settle();
    assert!(!quick.alerting());
    assert_eq!(visible_toplevels(), 0);
    quick.window.destroy();

    main_of(&ui).window.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A sync server on a free local port, run in process as qf-sync's tests run
/// one, with this device's queue made the shared one.
struct SyncServer {
    dir: std::path::PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SyncServer {
    /// Start a server and set the device directory `device` up as the first
    /// device, its queue seeded with `tasks`.
    fn start(tasks: &qf_core::Store) -> (SyncServer, std::path::PathBuf) {
        use qf_sync_server::Database;
        let dir = std::env::temp_dir().join(format!("qf-shared-{}", Id::new_v4()));
        let mut database = Database::create(&dir.join("server/queue.db")).unwrap();
        let enrolled = database.enroll("GNOME").unwrap();
        let http = Database::open(&dir.join("server/queue.db")).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    axum::serve(listener, qf_sync_server::router(http))
                        .with_graceful_shutdown(async {
                            let _ = stopped.await;
                        })
                        .await
                        .unwrap();
                });
        });
        let device = dir.join("device");
        qf_core::save(&device.join("tasks.json"), tasks).unwrap();
        let config = qf_sync::Config {
            version: qf_core::sync::PROTOCOL_VERSION,
            device: enrolled.device,
            token: enrolled.token,
            url: format!("http://{address}"),
            allow_loopback_http: true,
        };
        qf_sync::setup::setup(&device, config, qf_sync::setup::Mode::Initialize).unwrap();
        let server = SyncServer {
            dir,
            stop: Some(stop),
            thread: Some(thread),
        };
        (server, device)
    }
}

impl Drop for SyncServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// On its own main loop the service takes in each of the server's replies as
/// it comes. Edits made offline go out as fast as the server answers, not
/// one a second, and the lists are not drawn again for receipts that change
/// nothing in them.
fn a_long_journal_goes_out_without_waiting_for_the_tick() {
    const EDITS: usize = 25;
    let (server, device) = SyncServer::start(&qf_core::Store::new());
    let (service, _) = crate::service::Service::open_in(&device).unwrap();
    // Made one after the other, as here nothing is taken in meanwhile.
    for n in 0..EDITS {
        assert!(service
            .request(|e| e.add(&format!("edit {n}"), Some(Bucket::Later)))
            .unwrap()
            .applied()
            .is_some());
    }
    let pending = || service.engine().sync_status().unwrap().pending;
    assert!(pending() >= EDITS - 1, "{}", pending());
    let drawn = Rc::new(Cell::new(0));
    let count = drawn.clone();
    service.on_change(move || count.set(count.get() + 1));

    let started = std::time::Instant::now();
    service.run_on_main_loop();
    let context = glib::MainContext::default();
    while pending() > 0 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(EDITS as u64 / 2),
            "{} still to go",
            pending()
        );
        context.iteration(true);
    }
    assert_eq!(drawn.get(), 0, "nothing in the lists changed");
    assert_eq!(service.store().tasks.len(), EDITS);
    drop((service, server));
}

/// The window against a real shared queue. A drop into Now and an add to it
/// are sent, not done: GTK is told the drop was taken, the entry is locked,
/// and nothing moves until the server's receipt, which settles each once.
fn a_shared_queue_takes_drops_and_adds_the_server_decides() {
    let mut seed = qf_core::Store::new();
    seed.add("current", Bucket::Now, None);
    let queued = seed.add("queued", Bucket::Next, None);
    let other = seed.add("other", Bucket::Next, None);
    let (server, device) = SyncServer::start(&seed);
    let (service, _) = crate::service::Service::open_in(&device).unwrap();
    let app = adw::Application::builder()
        .application_id("org.queuefocus.SharedTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let ui = ui_for(app, &service);
    ui.show(Page::Queue);
    settle();
    let window = main_of(&ui).window.clone();
    // The service's own second does not run here: each turn of this loop is
    // one, exchanging with the server through the worker.
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            service.request(|_| ());
            let context = glib::MainContext::default();
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let current = || service.store().current().map(|t| t.title.clone());
    let focus_available = || {
        service
            .engine()
            .sync_status()
            .is_some_and(|s| s.focus_available)
    };
    until("a fresh view of the server", &focus_available);

    // Dropped on the banner, a task is sent to take over. The drop is taken —
    // GTK animates nothing back — and the queue waits for the server.
    // Another task's menu is open the while, offering to make it current.
    let menu = menu_in(&ui.row_for(other).unwrap());
    menu.popup();
    settle();
    let make_current = menu_item_in(&menu.popover().unwrap(), "Make current");
    assert!(make_current.is_sensitive());
    let hero = hero_of(&ui, Page::Queue);
    emit_motion(&hero, 0.0);
    assert!(drop_target_of(&hero).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(queued.to_value()), &0.0f64, &0.0f64]
    ));
    assert_eq!(current().as_deref(), Some("current"), "nothing moves yet");
    assert_eq!(ui.waits.borrow().len(), 1);
    // One change to Now at a time: the open menu stops offering another,
    // and the current task's, opened now, offers none.
    assert!(!make_current.is_sensitive());
    menu.popdown();
    let hero_menu = menu_in(&hero);
    hero_menu.popup();
    settle();
    let popover = hero_menu.popover().unwrap();
    assert!(!menu_item_in(&popover, "Done").is_sensitive());
    assert!(menu_item_in(&popover, "Cycle tag").is_sensitive());
    hero_menu.popdown();
    // Nor does the panel promise or take another drop, sending nothing and
    // telling no refusal; a drop between queues is a queue edit, and is
    // taken at once.
    let hero_target = drop_target_of(&hero);
    for signal in ["enter", "motion"] {
        let over = hero_target.emit_by_name::<gdk::DragAction>(signal, &[&0.0f64, &0.0f64]);
        assert!(over.is_empty(), "{signal}: the pointer says it cannot land");
    }
    assert!(!hero.has_css_class("drop-into"));
    assert!(!hero_target.emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(other.to_value()), &0.0f64, &0.0f64]
    ));
    assert_eq!(ui.waits.borrow().len(), 1, "nothing more was sent");
    assert!(window.visible_dialog().is_none(), "nor refused");
    let side = section_count(&ui, Page::Queue, Bucket::Side)
        .parent()
        .unwrap();
    emit_motion(&side, 0.0);
    assert!(drop_target_of(&side).emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(other.to_value()), &0.0f64, &0.0f64]
    ));
    assert_eq!(service.store().get(other).unwrap().bucket, Bucket::Side);
    until("the promotion's receipt", &|| {
        current().as_deref() == Some("queued")
    });
    until("the receipt settled", &|| ui.waits.borrow().len() == 0);

    // A receipt can be in the status before its wait begins. The wait reads
    // the status at once, so the entry it locks is given straight back.
    let early = service
        .engine()
        .sync_status()
        .and_then(|s| s.last_focus_settlement.clone())
        .expect("the status keeps the last receipt")
        .command;
    let entry = main_of(&ui).entry.clone();
    entry.set_text("early");
    ui.wait(
        early,
        Waiter::Add {
            entry: entry.clone(),
            text: "early".into(),
            focused: false,
        },
    );
    assert!(
        entry.is_sensitive(),
        "a receipt in hand does not leave it locked"
    );

    assert_eq!(ui.waits.borrow().len(), 0);
    assert_eq!(entry.text(), "", "an applied add clears what it sent");
    assert!(
        window.visible_dialog().is_none(),
        "an applied change is not told"
    );

    // A drag held still over the panel stops promising it can land there as
    // soon as a change to Now is on its way, without waiting for the pointer.
    until("a fresh view", &focus_available);
    // The pointer comes in and is held still: entering promises as moving does.
    let hero_target = drop_target_of(&hero);
    let entered = hero_target.emit_by_name::<gdk::DragAction>("enter", &[&0.0f64, &0.0f64]);
    assert_eq!(entered, gdk::DragAction::MOVE);
    assert!(hero.has_css_class("drop-into"));
    ui.request(|s| s.toggle_pause());
    assert!(
        !hero.has_css_class("drop-into"),
        "the promise is taken back"
    );
    until("the pause's receipt", &|| ui.waits.borrow().len() == 0);
    // The receipt paused the task and so rebuilt the rows: what a pointer
    // held still is over may have moved, so nothing is promised until it
    // moves; then it is, the view fresh again.
    assert!(!hero.has_css_class("drop-into"));
    until("a fresh view after the pause", &focus_available);
    emit_motion(&hero, 0.0);
    assert!(!hero.has_css_class("drop-into"), "where it rested, not yet");
    emit_motion(&hero, 4.0);
    assert!(hero.has_css_class("drop-into"), "moved, it is");
    hero_target.emit_by_name::<()>("leave", &[]);
    assert!(!hero.has_css_class("drop-into"));

    // A receipt that comes with a warning about saving it: the warning is
    // told first, over the quick add window in front of the main one, and
    // the window, its task added, stays for it. The event settles the add:
    // the status, which changes a moment before in the same exchange and
    // names the same command, settles nothing then.
    ui.quick_add_dialog();
    settle();
    let quick = ui.quick.get().unwrap();
    let last = service
        .engine()
        .sync_status()
        .and_then(|s| s.last_focus_settlement.clone())
        .unwrap();
    quick.entry.set_text("warned");
    ui.waits.borrow_mut().wait(
        last.command,
        Waiter::Add {
            entry: quick.entry.clone(),
            text: "warned".into(),
            focused: false,
        },
    );
    lock(&quick.entry);
    service.announce(
        crate::service::Changes {
            tasks: false,
            settings: false,
            status: true,
        },
        qf_sync::WorkerUpdate {
            settlement: Some(last),
            warnings: vec!["The receipt was saved, but not durably.".into()],
        },
    );
    settle();
    assert!(
        window.visible_dialog().is_none(),
        "not over the main window"
    );
    assert!(quick.alerting(), "over the quick add window");
    assert!(quick.window.is_visible(), "which stays for it");
    assert_eq!(quick.entry.text(), "", "its task added");
    assert_eq!(ui.waits.borrow().len(), 0);
    quick.window.close();
    settle();
    assert_eq!(visible_toplevels(), 1);
    // With both windows shown, an alert goes over the one the user is in.
    ui.quick_add_dialog();
    settle();
    activate(&window);
    assert!(window.is_active() && !quick.window.is_active());
    ui.tell("Something to read", "Over the window the user is in.");
    settle();
    assert!(window.visible_dialog().is_some(), "over the main window");
    assert!(!quick.alerting());
    close_alert(&window);
    quick.window.close();
    settle();
    assert_eq!(visible_toplevels(), 1);

    // A receipt whose event never came is found in the status as it
    // changes, and settled once the exchange that changed it is done.
    let last = service
        .engine()
        .sync_status()
        .and_then(|s| s.last_focus_settlement.clone())
        .unwrap();
    entry.set_text("missed");
    ui.waits.borrow_mut().wait(
        last.command,
        Waiter::Add {
            entry: entry.clone(),
            text: "missed".into(),
            focused: false,
        },
    );
    lock(&entry);
    service.announce(
        crate::service::Changes {
            tasks: false,
            settings: false,
            status: true,
        },
        qf_sync::WorkerUpdate::default(),
    );
    assert!(
        !entry.is_sensitive(),
        "settled after the exchange, not in it"
    );
    settle();
    assert!(entry.is_sensitive());
    assert_eq!(entry.text(), "");
    assert_eq!(ui.waits.borrow().len(), 0);

    // An add to Now locks its entry until the receipt, then clears it and
    // gives it the keyboard back.
    until("a fresh view again", &focus_available);
    entry.set_text("shared add !now");
    entry.grab_focus();
    settle();
    entry.emit_by_name::<()>("activate", &[]);
    assert!(!entry.is_sensitive(), "locked while the server decides");
    assert_eq!(entry.text(), "shared add !now");
    until("the add's receipt", &|| {
        current().as_deref() == Some("shared add")
    });
    until("the entry given back", &|| entry.is_sensitive());
    assert_eq!(entry.text(), "");
    assert!(entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
    assert!(window.visible_dialog().is_none());

    window.destroy();
    drop(ui);
    drop(service);
    drop(server);
}
