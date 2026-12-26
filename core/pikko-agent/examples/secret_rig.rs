//! The Linux secret store (`KeyringStore`) from the command line, for the
//! cc-test `secret_store` (desktop/docker/cc-tests/t_secret_store.sh), which
//! runs it against a throwaway gnome-keyring:
//!   secret_rig set NAME      the value comes on stdin (never an argument)
//!   secret_rig get NAME      prints the value; exit 3 when there is none
//!   secret_rig delete NAME
//! A failure prints the store's error on stderr and exits 1.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use pikko_agent::secrets::{KeyringStore, SecretStore};
    use std::io::Read;
    use std::process::ExitCode;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [verb, name] = args.as_slice() else {
        eprintln!("usage: secret_rig set|get|delete NAME");
        return ExitCode::from(2);
    };
    let store = KeyringStore;
    let done = match verb.as_str() {
        "set" => {
            let mut value = String::new();
            if std::io::stdin().read_to_string(&mut value).is_err() {
                eprintln!("I couldn't read the value");
                return ExitCode::from(2);
            }
            store.set(name, value.trim_end_matches('\n'))
        }
        "get" => {
            return match store.get(name) {
                Some(v) => {
                    print!("{v}");
                    ExitCode::SUCCESS
                }
                None => ExitCode::from(3),
            };
        }
        "delete" => store.delete(name),
        _ => {
            eprintln!("usage: secret_rig set|get|delete NAME");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("secret_rig is for Linux's keyring only");
    std::process::exit(2);
}
