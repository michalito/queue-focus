// Notifications from the extension's own source in the message tray.
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';

export class Notices {
    constructor(title, iconName) {
        this._look = {title, iconName};
        this._source = null;
    }

    /**
     * Show a transient banner. `action` is `{label, activate}`. The notice
     * returned can be dismissed whenever what it says is over: the user or
     * the shell may have taken the banner down first, and touching it then
     * would be an error.
     */
    show(title, body = null, action = null) {
        if (!this._source) {
            // The tray drops a source with its last notification.
            this._source = new MessageTray.Source(this._look);
            this._source.connect('destroy', () => { this._source = null; });
            Main.messageTray.add(this._source);
        }
        let notification = new MessageTray.Notification({
            source: this._source, title, body, isTransient: true,
        });
        notification.connect('destroy', () => { notification = null; });
        if (action) notification.addAction(action.label, action.activate);
        this._source.addNotification(notification);
        return {dismiss: () => notification?.destroy()};
    }

    destroy() { this._source?.destroy(); }
}
