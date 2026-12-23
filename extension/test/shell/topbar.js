// The top bar as a user finds it: by what is drawn, where, and what it says.
// Nothing here knows how the extension is put together.
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export const UUID = 'queue-focus@queuefocus.org';

/**
 * Every actor under `root` that can be seen, in the order they are drawn.
 * `faint` takes in what is there but transparent, as the actions of a Side
 * card are until the pointer is on it.
 */
function* shown(root, faint = false) {
    for (const child of root.get_children()) {
        if (!child.visible || (child.opacity === 0 && !faint)) continue;
        yield child;
        yield* shown(child, faint);
    }
}

/** What is shown under `root` with a style class. */
export function styled(root, styleClass) {
    return [...shown(root)].filter(a => a.has_style_class_name?.(styleClass));
}

const labelsIn = root => [...shown(root)].filter(a => a instanceof St.Label);
const buttonsIn = (root, faint) => [...shown(root, faint)].filter(a => a instanceof St.Button);

export class TopBar {
    /** The panel button, or null while the extension is off. */
    get button() { return Main.panel.statusArea[UUID] ?? null; }

    // ---- the panel ---------------------------------------------------------

    get titleLabel() { return styled(this.button, 'qf-label')[0]; }
    get title() { return this.button ? this.titleLabel.text : null; }
    get dot() { return styled(this.button, 'qf-dot')[0]; }
    get pill() { return styled(this.button, 'qf-pill')[0] ?? null; }
    get clock() { return this.pill?.child.text ?? null; }

    // ---- the menu ----------------------------------------------------------

    get menu() { return this.button.menu.actor; }
    get isOpen() { return this.button.menu.isOpen; }
    open() { this.button.menu.open(); }
    close() { this.button.menu.close(); }

    _one(styleClass) { return styled(this.menu, styleClass)[0] ?? null; }

    get entry() { return this._one('qf-entry'); }
    get draft() { return this.entry.get_text(); }
    get locked() { return !this.entry.clutter_text.editable; }

    /** Type over the draft, and press Enter if asked. */
    write(draft, {enter = false} = {}) {
        this.entry.set_text(draft);
        if (enter) this.enter();
    }

    enter() { this.entry.clutter_text.emit('activate'); }

    get card() { return this._one('qf-card'); }
    get cardTitle() { return this._one('qf-card-title')?.text ?? null; }
    get cardClock() { return this._one('qf-card-clock')?.text ?? null; }
    get done() { return this._one('qf-primary'); }
    get pause() { return this._labelled(/(Pause|Resume)$/); }
    get start() { return this._labelled(/^Start the service$/); }
    get undo() { return this._one('qf-undo-btn'); }
    get undoText() { return this._one('qf-undo-text')?.text ?? null; }
    get syncLine() { return this._one('qf-sync-status')?.text ?? null; }

    view(name) { return this._labelled(new RegExp(`^${name}$`)); }

    _labelled(pattern) { return buttonsIn(this.menu).find(b => pattern.test(b.label)) ?? null; }

    /** The titles of the Side cards, in order. */
    get side() { return styled(this.menu, 'qf-side-title').map(l => l.text); }

    /** A Side card and its two buttons, by the task's title. */
    sideCard(title) {
        const card = styled(this.menu, 'qf-side-card').find(c => labelsIn(c).some(l => l.text === title));
        if (!card) return null;
        const [promote, done] = ['Make current', 'Done']
            .map(name => buttonsIn(card, true).find(b => b.accessible_name === name));
        return {card, promote, done, actions: done.get_parent()};
    }

    /** The menu's labels in capitals, its headings. */
    get headings() { return labelsIn(this.menu).map(l => l.text).filter(t => /^[A-Z ]{2,}$/.test(t)); }

    /** Every task title the menu shows, for the ways they are cut. */
    get titleLabels() {
        return ['qf-card-title', 'qf-side-title', 'qf-undo-text'].flatMap(c => styled(this.menu, c));
    }

    /** Whether a control can be seen and takes the pointer. */
    usable(control) { return control.reactive && control.mapped && control.get_paint_opacity() === 255; }

    // ---- notifications and flashes -------------------------------------------

    /** The extension's own notifications with this title, or this body. */
    notices(title) {
        return Main.messageTray.getSources().flatMap(source => source.notifications)
            .filter(n => n.title === title || n.body === title);
    }

    get flash() { return styled(Main.uiGroup, 'qf-flash-card')[0] ?? null; }
}
