//! Run with `make test-ui`: a real GTK window on a private X display.
use super::*;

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

fn emit_drop(widget: &impl IsA<gtk::Widget>, id: u64, y: f64) {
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
    receipts_settle_what_the_window_sent();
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

fn widget_picture(widget: &impl IsA<gtk::Widget>) -> gdk::Texture {
    let widget = widget.as_ref();
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(widget)).snapshot(
        &snapshot,
        widget.width() as f64,
        widget.height() as f64,
    );
    // Keep widget coordinates fixed: shadow/gradient drawing bounds can change.
    let viewport =
        gtk::graphene::Rect::new(0.0, 0.0, widget.width() as f32, widget.height() as f32);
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

fn title_in(root: &impl IsA<gtk::Widget>, class: &str) -> gtk::Label {
    find_class(root, class)
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap()
}

fn hero_of(ui: &Rc<Ui>, page: Page) -> gtk::Box {
    ui.heroes
        .borrow()
        .iter()
        .find(|h| h.page == page)
        .unwrap()
        .root
        .clone()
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
    let ui = Ui::new(app, service.clone());
    ui.show(Page::Queue);
    settle();
    // Inspect GTK's actual row order, independently of Placement::visible.
    let rendered_ids = || {
        let mut ids = Vec::new();
        let page = ui.current_page();
        // Both pages lead with a hero holding the current task.
        ids.extend(
            ui.heroes
                .borrow()
                .iter()
                .find(|h| h.page == page)
                .and_then(|h| row_id(&h.root)),
        );
        for list in ui.lists.borrow().iter().filter(|l| l.page == page) {
            if list.style == RowStyle::Later
                && !ui.later.borrow().as_ref().unwrap().0.reveals_child()
            {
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
    let section = |page: Page, bucket: Bucket| {
        ui.sections
            .borrow()
            .iter()
            .find(|s| s.page == page && s.bucket == bucket)
            .unwrap()
            .count
            .clone()
    };
    let list_of = |page: Page, bucket: Bucket| {
        ui.lists
            .borrow()
            .iter()
            .find(|l| l.page == page && l.bucket == bucket)
            .unwrap()
            .list
            .clone()
    };
    assert_eq!(rendered_ids(), [current, side, queued, next]);
    assert_eq!(section(Page::Queue, Bucket::Next).text(), "2");
    // Now holds one task and the hero shows it: neither page lists the bucket.
    assert!(ui.lists.borrow().iter().all(|l| l.bucket != Bucket::Now));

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
    ui.set_later_open(true);
    settle();
    assert_eq!(rendered_ids(), [current, side, next, later, queued]);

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
    assert!(ui
        .sections
        .borrow()
        .iter()
        .find(|s| s.page == Page::Board && s.bucket == Bucket::Now)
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
    ui.win.borrow().as_ref().unwrap().destroy();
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
    let ui = Ui::new(app, service.clone());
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
    assert!(card.height() < ui.win.borrow().as_ref().unwrap().height());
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
    let side_header = ui
        .sections
        .borrow()
        .iter()
        .find(|s| s.page == Page::Board && s.bucket == Bucket::Side)
        .unwrap()
        .count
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

    ui.win.borrow().as_ref().unwrap().destroy();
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
    let ui = Ui::new(app, service.clone());
    ui.show(Page::Board);
    settle();

    let list = |bucket: Bucket| {
        ui.lists
            .borrow()
            .iter()
            .find(|l| l.page == Page::Board && l.bucket == bucket)
            .unwrap()
            .list
            .clone()
    };
    let header = |bucket: Bucket| {
        ui.sections
            .borrow()
            .iter()
            .find(|s| s.page == Page::Board && s.bucket == bucket)
            .unwrap()
            .count
            .parent()
            .unwrap()
    };
    let hero = hero_of(&ui, Page::Board);
    let next = list(Bucket::Next);
    let window = ui.win.borrow().as_ref().unwrap().clone();
    board_lines_are_inset(&window, &next);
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

    ui.win.borrow().as_ref().unwrap().destroy();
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
    let ui = Ui::new(app, service.clone());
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

    let entry = ui.entry.borrow().clone().unwrap();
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
    let quick = ui.quick.borrow().as_ref().unwrap().1.clone();
    enter(&quick, "fourth @side");
    assert!(service.store().current().is_none(), "a marker is kept");
    ui.quick_add_dialog();
    settle();
    enter(&quick, "fifth");
    assert_eq!(titles(Bucket::Now), ["fifth"]);
    assert_eq!(titles(Bucket::Side), ["fourth"]);

    ui.win.borrow().as_ref().unwrap().destroy();
    ui.quick.borrow().as_ref().unwrap().0.destroy();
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
    let ui = Ui::new(app, service.clone());
    ui.show(Page::Queue);
    settle();
    let window = ui.win.borrow().as_ref().unwrap().clone();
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
    let registered = ui.focus_controls.borrow().len();
    for _ in 0..3 {
        ui.rebuild();
    }
    assert_eq!(ui.focus_controls.borrow().len(), registered);

    // An entry whose task was sent stays locked until the receipt. Then it is
    // cleared and given the keyboard back, which the lock took from it.
    let entry = ui.entry.borrow().clone().unwrap();
    entry.set_text("shared add !now");
    entry.grab_focus();
    settle();
    let command = Id::new_v4();
    ui.waits.borrow_mut().wait(
        command,
        Waiter::Add {
            entry: entry.clone(),
            text: entry.text().into(),
            focused: entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN),
        },
    );
    lock(&entry);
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
    ui.waits.borrow_mut().wait(command, Waiter::Change);
    received(command, refused());
    assert!(alerted("Shared change was not applied"));
    // A receipt for a change sent from elsewhere is not this window's to tell.
    received(Id::new_v4(), refused());

    // A refusal that comes while no window shows waits for the next one, and
    // the quick add window keeps its draft for another try.
    ui.quick_add_dialog();
    settle();
    let quick = ui.quick.borrow().as_ref().unwrap().1.clone();
    quick.set_text("draft !now");
    let command = Id::new_v4();
    ui.waits.borrow_mut().wait(
        command,
        Waiter::Add {
            entry: quick.clone(),
            text: quick.text().into(),
            focused: false,
        },
    );
    lock(&quick);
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

    window.destroy();
    ui.quick.borrow().as_ref().unwrap().0.destroy();
    std::fs::remove_dir_all(dir).unwrap();
}
