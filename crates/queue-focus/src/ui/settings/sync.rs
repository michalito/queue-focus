//! The Sync card: how sync stands, a way to retry and to export a recovery
//! copy, and the changes the server refused, for the user to review.
use super::settings_card;
use crate::ui::Ui;
use adw::prelude::*;
use gtk::gio;
use qf_core::sync::{ConnectionState, Id, RecoveryChange};
use qf_core::Submitted;
use std::cell::RefCell;
use std::rc::Rc;

impl Ui {
    pub(super) fn sync_settings_card(self: &Rc<Self>, column: &gtk::Box) {
        let enabled = self.service.engine().sync_status().is_some();
        let card = settings_card(
            column,
            "Sync",
            Some(if enabled {
                "Now and the timer are shared. Queue edits can be saved offline."
            } else {
                "Not configured. Quit Queue Focus and use qf-sync to preview and join your \
                 private server. Each device needs its own enrollment."
            }),
        );
        if !enabled {
            return;
        }
        card.append(&self.sync_label());
        let actions = gtk::Box::builder()
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(8)
            .margin_bottom(8)
            .build();
        let retry = gtk::Button::with_label("Retry connection");
        let this = self.clone();
        retry.connect_clicked(move |_| {
            this.report(this.service.retry_sync().map(Submitted::Applied), None);
        });
        actions.append(&retry);
        let export = gtk::Button::with_label("Export recovery copy…");
        let this = self.clone();
        export.connect_clicked(move |_| this.export_recovery());
        actions.append(&export);
        card.append(&actions);
        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(12)
            .build();
        card.append(&list);

        // What the list last showed, so a status change that leaves the
        // refused changes as they were does not replace focused controls.
        let shown: RefCell<Option<(Vec<RecoveryChange>, bool)>> = RefCell::new(None);
        let update = {
            // A service listener: the service outlives every window.
            let this = Rc::downgrade(self);
            let (list, retry) = (list.downgrade(), retry.downgrade());
            move || {
                let (Some(ui), Some(list), Some(retry)) =
                    (this.upgrade(), list.upgrade(), retry.upgrade())
                else {
                    return;
                };
                let state = ui.service.engine().sync_status().map(|s| s.state);
                retry.set_sensitive(state.is_some_and(|state| {
                    !matches!(
                        state,
                        ConnectionState::Recovery | ConnectionState::Durability
                    )
                }));
                let changes = ui.service.engine().sync_recovery();
                let quarantined = state == Some(ConnectionState::Recovery);
                let now = (changes, quarantined);
                if shown.borrow().as_ref() == Some(&now) {
                    return;
                }
                while let Some(child) = list.first_child() {
                    list.remove(&child);
                }
                for item in &now.0 {
                    ui.recovery_row(&list, item, quarantined);
                }
                *shown.borrow_mut() = Some(now);
            }
        };
        update();
        self.service.on_status_change(update);
    }

    fn recovery_row(self: &Rc<Self>, list: &gtk::Box, item: &RecoveryChange, quarantined: bool) {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        let text = gtk::Label::builder()
            .label(format!(
                "{}\n{} · {}\nThis change was not applied.",
                item.title, item.attempt, item.reason
            ))
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .build();
        row.append(&text);
        let actions = gtk::Box::builder().spacing(8).build();
        let copy = gtk::Button::with_label("Copy change");
        let copy_text = item.copy_text.clone();
        copy.connect_clicked(move |button| button.clipboard().set_text(&copy_text));
        actions.append(&copy);
        let dismiss = gtk::Button::with_label("Dismiss…");
        dismiss.set_sensitive(!quarantined);
        let (this, command) = (self.clone(), item.command.clone());
        dismiss.connect_clicked(move |_| this.confirm_dismissal(&command));
        actions.append(&dismiss);
        row.append(&actions);
        list.append(&row);
    }

    /// Dismissing throws the record of a refused change away, so ask first.
    fn confirm_dismissal(self: &Rc<Self>, command: &str) {
        let dialog = adw::AlertDialog::new(
            Some("Dismiss this rejected change?"),
            Some(
                "This removes the local recovery record. Copy or export it first if you \
                 still need it. The shared queue and pending commands stay intact.",
            ),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("dismiss", "Dismiss saved change");
        dialog.set_response_appearance("dismiss", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let (this, command) = (self.clone(), command.to_owned());
        dialog.connect_response(Some("dismiss"), move |_, _| {
            this.request(|e| e.dismiss_sync_recovery(&command).map(Submitted::Applied));
        });
        dialog.present(self.visible_window().as_ref());
    }

    fn export_recovery(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("Choose where to save a recovery copy")
            .accept_label("Export here")
            .build();
        let this = self.clone();
        dialog.select_folder(
            self.visible_window().as_ref(),
            None::<&gio::Cancellable>,
            move |result| match result {
                Ok(folder) => {
                    let Some(parent) = folder.path() else {
                        this.alert(
                            "Choose a local folder",
                            "Recovery copies must be saved on the local filesystem.",
                        );
                        return;
                    };
                    let destination = parent.join(format!("Queue Focus Recovery {}", Id::new_v4()));
                    match this.service.export_sync(&destination) {
                        Ok(()) => {
                            this.tell(
                                "Recovery copy exported",
                                &format!(
                                    "Saved to {}. The active installation is unchanged. \
                                     Pending and rejected changes are recorded separately.",
                                    destination.display()
                                ),
                            );
                        }
                        Err(error) => {
                            this.alert("Could not export recovery copy", &error.to_string())
                        }
                    }
                }
                Err(error)
                    if error.matches(gtk::DialogError::Dismissed)
                        || error.matches(gtk::DialogError::Cancelled) => {}
                Err(error) => this.alert("Could not choose a folder", &error.to_string()),
            },
        );
    }
}
