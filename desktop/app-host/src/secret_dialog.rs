//! The one native secret prompt: a modal GTK window with a
//! `gtk::PasswordEntry` (its peek icon is the show-text toggle) and two
//! buttons, drawn by `pikko-app` and never by a web page. What is typed goes
//! from the entry into a [`Secret`] (or a `SecretString`) and nowhere else: it
//! is never written to a log, a bridge message, an event or a reply, and the
//! entry's own copy is cleared the moment it has been read.
//!
//! Two ways to ask: [`ask`] (Settings: awaited, Save/Cancel) and
//! [`ask_blocking`] (Files' network folders: answers inside a GVfs callback,
//! so it runs its own loop, with a user name and a Remember box). Both build
//! the same window.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{Ordering, compiler_fence};
use std::task::{Context, Poll, Waker};

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use pikko_ipc::SecretString;

/// A secret the person typed, with the user name and "Remember" they chose
/// (Files). It has no `Debug`, `Display`, `Clone` or `Serialize` (so it can't
/// be printed, copied around or sent anywhere by accident), and its memory is
/// zeroed when it is dropped.
pub struct Secret {
    bytes: Vec<u8>,
    user: Option<String>,
    remember: bool,
}

impl Secret {
    pub fn new(password: &str, user: Option<String>, remember: bool) -> Secret {
        Secret {
            bytes: password.as_bytes().to_vec(),
            user,
            remember,
        }
    }

    /// The text, for the call that stores it and nothing else.
    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }

    /// The user name the person confirmed or typed (not secret).
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    /// Whether the person ticked "Remember" (gvfs keeps it in the keyring).
    pub fn remember(&self) -> bool {
        self.remember
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for b in self.bytes.iter_mut() {
            // Volatile, so the writes are not optimised away.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        compiler_fence(Ordering::SeqCst);
    }
}

/// What the prompt shows.
pub struct Spec<'a> {
    pub title: &'a str,
    /// A sentence above the field (plain text, never markup).
    pub message: Option<&'a str>,
    /// What the field is for: its placeholder and its accessible name, and
    /// the line above it when there is no message.
    pub field_label: &'a str,
    /// Show a user name field, filled with this.
    pub user: Option<&'a str>,
    /// Show "Remember this password".
    pub remember: bool,
    /// The default button, `Save` or `Connect`.
    pub accept: &'a str,
}

struct Form {
    window: gtk4::Window,
    entry: gtk4::PasswordEntry,
    user: Option<gtk4::Entry>,
    remember: Option<gtk4::CheckButton>,
    accept: gtk4::Button,
    cancel: gtk4::Button,
}

fn build(parent: Option<&gtk4::Window>, spec: &Spec<'_>) -> Form {
    let window = gtk4::Window::builder()
        .title(spec.title)
        .modal(true)
        .resizable(false)
        .default_width(380)
        .build();
    window.set_transient_for(parent);

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    body.set_margin_top(20);
    body.set_margin_bottom(20);
    body.set_margin_start(20);
    body.set_margin_end(20);

    let line = spec.message.unwrap_or(spec.field_label);
    let label = gtk4::Label::new(Some(line));
    label.set_wrap(true);
    label.set_xalign(0.0);
    body.append(&label);

    let user = spec.user.map(|u| {
        let e = gtk4::Entry::new();
        e.set_placeholder_text(Some("User name"));
        e.set_text(u);
        body.append(&e);
        e
    });

    let entry = gtk4::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    entry.set_activates_default(true);
    entry.set_placeholder_text(Some(spec.field_label));
    entry.update_property(&[gtk4::accessible::Property::Label(spec.field_label)]);
    body.append(&entry);

    let remember = spec.remember.then(|| {
        let c = gtk4::CheckButton::with_label("Remember this password");
        body.append(&c);
        c
    });

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label("Cancel");
    let accept = gtk4::Button::with_label(spec.accept);
    accept.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&accept);
    body.append(&buttons);

    window.set_child(Some(&body));
    window.set_default_widget(Some(&accept));
    Form {
        window,
        entry,
        user,
        remember,
        accept,
        cancel,
    }
}

/// Connects the buttons, Enter, Esc and the window's close box so that
/// `done` is called exactly once: with the secret, or `None` for Cancel.
fn wire(form: &Form, done: Rc<dyn Fn(Option<Secret>)>) {
    let once = Rc::new(std::cell::Cell::new(false));
    let finish = {
        let window = form.window.clone();
        Rc::new(move |secret: Option<Secret>| {
            if !once.replace(true) {
                window.set_visible(false);
                done(secret);
            }
        })
    };
    {
        let finish = finish.clone();
        form.cancel.connect_clicked(move |_| finish(None));
    }
    {
        let finish = finish.clone();
        let entry = form.entry.clone();
        let user = form.user.clone();
        let remember = form.remember.clone();
        form.accept.connect_clicked(move |_| {
            let text = entry.text();
            if text.is_empty() {
                // Nothing typed: stay open rather than send an empty one.
                entry.grab_focus();
                return;
            }
            let u = user
                .as_ref()
                .map(|u| u.text().to_string())
                .filter(|u| !u.is_empty());
            let secret = Secret::new(
                text.as_str(),
                u,
                remember.as_ref().is_some_and(|r| r.is_active()),
            );
            // The widget's own copy is cleared as soon as it is read.
            entry.set_text("");
            finish(Some(secret));
        });
    }
    {
        let finish = finish.clone();
        form.window.connect_close_request(move |_| {
            finish(None);
            glib::Propagation::Stop
        });
    }
    {
        let keys = gtk4::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                finish(None);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        form.window.add_controller(keys);
    }
}

/// The answer, once it comes.
struct Slot {
    value: Option<Option<Secret>>,
    waker: Option<Waker>,
}

struct Answer(Rc<RefCell<Slot>>);

impl Future for Answer {
    type Output = Option<Secret>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut slot = self.0.borrow_mut();
        match slot.value.take() {
            Some(v) => Poll::Ready(v),
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// Asks for a secret in a modal window above `parent`: **Save** or
/// **Cancel**. `None`: cancelled (or the window was closed). The text is
/// cleared from the widget right after it is read, and the answer's memory is
/// wiped when it is dropped.
pub async fn ask(parent: &gtk4::Window, title: &str, field_label: &str) -> Option<SecretString> {
    ask_with(parent, title, field_label, "Save").await
}

/// [`ask`] with other words on the button that accepts (a framework app's
/// `AppCtx::ask_secret`: Messages' "Sign in").
pub async fn ask_with(
    parent: &gtk4::Window,
    title: &str,
    field_label: &str,
    accept: &str,
) -> Option<SecretString> {
    let form = build(
        Some(parent),
        &Spec {
            title,
            message: None,
            field_label,
            user: None,
            remember: false,
            accept,
        },
    );
    let slot = Rc::new(RefCell::new(Slot {
        value: None,
        waker: None,
    }));
    {
        let slot = slot.clone();
        wire(
            &form,
            Rc::new(move |secret: Option<Secret>| {
                let waker = {
                    let mut s = slot.borrow_mut();
                    s.value = Some(secret);
                    s.waker.take()
                };
                if let Some(w) = waker {
                    w.wake();
                }
            }),
        );
    }
    form.window.present();
    form.entry.grab_focus();
    let secret = Answer(slot).await;
    form.entry.set_text("");
    form.window.destroy();
    secret.map(|s| SecretString::new(s.expose()))
}

/// [`ask`] for a caller that cannot await (a GVfs callback): the prompt runs
/// its own loop until it is answered, and the rest of the app keeps drawing
/// while it does. `None`: cancelled.
pub fn ask_blocking(parent: Option<&gtk4::Window>, spec: &Spec<'_>) -> Option<Secret> {
    let form = build(parent, spec);
    // None while open; Some(None) cancelled; Some(Some(secret)) answered.
    let answer: Rc<RefCell<Option<Option<Secret>>>> = Rc::new(RefCell::new(None));
    let main_loop = glib::MainLoop::new(None, false);
    {
        let answer = answer.clone();
        let main_loop = main_loop.clone();
        wire(
            &form,
            Rc::new(move |secret: Option<Secret>| {
                *answer.borrow_mut() = Some(secret);
                main_loop.quit();
            }),
        );
    }
    form.window.present();
    form.entry.grab_focus();
    main_loop.run();
    form.entry.set_text("");
    form.window.destroy();
    answer.borrow_mut().take().flatten()
}

/// What the password-change window returns: the three fields as typed. They
/// are wiped when dropped, and there is no way to print them.
pub struct PasswordFields {
    pub current: SecretString,
    pub new: SecretString,
    pub repeat: SecretString,
}

/// The native three-field password window (current, new, repeat), drawn by
/// `pikko-app` and never by a web page. Each field is a `gtk::PasswordEntry`
/// (its peek icon is the show-text toggle). Change, Enter, Cancel, Esc and the
/// close box all end it exactly once; the entries' own copies are cleared as
/// soon as they are read. `None`: cancelled.
pub async fn ask_password_change(parent: &gtk4::Window) -> Option<PasswordFields> {
    let window = gtk4::Window::builder()
        .title("Change password")
        .modal(true)
        .resizable(false)
        .default_width(380)
        .build();
    window.set_transient_for(Some(parent));

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    body.set_margin_top(20);
    body.set_margin_bottom(20);
    body.set_margin_start(20);
    body.set_margin_end(20);
    let intro = gtk4::Label::new(Some("Type your current password, then the new one twice."));
    intro.set_wrap(true);
    intro.set_xalign(0.0);
    body.append(&intro);

    let field = |label: &str| {
        let e = gtk4::PasswordEntry::new();
        e.set_show_peek_icon(true);
        e.set_placeholder_text(Some(label));
        e.update_property(&[gtk4::accessible::Property::Label(label)]);
        body.append(&e);
        e
    };
    let current = field("Current password");
    let new = field("New password");
    let repeat = field("Repeat new password");
    repeat.set_activates_default(true);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label("Cancel");
    let accept = gtk4::Button::with_label("Change password");
    accept.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&accept);
    body.append(&buttons);
    window.set_child(Some(&body));
    window.set_default_widget(Some(&accept));

    let (tx, rx) = tokio::sync::oneshot::channel::<Option<PasswordFields>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let finish = {
        let window = window.clone();
        Rc::new(move |fields: Option<PasswordFields>| {
            if let Some(tx) = tx.borrow_mut().take() {
                window.set_visible(false);
                let _ = tx.send(fields);
            }
        })
    };
    {
        let finish = finish.clone();
        cancel.connect_clicked(move |_| finish(None));
    }
    {
        let finish = finish.clone();
        let (c, n, r) = (current.clone(), new.clone(), repeat.clone());
        accept.connect_clicked(move |_| {
            // An empty field stays open rather than send an empty one.
            for e in [&c, &n, &r] {
                if e.text().is_empty() {
                    e.grab_focus();
                    return;
                }
            }
            let fields = PasswordFields {
                current: SecretString::new(c.text().as_str()),
                new: SecretString::new(n.text().as_str()),
                repeat: SecretString::new(r.text().as_str()),
            };
            for e in [&c, &n, &r] {
                e.set_text("");
            }
            finish(Some(fields));
        });
    }
    {
        let finish = finish.clone();
        window.connect_close_request(move |_| {
            finish(None);
            glib::Propagation::Stop
        });
    }
    {
        let keys = gtk4::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                finish(None);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);
    }

    window.present();
    current.grab_focus();
    let answer = rx.await.ok().flatten();
    for e in [&current, &new, &repeat] {
        e.set_text("");
    }
    window.destroy();
    answer
}

/// What the connector window returns: the server's address and, when one
/// was typed, the token the service gave. The token is wiped when dropped.
pub struct ConnectorFields {
    pub address: String,
    pub token: Option<SecretString>,
}

/// The native "Add a server by address" window (For developers, SPEC-0033):
/// the address in an ordinary entry, a token in a `gtk::PasswordEntry`,
/// drawn by `pikko-app` and never by a web page. Add, Enter, Cancel, Esc and
/// the close box all end it exactly once; the token entry's own copy is
/// cleared as soon as it is read. `None`: cancelled.
pub async fn ask_connector(parent: &gtk4::Window) -> Option<ConnectorFields> {
    let window = gtk4::Window::builder()
        .title("Add a server by address")
        .modal(true)
        .resizable(false)
        .default_width(420)
        .build();
    window.set_transient_for(Some(parent));

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    body.set_margin_top(20);
    body.set_margin_bottom(20);
    body.set_margin_start(20);
    body.set_margin_end(20);
    let intro = gtk4::Label::new(Some(
        "The address of a remote MCP server. Plutos hasn't checked it: add only one you trust. \
         It may only read until you allow changes, and each use asks you first.",
    ));
    intro.set_wrap(true);
    intro.set_xalign(0.0);
    body.append(&intro);

    let address = gtk4::Entry::new();
    address.set_placeholder_text(Some("https://"));
    address.set_input_purpose(gtk4::InputPurpose::Url);
    address.update_property(&[gtk4::accessible::Property::Label("Server address")]);
    body.append(&address);
    let token = gtk4::PasswordEntry::new();
    token.set_show_peek_icon(true);
    token.set_activates_default(true);
    token.set_placeholder_text(Some("Token (if the service gave you one)"));
    token.update_property(&[gtk4::accessible::Property::Label("Token")]);
    body.append(&token);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label("Cancel");
    let accept = gtk4::Button::with_label("Add");
    accept.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&accept);
    body.append(&buttons);
    window.set_child(Some(&body));
    window.set_default_widget(Some(&accept));

    let (tx, rx) = tokio::sync::oneshot::channel::<Option<ConnectorFields>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let finish = {
        let window = window.clone();
        Rc::new(move |fields: Option<ConnectorFields>| {
            if let Some(tx) = tx.borrow_mut().take() {
                window.set_visible(false);
                let _ = tx.send(fields);
            }
        })
    };
    {
        let finish = finish.clone();
        cancel.connect_clicked(move |_| finish(None));
    }
    {
        let finish = finish.clone();
        let (a, t) = (address.clone(), token.clone());
        accept.connect_clicked(move |_| {
            // No address: stay open rather than send an empty one.
            if a.text().trim().is_empty() {
                a.grab_focus();
                return;
            }
            let typed = t.text();
            let fields = ConnectorFields {
                address: a.text().trim().to_owned(),
                token: (!typed.is_empty()).then(|| SecretString::new(typed.as_str())),
            };
            t.set_text("");
            finish(Some(fields));
        });
    }
    {
        let finish = finish.clone();
        window.connect_close_request(move |_| {
            finish(None);
            glib::Propagation::Stop
        });
    }
    {
        let keys = gtk4::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                finish(None);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);
    }

    window.present();
    address.grab_focus();
    let answer = rx.await.ok().flatten();
    token.set_text("");
    window.destroy();
    answer
}
