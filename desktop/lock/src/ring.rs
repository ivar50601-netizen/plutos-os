//! What rings, on the lock screen: what it is
//! and when. Never its name, which this program doesn't ask for.

use std::rc::Weak;

use gtk4::glib;
use pikko_bridge::RingingView;
use pikko_ringer::client::{self, Told};

use crate::Lock;

/// Shows what the ringer says, from now on. The lock works the same without one.
pub fn follow(lock: Weak<Lock>) {
    let (tx, rx) = async_channel::unbounded::<RingingView>();
    client::follow("pikko-lock", move |told| {
        let view = match told {
            Told::Here => return true,
            Told::Says(view) => view,
            Told::Gone => RingingView::default(),
        };
        tx.try_send(view).is_ok()
    });
    glib::MainContext::default().spawn_local(async move {
        while let Ok(view) = rx.recv().await {
            let Some(lock) = lock.upgrade() else { return };
            lock.show_ringing(view);
        }
    });
}
