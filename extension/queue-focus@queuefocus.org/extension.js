// Queue Focus — the current task in GNOME's top bar, talking to the
// queue-focus service over D-Bus.
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {FocusCommands} from './focus.js';
import {Indicator} from './indicator.js';

// gschema key → what to do when pressed.
const KEYBINDINGS = {
    'toggle-queue': indicator => indicator.showView('toggle'),
    'quick-add': indicator => indicator.showView('add'),
    'show-board': indicator => indicator.showView('board'),
    'complete-current': indicator => indicator.completeCurrent(),
};

export default class QueueFocusExtension extends Extension {
    enable() {
        // Kept from one enabling to the next: locking the screen disables
        // the extension, and the changes sent before it still wait.
        this._focus ??= new FocusCommands();
        this._indicator = new Indicator(this._focus);
        // Beside Activities, where a title can grow. The panel gives its left
        // box only the room up to the clock, so a long title is cut there by
        // the panel itself; in the centre it would push the clock about with
        // every task and have to be measured against both sides.
        Main.panel.addToStatusArea(this.uuid, this._indicator, 1, 'left');

        // Global shortcuts, configurable via the extension's gsettings schema.
        this._settings = this.getSettings();
        for (const [name, action] of Object.entries(KEYBINDINGS)) {
            Main.wm.addKeybinding(name, this._settings,
                Meta.KeyBindingFlags.IGNORE_AUTOREPEAT,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
                () => {
                    if (this._indicator) action(this._indicator);
                });
        }
    }

    disable() {
        for (const name of Object.keys(KEYBINDINGS)) Main.wm.removeKeybinding(name);
        this._settings = null;
        this._indicator?.destroy();
        this._indicator = null;
    }
}
