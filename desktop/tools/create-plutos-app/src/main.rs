//! `create-plutos-app <name> [--page-only] [--outside <folder> --id <id>]
//! [--title <words>] [--root <repo>]`: writes a new app's folder. See
//! [`create_plutos_app::USAGE`].

use std::path::Path;
use std::process::ExitCode;

use pikko_ipc::{app_rights, pap_rights};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // desktop/tools/create-plutos-app, three levels below the repository.
    let default_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let known = create_plutos_app::Known {
        builtin: pap_rights::BUILTIN_APPS,
        namespaces: app_rights::APP_NAMESPACES,
        legacy_commands: &pikko_app_bridge::LEGACY_COMMANDS,
    };
    let code = create_plutos_app::cli(
        &args,
        &default_root,
        &known,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
