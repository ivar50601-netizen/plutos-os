//! The practice mail server (tests/support/practice.rs) as a program, for
//! the rig's test of Mail (desktop/apps/mail/tests/t_mail.sh). Never
//! packaged.
//!
//!   mail_practice_server USER PASSWORD OUT
//!
//! Prints `ready imap=<port> smtp=<port>` once both listen, then, as mails
//! come in over SMTP or APPEND, writes OUT afresh: one JSON object with
//! `taken` (each mail SMTP took: from, to, data) and `sent` (the Sent
//! folder's mails, as text).

#[path = "../tests/support/practice.rs"]
mod practice;

use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [user, pass, out] = args.as_slice() else {
        eprintln!("usage: mail_practice_server USER PASSWORD OUT");
        std::process::exit(2);
    };
    let p = practice::Practice::start(user, pass);
    println!("ready imap={} smtp={}", p.imap_port, p.smtp_port);
    let mut last = String::new();
    loop {
        let now = {
            let s = p.state.lock().unwrap();
            let taken: Vec<_> = s
                .taken
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "from": t.from,
                        "to": t.to,
                        "data": String::from_utf8_lossy(&t.data),
                    })
                })
                .collect();
            let sent: Vec<_> = s
                .folder("Sent")
                .mails
                .iter()
                .map(|m| String::from_utf8_lossy(&m.raw).into_owned())
                .collect();
            serde_json::json!({ "taken": taken, "sent": sent, "logins": s.logins }).to_string()
        };
        if now != last {
            let tmp = format!("{out}.new");
            if std::fs::write(&tmp, &now).is_ok() && std::fs::rename(&tmp, out).is_ok() {
                last = now;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
