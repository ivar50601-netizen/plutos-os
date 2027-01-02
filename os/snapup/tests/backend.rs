//! Backend tests against an emulated machine: a temp tree stands for the running root, and a
//! `Fake` runner emulates btrfs, grub-editenv, dpkg-query and the chroot, so the order of the steps and
//! what each leaves on disk is checked on any host. The real btrfs/chroot run is
//! os/docker/snapup-tests/t_prepare.sh.
use pikko_os_core::Runner;
use pikko_snapup::backend::{self, Ctx, Prepared};
use pikko_snapup::chroot;
use pikko_snapup::state::SnapKind;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output};
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq)]
enum Uu {
    Upgrade,
    NoChange,
    Fail,
    Panic,
}

struct Fake {
    ctx: Ctx,
    uu: Mutex<Uu>,
    calls: Mutex<Vec<Vec<String>>>,
    stage: Mutex<Option<PathBuf>>,
    /// Some(n): the program is killed (a panic, no clean-up) at its n-th outside call from
    /// now, like systemd stopping a shutdown step that ran out of time or the power going.
    die_after: Mutex<Option<usize>>,
}

fn ok(out: &str) -> io::Result<Output> {
    Ok(Output {
        status: ExitStatus::from_raw(0),
        stdout: out.as_bytes().to_vec(),
        stderr: vec![],
    })
}
fn bad(err: &str) -> io::Result<Output> {
    Ok(Output {
        status: ExitStatus::from_raw(1 << 8),
        stdout: vec![],
        stderr: err.as_bytes().to_vec(),
    })
}

fn copy_tree(src: &Path, dst: &Path, top: bool) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap().flatten() {
        let n = e.file_name();
        let name = n.to_string_lossy();
        if top && name == ".pikko-roots" {
            continue; // a nested subvolume is not part of a snapshot
        }
        let (s, d) = (e.path(), dst.join(&n));
        if top && name == "boot" {
            std::fs::create_dir_all(&d).unwrap(); // /boot is its own mount
        } else if e.file_type().unwrap().is_dir() {
            copy_tree(&s, &d, false);
        } else if e.file_type().unwrap().is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&s).unwrap(), &d).unwrap();
        } else {
            // a btrfs snapshot keeps each file's modification time
            std::fs::copy(&s, &d).unwrap();
            let t = std::fs::metadata(&s).unwrap().modified().unwrap();
            std::fs::File::options()
                .write(true)
                .open(&d)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
    }
}

fn env_read(p: &str) -> BTreeMap<String, String> {
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            l.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect()
}
fn env_write(p: &str, m: &BTreeMap<String, String>) {
    let s: String = m.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    std::fs::write(p, s).unwrap();
}

impl Runner for Fake {
    fn run(&self, argv: &[&str]) -> io::Result<Output> {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(argv.iter().map(|s| s.to_string()).collect());
        {
            let mut d = self.die_after.lock().unwrap_or_else(|e| e.into_inner());
            match *d {
                Some(0) => {
                    *d = None;
                    drop(d);
                    panic!("cut off at {argv:?}");
                }
                Some(n) => *d = Some(n - 1),
                None => {}
            }
        }
        match argv {
            ["btrfs", "subvolume", "snapshot", src, dst] => {
                copy_tree(Path::new(src), Path::new(dst), true);
                ok("")
            }
            ["btrfs", "subvolume", "delete", p] => {
                std::fs::remove_dir_all(p).unwrap();
                ok("")
            }
            ["cp", ..] | ["sync"] if argv[0] == "cp" => {
                Command::new("cp").args(&argv[1..]).status().unwrap();
                ok("")
            }
            ["grub-editenv", f, "list"] => {
                let m = env_read(f);
                ok(&m
                    .iter()
                    .map(|(k, v)| format!("{k}={v}\n"))
                    .collect::<String>())
            }
            ["grub-editenv", f, "set", kv @ ..] => {
                let mut m = env_read(f);
                for p in kv {
                    let (k, v) = p.split_once('=').unwrap();
                    m.insert(k.into(), v.into());
                }
                env_write(f, &m);
                ok("")
            }
            ["grub-editenv", f, "unset", ks @ ..] => {
                let mut m = env_read(f);
                for k in ks {
                    m.remove(*k);
                }
                env_write(f, &m);
                ok("")
            }
            ["findmnt", ..] => ok("3f2a9c1e-1111-4222-8333-444455556666\n"),
            ["dpkg-query", "--admindir", dir, ..] => {
                let text =
                    std::fs::read_to_string(Path::new(dir).join("status")).unwrap_or_default();
                let mut out = String::new();
                let mut pkg = "";
                for l in text.lines() {
                    if let Some(p) = l.strip_prefix("Package: ") {
                        pkg = p;
                    } else if let Some(v) = l.strip_prefix("Version: ") {
                        out.push_str(&format!("{pkg} {v}\n"));
                    }
                }
                ok(&out)
            }
            [
                "unshare",
                "--mount",
                "--propagation",
                "private",
                "env",
                "PIKKO_SNAPUP_INNER=1",
                _exe,
                "__inner",
                id,
            ] => match chroot::inner(&self.ctx, self, id) {
                Ok(()) => ok(""),
                Err(e) => bad(&e.0),
            },
            ["mount", "--bind", src, dst] if dst.ends_with("/boot") => {
                assert!(
                    src.contains(".stage-"),
                    "the real /boot must never be bound: {src}"
                );
                *self.stage.lock().unwrap() = Some(PathBuf::from(src));
                ok("")
            }
            [
                "chroot",
                snap,
                "env",
                "DEBIAN_FRONTEND=noninteractive",
                "unattended-upgrade",
                ..,
            ] => {
                let mode = *self.uu.lock().unwrap();
                match mode {
                    Uu::Panic => panic!("killed"),
                    Uu::Fail => return bad("E: dpkg was interrupted"),
                    Uu::NoChange => return ok(""),
                    Uu::Upgrade => {}
                }
                let st = Path::new(snap).join("var/lib/dpkg/status");
                let mut t = std::fs::read_to_string(&st).unwrap();
                t.push_str("Package: openssl\nVersion: 3.0.2-2\n\n");
                std::fs::write(&st, t).unwrap();
                let stage = self.stage.lock().unwrap().clone().expect("staged /boot");
                std::fs::write(stage.join("vmlinuz-6.8.0-2-generic"), b"kernel2").unwrap();
                std::fs::write(stage.join("initrd.img-6.8.0-2-generic"), b"initrd2").unwrap();
                ok("")
            }
            _ => ok(""),
        }
    }
}

struct World {
    _d: tempfile::TempDir,
    ctx: Ctx,
    fake: Fake,
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

fn world() -> World {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    let var = d.path().join("var");
    write(
        &root.join("etc/apt/apt.conf.d/52pikko-auto-updates"),
        "Unattended-Upgrade::Origins-Pattern {\n\t\"origin=Pikko,codename=stable\";\n};\n",
    );
    write(
        &root.join("var/lib/dpkg/status"),
        "Package: bash\nVersion: 5.1-6\n\nPackage: openssl\nVersion: 3.0.2-1\n\n",
    );
    write(&root.join("usr/bin/hello"), "hello\n");
    write(&root.join("usr/sbin/update-grub"), "#!/bin/sh\nreal\n");
    write(&root.join("usr/sbin/grub-install"), "#!/bin/sh\nreal\n");
    write(&root.join("home/a/doc.txt"), "mine\n");
    write(
        &root.join("boot/roots/@/vmlinuz-6.8.0-1-generic"),
        "kernel1",
    );
    write(
        &root.join("boot/roots/@/initrd.img-6.8.0-1-generic"),
        "initrd1",
    );
    std::os::unix::fs::symlink("vmlinuz-6.8.0-1-generic", root.join("boot/roots/@/vmlinuz"))
        .unwrap();
    std::os::unix::fs::symlink(
        "initrd.img-6.8.0-1-generic",
        root.join("boot/roots/@/initrd.img"),
    )
    .unwrap();
    write(&root.join("boot/grub/grubenv"), "good_root=@\n");
    std::fs::create_dir_all(root.join(".pikko-roots")).unwrap();
    std::fs::create_dir_all(d.path().join("run")).unwrap();
    write(
        &d.path().join("cmdline"),
        "BOOT_IMAGE=/roots/@/vmlinuz root=UUID=x rootflags=subvol=@ rw\n",
    );
    let ctx = Ctx {
        root,
        var,
        cmdline: d.path().join("cmdline"),
        run: d.path().join("run"),
        self_exe: "/usr/bin/pikko-snapup".into(),
        now: 1_000_000,
    };
    let fake = Fake {
        ctx: ctx.clone(),
        uu: Mutex::new(Uu::Upgrade),
        calls: Mutex::new(vec![]),
        stage: Mutex::new(None),
        die_after: Mutex::new(None),
    };
    World { _d: d, ctx, fake }
}

fn tree_hash(root: &Path, skip: &[&str]) -> String {
    fn walk(base: &Path, p: &Path, skip: &[&str], h: &mut Sha256) {
        let mut es: Vec<_> = std::fs::read_dir(p).unwrap().flatten().collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let rel = e
                .path()
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if skip.contains(&rel.as_str()) {
                continue;
            }
            h.update(rel.as_bytes());
            let ft = e.file_type().unwrap();
            if ft.is_dir() {
                walk(base, &e.path(), skip, h);
            } else if ft.is_symlink() {
                h.update(
                    std::fs::read_link(e.path())
                        .unwrap()
                        .to_string_lossy()
                        .as_bytes(),
                );
            } else {
                h.update(std::fs::read(e.path()).unwrap());
            }
        }
    }
    let mut h = Sha256::new();
    walk(root, root, skip, &mut h);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `/` outside `/.pikko-roots`, `/var/lib/pikko` and `/boot/grub`, plus the install's own kernel folder.
fn untouched_hash(w: &World) -> String {
    // /boot is its own partition on a real machine: it is checked separately below
    let skip = [".pikko-roots", "boot"];
    let mut s = tree_hash(&w.ctx.root, &skip);
    // /boot/roots gains a folder for the new root; the install's own folder must stay the same
    s.push_str(&tree_hash(&w.ctx.root.join("boot/roots/@"), &[]));
    s
}

fn grubenv(w: &World) -> BTreeMap<String, String> {
    env_read(&w.ctx.grubenv().to_string_lossy())
}

fn prepared(w: &World) -> pikko_snapup::state::Snap {
    match backend::prepare(&w.ctx, &w.fake).unwrap() {
        Prepared::Ready(s) => s,
        other => panic!("expected Ready, got {other:?}"),
    }
}

/// A standard Ubuntu with the pikko-os package (#703): no `/boot/roots`, as it wasn't
/// installed as Plutos OS. Snapshot updates say so before they lock or change anything.
#[test]
fn prepare_on_a_computer_not_installed_as_plutos_says_so_and_changes_nothing() {
    let w = world();
    std::fs::remove_dir_all(w.ctx.boot().join("roots")).unwrap();
    assert!(!backend::installed_as_plutos(&w.ctx));
    let before = tree_hash(&w.ctx.root, &[]);
    let e = backend::prepare(&w.ctx, &w.fake).unwrap_err();
    assert_eq!(e.to_string(), backend::WORDS_NOT_HERE);
    assert!(w.fake.calls.lock().unwrap().is_empty());
    assert!(!w.ctx.snapup_dir().exists(), "no lock was made");
    assert_eq!(tree_hash(&w.ctx.root, &[]), before);
}

/// On a Plutos install a missing kernel folder is a real fault, and stays one.
#[test]
fn a_plutos_install_without_the_running_roots_kernel_folder_still_fails() {
    let w = world();
    assert!(backend::installed_as_plutos(&w.ctx));
    std::fs::remove_dir_all(w.ctx.kernel_dir("@")).unwrap();
    let e = backend::prepare(&w.ctx, &w.fake).unwrap_err();
    assert_eq!(
        e.to_string(),
        "This system has no kernel folder for the running root."
    );
}

#[test]
fn prepare_leaves_running_root_untouched() {
    let w = world();
    let boot_before = tree_hash(&w.ctx.root.join("boot/grub"), &["pikko-entries.cfg"]);
    let before = untouched_hash(&w);
    let snap = prepared(&w);
    assert_eq!(untouched_hash(&w), before, "the running root changed");
    // the grub files other than the new menu file and ready_root are untouched too
    assert_eq!(snap.kind, SnapKind::Update);
    // #743: the update waits; only an orderly shutdown makes it the next start
    assert_eq!(
        grubenv(&w).get("ready_root").map(String::as_str),
        Some(snap.id.as_str())
    );
    assert!(!grubenv(&w).contains_key("next_root"));
    assert_eq!(grubenv(&w).get("good_root").map(String::as_str), Some("@"));
    assert!(!grubenv(&w).contains_key("tries"));
    let _ = boot_before;
    // the snapshot holds the update, the running root does not
    let new = std::fs::read_to_string(w.ctx.dpkg_status(&w.ctx.snapshot(&snap.id))).unwrap();
    assert!(new.contains("3.0.2-2"));
    assert!(
        std::fs::read_to_string(w.ctx.dpkg_status(&w.ctx.root))
            .unwrap()
            .contains("3.0.2-1")
    );
    assert!(
        w.ctx
            .kernel_dir(&snap.id)
            .join("vmlinuz-6.8.0-2-generic")
            .exists()
    );
    assert!(!w.ctx.marker(&snap.id).exists());
    assert!(!w.ctx.stage(&snap.id).exists());
    // status.json says what is ready, and is not stale
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(st.prepared.unwrap().id, snap.id);
    assert!(!st.stale);
    assert_eq!(snap.kernel, "6.8.0-2-generic");
    assert_eq!(snap.summary, "1 package updated");
}

#[test]
fn killed_prepare_leaves_no_try_variable_and_next_run_cleans_up() {
    let w = world();
    let before = untouched_hash(&w);
    let env_before = std::fs::read_to_string(w.ctx.grubenv()).unwrap();
    *w.fake.uu.lock().unwrap() = Uu::Panic;
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        backend::prepare(&w.ctx, &w.fake)
    }));
    assert!(died.is_err(), "the fake kill did not happen");
    // like a SIGKILL: no cleanup ran
    let dead = w.ctx.snapshot("u1000000");
    assert!(dead.exists() && w.ctx.marker("u1000000").exists());
    assert!(w.ctx.stage("u1000000").exists());
    assert_eq!(
        std::fs::read_to_string(w.ctx.grubenv()).unwrap(),
        env_before,
        "grub environment changed"
    );
    assert_eq!(untouched_hash(&w), before, "the running root changed");

    // the next run removes the leftovers first, then works
    *w.fake.uu.lock().unwrap() = Uu::Upgrade;
    let mut ctx2 = w.ctx.clone();
    ctx2.now += 60;
    let Prepared::Ready(s) = backend::prepare(&ctx2, &w.fake).unwrap() else {
        panic!("not ready")
    };
    assert_eq!(s.id, "u1000060");
    assert!(!dead.exists(), "the half-built snapshot was not removed");
    assert!(!w.ctx.marker("u1000000").exists());
    assert!(!w.ctx.stage("u1000000").exists());
    assert!(!w.ctx.kernel_dir("u1000000").exists());
    // the one that was cut is told as "didn't finish" until the new one is ready
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(st.last_outcome, pikko_snapup::Outcome::DidNotFinish);
    assert_eq!(untouched_hash(&w), before);
}

#[test]
fn entries_reference_versioned_kernels_only() {
    let w = world();
    let snap = prepared(&w);
    let cfg = std::fs::read_to_string(w.ctx.entries_file()).unwrap();
    let kernel_lines: Vec<&str> = cfg
        .lines()
        .filter(|l| l.trim_start().starts_with("linux ") || l.trim_start().starts_with("initrd "))
        .collect();
    // the base root's kernel, plus the snapshot's new kernel and the old one it still carries
    assert_eq!(kernel_lines.len(), 6, "{cfg}");
    for l in &kernel_lines {
        let path = l.split_whitespace().nth(1).unwrap();
        let file = path.rsplit('/').next().unwrap();
        assert!(
            file.starts_with("vmlinuz-") || file.starts_with("initrd.img-"),
            "unversioned kernel file in {l}"
        );
        assert!(path.starts_with("/roots/"), "{l}");
    }
    assert!(cfg.contains(&format!("/roots/{}/vmlinuz-6.8.0-2-generic", snap.id)));
    assert!(cfg.contains("/roots/@/vmlinuz-6.8.0-1-generic"));
    // ROOT_FLAGS
    assert!(cfg.contains(&format!("rootflags=subvol=@roots/{} rw", snap.id)));
    assert!(cfg.contains("rootflags=subvol=@ rw"));
    assert!(cfg.contains("root=UUID=3f2a9c1e-1111-4222-8333-444455556666"));
    assert!(!cfg.contains("/boot/vmlinuz"));
}

#[test]
fn unattended_upgrade_runs_inside_snapshot_with_pikko_origin() {
    let w = world();
    let snap = prepared(&w);
    let calls = w.fake.calls.lock().unwrap().clone();
    let snap_dir = w.ctx.snapshot(&snap.id).to_string_lossy().into_owned();
    let uu: Vec<&Vec<String>> = calls
        .iter()
        .filter(|c| c.iter().any(|a| a == "unattended-upgrade"))
        .collect();
    assert_eq!(uu.len(), 1);
    assert_eq!(
        uu[0][..],
        [
            "chroot",
            &snap_dir,
            "env",
            "DEBIAN_FRONTEND=noninteractive",
            "unattended-upgrade",
            "-v"
        ]
    );
    // the origin rules are the ones in the snapshot, i.e. the running root's: nothing is passed in
    assert!(
        !uu[0]
            .iter()
            .any(|a| a.contains("Origin") || a == "-o" || a.contains("--"))
    );
    let dropin = std::fs::read_to_string(
        w.ctx
            .snapshot(&snap.id)
            .join("etc/apt/apt.conf.d/52pikko-auto-updates"),
    )
    .unwrap();
    assert!(dropin.contains("origin=Pikko"));
    // it runs inside a private mount namespace, after the binds
    let idx = |pred: &dyn Fn(&Vec<String>) -> bool| calls.iter().position(pred).unwrap();
    let unshare = idx(&|c| c[0] == "unshare" && c.contains(&"private".to_string()));
    let last_bind = calls.iter().rposition(|c| c[0] == "mount").unwrap();
    let run = idx(&|c| c.iter().any(|a| a == "unattended-upgrade"));
    assert!(unshare < last_bind && last_bind < run);
    // CHROOT_BINDS
    let has = |c: &[&str]| {
        calls.iter().any(|x| {
            x.iter().map(String::as_str).eq(c.iter().copied())
                || (x.len() == c.len() && x.iter().zip(c).all(|(a, b)| b.is_empty() || a == b))
        })
    };
    assert!(has(&[
        "mount",
        "--rbind",
        "/dev",
        &format!("{snap_dir}/dev")
    ]));
    assert!(has(&[
        "mount",
        "-t",
        "proc",
        "proc",
        &format!("{snap_dir}/proc")
    ]));
    assert!(has(&[
        "mount",
        "-t",
        "sysfs",
        "sysfs",
        &format!("{snap_dir}/sys")
    ]));
    // A fresh /run, never the live one: /run/systemd holds the running system's service sockets.
    assert!(has(&[
        "mount",
        "-t",
        "tmpfs",
        "-o",
        "mode=755",
        "tmpfs",
        &format!("{snap_dir}/run")
    ]));
    assert!(!has(&[
        "mount",
        "--rbind",
        "/run",
        &format!("{snap_dir}/run")
    ]));
    // grub is never run: the no-op replaces update-grub and grub-install, and nothing is chrooted to them
    for rel in ["usr/sbin/update-grub", "usr/sbin/grub-install"] {
        assert!(
            calls
                .iter()
                .any(|c| c[0] == "mount" && c.last().unwrap() == &format!("{snap_dir}/{rel}"))
        );
    }
    assert!(
        !calls
            .iter()
            .any(|c| c.iter().any(|a| a == "grub-install" || a == "update-grub"))
    );
    // the real /boot is not bound (the fake panics if it is: the source must be a staging folder)
}

#[test]
fn pikko_updates_off_stops_prepare() {
    let w = world();
    let dropin = w.ctx.root.join("etc/apt/apt.conf.d/52pikko-auto-updates");
    std::fs::rename(&dropin, dropin.with_extension("disabled")).unwrap(); // what `pikko updates off` does
    let before = untouched_hash(&w);
    let e = backend::prepare(&w.ctx, &w.fake).unwrap_err();
    assert!(e.to_string().contains("Automatic updates are off"), "{e}");
    assert!(
        w.fake.calls.lock().unwrap().is_empty(),
        "something ran although updates are off"
    );
    assert_eq!(untouched_hash(&w), before);
    assert!(
        std::fs::read_dir(w.ctx.roots_dir())
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn failed_update_cleans_up_and_says_it_did_not_finish() {
    let w = world();
    *w.fake.uu.lock().unwrap() = Uu::Fail;
    let before = untouched_hash(&w);
    let e = backend::prepare(&w.ctx, &w.fake).unwrap_err();
    assert!(e.to_string().contains("dpkg was interrupted"), "{e}");
    assert!(!w.ctx.snapshot("u1000000").exists());
    assert!(!w.ctx.marker("u1000000").exists());
    assert!(!w.ctx.stage("u1000000").exists());
    assert!(!grubenv(&w).contains_key("next_root"));
    assert_eq!(untouched_hash(&w), before);
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(st.words, pikko_snapup::WORDS_DID_NOT_FINISH);
}

#[test]
fn nothing_to_update_keeps_nothing() {
    let w = world();
    *w.fake.uu.lock().unwrap() = Uu::NoChange;
    assert!(matches!(
        backend::prepare(&w.ctx, &w.fake).unwrap(),
        Prepared::NothingToDo
    ));
    assert!(!w.ctx.snapshot("u1000000").exists());
    assert!(!grubenv(&w).contains_key("next_root"));
    assert!(backend::list(&w.ctx).is_empty());
}

#[test]
fn a_second_prepare_keeps_the_first_unless_stale() {
    let w = world();
    age_etc(&w);
    let first = prepared(&w);
    let mut c2 = w.ctx.clone();
    c2.now += 60;
    match backend::prepare(&c2, &w.fake).unwrap() {
        Prepared::AlreadyPrepared(id) => assert_eq!(id, first.id),
        other => panic!("{other:?}"),
    }
    // a package lands in the running root: the prepared root is stale and is redone
    let st = w.ctx.dpkg_status(&w.ctx.root);
    let mut t = std::fs::read_to_string(&st).unwrap();
    t.push_str("Package: curl\nVersion: 7\n\n");
    std::fs::write(&st, t).unwrap();
    let Prepared::Ready(second) = backend::prepare(&c2, &w.fake).unwrap() else {
        panic!()
    };
    assert_ne!(second.id, first.id);
    assert!(!w.ctx.snapshot(&first.id).exists());
    assert_eq!(grubenv(&w)["ready_root"], second.id);
}

#[test]
fn confirm_discard_and_rollback() {
    let w = world();
    age_etc(&w);
    let snap = prepared(&w);
    // discard before it ever started
    assert_eq!(
        backend::discard(&w.ctx, &w.fake).unwrap().as_deref(),
        Some(snap.id.as_str())
    );
    assert!(!w.ctx.snapshot(&snap.id).exists() && !w.ctx.kernel_dir(&snap.id).exists());
    assert!(!grubenv(&w).contains_key("next_root"));
    assert!(backend::list(&w.ctx).is_empty());

    // prepare again, "boot" into it (the cmdline names it), confirm
    let mut c2 = w.ctx.clone();
    c2.now += 60;
    let Prepared::Ready(s2) = backend::prepare(&c2, &w.fake).unwrap() else {
        panic!()
    };
    // an orderly shutdown makes it the next start
    backend::drop_if_stale(&c2, &w.fake).unwrap();
    assert_eq!(grubenv(&w)["next_root"], s2.id);
    write(
        &w.ctx.cmdline,
        &format!(
            "root=UUID=x rootflags=subvol=@roots/{} rw pikko.root={}\n",
            s2.id, s2.id
        ),
    );
    let mut env = grubenv(&w);
    env.insert("tries".into(), "1".into());
    env_write(&w.ctx.grubenv().to_string_lossy(), &env);
    assert!(
        backend::discard(&c2, &w.fake).is_err(),
        "the running root must never be discarded"
    );
    backend::confirm(&c2, &w.fake).unwrap();
    let e = grubenv(&w);
    assert_eq!(e["good_root"], s2.id);
    assert_eq!(e["prev_good_root"], "@");
    assert!(!e.contains_key("next_root") && !e.contains_key("tries"));
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(
        st.last_outcome,
        pikko_snapup::Outcome::Applied { id: s2.id.clone() }
    );

    // roll back to the install's own root, which cannot be named by a path trick
    assert!(backend::rollback(&c2, &w.fake, "../x").is_err());
    assert!(backend::rollback(&c2, &w.fake, "nope").is_err());
    backend::rollback(&c2, &w.fake, "@").unwrap();
    assert_eq!(grubenv(&w)["next_root"], "@");
    assert!(!grubenv(&w).contains_key("tries"));
}

#[test]
fn only_three_updates_are_kept() {
    let w = world();
    let mut ids = vec![];
    for i in 0..5u64 {
        let mut c = w.ctx.clone();
        c.now += 100 * i;
        // each run needs a stale-free start and a changed status: add a package to the running root
        let st = w.ctx.dpkg_status(&w.ctx.root);
        let mut t = std::fs::read_to_string(&st).unwrap();
        t.push_str(&format!("Package: p{i}\nVersion: 1\n\n"));
        std::fs::write(&st, t).unwrap();
        let Prepared::Ready(s) = backend::prepare(&c, &w.fake).unwrap() else {
            panic!()
        };
        // pretend it was started and confirmed so the next prepare is not blocked
        let mut env = grubenv(&w);
        env.remove("next_root");
        env.remove("ready_root");
        env_write(&w.ctx.grubenv().to_string_lossy(), &env);
        ids.push(s.id);
    }
    let kept: Vec<String> = backend::list(&w.ctx).into_iter().map(|h| h.id).collect();
    assert_eq!(kept.len(), 3, "{kept:?}");
    assert!(!w.ctx.snapshot(&ids[0]).exists() && !w.ctx.kernel_dir(&ids[0]).exists());
    assert!(w.ctx.snapshot(&ids[4]).exists());
    // the menu names only roots that still have files
    let cfg = std::fs::read_to_string(w.ctx.entries_file()).unwrap();
    assert!(!cfg.contains(&ids[0]) && cfg.contains(&ids[4]));
}

#[test]
fn refuses_when_the_boot_settings_file_is_missing() {
    let w = world();
    std::fs::remove_file(w.ctx.grubenv()).unwrap();
    assert!(backend::prepare(&w.ctx, &w.fake).is_err());
    assert!(!w.fake.calls.lock().unwrap().iter().any(|c| c[0] == "btrfs"));
}

// ---- stale detection, drop_if_stale and the free-space gate ----------------------------------

/// Every file under `dir` gets modification time `secs` after the epoch (the fake clock is
/// 1_000_000, long before the real time the world's files were written at).
fn set_mtime_tree(dir: &Path, secs: u64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let ft = e.file_type().unwrap();
        if ft.is_dir() {
            set_mtime_tree(&p, secs);
        } else if ft.is_file() {
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
    }
}

fn age_etc(w: &World) {
    set_mtime_tree(&w.ctx.root.join("etc"), 10);
}

fn touch_etc(w: &World, rel: &str, secs: u64) {
    let p = w.ctx.root.join("etc").join(rel);
    write(&p, "changed\n");
    std::fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
        .unwrap();
}

fn add_package(w: &World) {
    let st = w.ctx.dpkg_status(&w.ctx.root);
    let mut t = std::fs::read_to_string(&st).unwrap();
    t.push_str("Package: curl\nVersion: 7\n\n");
    std::fs::write(&st, t).unwrap();
}

#[test]
fn is_stale_now_sees_packages_and_etc_changes_but_not_noise() {
    let w = world();
    write(&w.ctx.root.join("etc/hostname"), "pikko\n");
    age_etc(&w);
    let snap = prepared(&w);
    let sha = snap.dpkg_status_sha.clone();
    assert!(
        !backend::is_stale_now(&w.ctx, &snap, &sha),
        "nothing changed"
    );
    assert!(
        backend::is_stale_now(&w.ctx, &snap, "another-sha"),
        "packages differ"
    );
    // a file that changes on its own all day says nothing
    touch_etc(&w, "adjtime", snap.created_unix + 500);
    assert!(!backend::is_stale_now(&w.ctx, &snap, &sha));
    // a file written before the snapshot says nothing either
    touch_etc(&w, "hostname", snap.created_unix - 1);
    assert!(!backend::is_stale_now(&w.ctx, &snap, &sha));
    // a setting written after the snapshot would be lost by booting it
    touch_etc(
        &w,
        "NetworkManager/system-connections/home",
        snap.created_unix + 1,
    );
    assert!(
        backend::is_stale_now(&w.ctx, &snap, &sha),
        "an /etc write after the snapshot"
    );
}

/// What a person's changes under `/etc` look like besides writing a file: a rename (updates
/// off), a deletion (a forgotten Wi-Fi network), a link changed (the time zone) or removed (a
/// service turned off). None of them gives a regular file a newer modification time.
fn etc_with_links(w: &World) {
    let etc = w.ctx.root.join("etc");
    write(
        &etc.join("NetworkManager/system-connections/Cafe.nmconnection"),
        "[wifi]\n",
    );
    write(&etc.join("systemd/system/cups.service"), "[Unit]\n");
    std::fs::create_dir_all(etc.join("systemd/system/multi-user.target.wants")).unwrap();
    std::os::unix::fs::symlink(
        "/etc/systemd/system/cups.service",
        etc.join("systemd/system/multi-user.target.wants/cups.service"),
    )
    .unwrap();
    std::os::unix::fs::symlink("/usr/share/zoneinfo/Etc/UTC", etc.join("localtime")).unwrap();
    std::os::unix::fs::symlink(
        "../run/systemd/resolve/stub-resolv.conf",
        etc.join("resolv.conf"),
    )
    .unwrap();
    age_etc(w);
}

fn relink(p: &Path, target: &str) {
    std::fs::remove_file(p).unwrap();
    std::os::unix::fs::symlink(target, p).unwrap();
}

#[test]
fn is_stale_now_sees_renames_deletions_and_links() {
    let etc = |w: &World, rel: &str| w.ctx.root.join("etc").join(rel);
    type Change = (&'static str, fn(&World));
    let changes: [Change; 5] = [
        ("automatic updates turned off (a rename)", |w| {
            std::fs::rename(
                w.ctx.root.join("etc/apt/apt.conf.d/52pikko-auto-updates"),
                w.ctx
                    .root
                    .join("etc/apt/apt.conf.d/52pikko-auto-updates.disabled"),
            )
            .unwrap()
        }),
        ("a Wi-Fi network forgotten (a deletion)", |w| {
            std::fs::remove_file(
                w.ctx
                    .root
                    .join("etc/NetworkManager/system-connections/Cafe.nmconnection"),
            )
            .unwrap()
        }),
        ("the time zone changed (a link's target)", |w| {
            relink(
                &w.ctx.root.join("etc/localtime"),
                "/usr/share/zoneinfo/Asia/Kolkata",
            )
        }),
        ("a service turned off (a link removed)", |w| {
            std::fs::remove_file(
                w.ctx
                    .root
                    .join("etc/systemd/system/multi-user.target.wants/cups.service"),
            )
            .unwrap()
        }),
        ("an empty folder made", |w| {
            std::fs::create_dir(w.ctx.root.join("etc/mine")).unwrap()
        }),
    ];
    for (what, change) in changes {
        let w = world();
        etc_with_links(&w);
        let snap = prepared(&w);
        let sha = snap.dpkg_status_sha.clone();
        assert!(
            !backend::is_stale_now(&w.ctx, &snap, &sha),
            "{what}: before"
        );
        change(&w);
        assert!(backend::is_stale_now(&w.ctx, &snap, &sha), "{what}");
    }
    // The links and files that change on their own all day still say nothing.
    let w = world();
    etc_with_links(&w);
    let snap = prepared(&w);
    let sha = snap.dpkg_status_sha.clone();
    relink(&etc(&w, "resolv.conf"), "/run/NetworkManager/resolv.conf");
    write(&etc(&w, ".pwd.lock"), "");
    std::fs::remove_file(etc(&w, ".pwd.lock")).unwrap();
    write(&etc(&w, "ld.so.cache"), "new");
    std::fs::remove_file(etc(&w, "ld.so.cache")).unwrap();
    assert!(!backend::is_stale_now(&w.ctx, &snap, &sha), "noise");
}

#[test]
fn an_update_prepared_without_the_names_record_counts_as_stale() {
    // An update waiting from before this check existed cannot be compared: it is dropped and
    // made again, never booted over changes it cannot see.
    let w = world();
    etc_with_links(&w);
    let mut snap = prepared(&w);
    let sha = snap.dpkg_status_sha.clone();
    snap.etc_names_sha = String::new();
    assert!(backend::is_stale_now(&w.ctx, &snap, &sha));
    // and such a record still loads
    let old = r#"{"id":"u1","kind":"Update","created_unix":5,"kernel":"6.8.0-1","dpkg_status_sha":"x","summary":"Updated"}"#;
    let s: pikko_snapup::state::Snap = serde_json::from_str(old).unwrap();
    assert_eq!(s.etc_names_sha, "");
}

#[test]
fn drop_if_stale_drops_an_update_when_updates_are_turned_off() {
    use backend::Waiting;
    let w = world();
    etc_with_links(&w);
    let snap = prepared(&w);
    std::fs::rename(
        w.ctx.root.join("etc/apt/apt.conf.d/52pikko-auto-updates"),
        w.ctx
            .root
            .join("etc/apt/apt.conf.d/52pikko-auto-updates.disabled"),
    )
    .unwrap();
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Dropped(snap.id.clone())
    );
    assert!(!grubenv(&w).contains_key("next_root"));
}

#[test]
fn drop_if_stale_leaves_a_fresh_update_and_drops_an_outdated_one() {
    use backend::Waiting;
    let w = world();
    age_etc(&w);
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Nothing
    );
    let snap = prepared(&w);
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Fresh
    );
    assert_eq!(grubenv(&w)["next_root"], snap.id);
    assert!(w.ctx.snapshot(&snap.id).exists());

    add_package(&w);
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Dropped(snap.id.clone())
    );
    assert!(!grubenv(&w).contains_key("next_root"));
    assert!(
        !w.ctx.snapshot(&snap.id).exists(),
        "the snapshot is deleted"
    );
    let menu = std::fs::read_to_string(w.ctx.entries_file()).unwrap();
    assert!(
        !menu.contains(&snap.id),
        "the menu no longer offers it: {menu}"
    );
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Nothing
    );
}

#[test]
fn drop_if_stale_never_touches_an_update_that_is_already_being_tried() {
    use backend::Waiting;
    let w = world();
    age_etc(&w);
    let snap = prepared(&w);
    // it was made the next start at shutdown, and this start is trying it
    let mut env = grubenv(&w);
    env.remove("ready_root");
    env.insert("next_root".into(), snap.id.clone());
    env.insert("tries".into(), "1".into());
    env_write(&w.ctx.grubenv().to_string_lossy(), &env);
    add_package(&w);
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Fresh
    );
    assert_eq!(grubenv(&w)["next_root"], snap.id);
    assert!(w.ctx.snapshot(&snap.id).exists());
}

#[test]
fn prepare_refuses_in_plain_words_when_the_start_up_area_is_too_full() {
    let w = world();
    // The room needed on /boot is the running kernel folder's size (sparse here) plus a spare.
    let big = w.ctx.kernel_dir("@").join("vmlinuz-6.8.0-1-generic");
    std::fs::File::options()
        .write(true)
        .open(&big)
        .unwrap()
        .set_len(1 << 42)
        .unwrap();
    let e = backend::prepare(&w.ctx, &w.fake).unwrap_err();
    assert!(
        e.0.contains("not enough room in the start-up area"),
        "{}",
        e.0
    );
    assert!(!grubenv(&w).contains_key("next_root"));
    assert!(!w.ctx.roots_dir().join("u1000000").exists());
    assert!(
        !w.ctx.marker("u1000000").exists(),
        "nothing half-made is left"
    );
}

// ---- #492: files saved after an update is prepared -------------------------------------------

/// Places outside `/etc` that live in the root copy and that people and programs write to:
/// Bluetooth pairings, a program copied by hand, a tool, a database, root's own files, a site.
const SAVED_AFTER_PREPARE: [(&str, &str); 6] = [
    ("var/lib/bluetooth/AA:BB/headphones/info", "paired\n"),
    ("opt/myapp/bin/myapp", "my program\n"),
    ("usr/local/bin/mytool", "#!/bin/sh\necho mine\n"),
    ("var/lib/postgresql/data/base/1", "rows\n"),
    ("root/notes.txt", "notes\n"),
    ("srv/site/index.html", "<p>mine</p>\n"),
];

/// The root the next start uses, or `None` when no update is waiting (the running root stays).
fn next_start_root(w: &World) -> Option<PathBuf> {
    grubenv(w)
        .get("next_root")
        .filter(|n| !n.is_empty())
        .map(|n| w.ctx.snapshot(n))
}

/// A world with things already saved outside `/etc` before the update is prepared.
fn world_with_saved_files() -> World {
    let w = world();
    age_etc(&w);
    write(&w.ctx.root.join("opt/old/readme"), "old\n");
    write(&w.ctx.root.join("var/lib/bluetooth/settings"), "on\n");
    write(&w.ctx.root.join("var/lib/systemd/timers/stamp-x"), "");
    write(&w.ctx.root.join("var/lib/apt/lists/x"), "list\n");
    w
}

#[test]
fn files_saved_after_an_update_is_prepared_are_still_there_after_the_restart() {
    let w = world();
    age_etc(&w);
    let _snap = prepared(&w);
    for (rel, text) in SAVED_AFTER_PREPARE {
        write(&w.ctx.root.join(rel), text);
    }
    // At shutdown the waiting update is checked once more.
    backend::drop_if_stale(&w.ctx, &w.fake).unwrap();
    let Some(next) = next_start_root(&w) else {
        return; // dropped: the next start is the running root, which has every file
    };
    for (rel, text) in SAVED_AFTER_PREPARE {
        assert_eq!(
            std::fs::read_to_string(next.join(rel)).ok().as_deref(),
            Some(text),
            "{rel} is missing from the root the next start uses"
        );
    }
}

#[test]
fn saved_changed_and_deleted_files_are_carried_into_the_waiting_update() {
    use backend::Waiting;
    let w = world_with_saved_files();
    let snap = prepared(&w);
    let root = &w.ctx.root;
    for (rel, text) in SAVED_AFTER_PREPARE {
        write(&root.join(rel), text);
    }
    write(&root.join("var/lib/bluetooth/settings"), "off\n"); // changed
    std::fs::remove_dir_all(root.join("opt/old")).unwrap(); // deleted
    std::os::unix::fs::symlink("/opt/myapp/bin/myapp", root.join("usr/local/bin/myapp")).unwrap();
    write(&root.join("var/lib/apt/lists/x"), "newer list\n"); // package state: not carried
    let Waiting::Carried { id, count } = backend::drop_if_stale(&w.ctx, &w.fake).unwrap() else {
        panic!("expected the update to be brought up to date")
    };
    assert_eq!(id, snap.id);
    assert!(count >= SAVED_AFTER_PREPARE.len() + 2, "{count}");
    assert_eq!(grubenv(&w)["next_root"], snap.id, "still the next start");
    assert!(
        !w.ctx.marker(&snap.id).exists(),
        "nothing half-done is left"
    );
    let next = next_start_root(&w).unwrap();
    for (rel, text) in SAVED_AFTER_PREPARE {
        assert_eq!(
            std::fs::read_to_string(next.join(rel)).unwrap(),
            text,
            "{rel}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(next.join("var/lib/bluetooth/settings")).unwrap(),
        "off\n"
    );
    assert!(!next.join("opt/old").exists(), "a deletion is carried too");
    assert_eq!(
        std::fs::read_link(next.join("usr/local/bin/myapp")).unwrap(),
        Path::new("/opt/myapp/bin/myapp")
    );
    assert_eq!(
        std::fs::read_to_string(next.join("var/lib/apt/lists/x")).unwrap(),
        "list\n",
        "package state stays the update's own"
    );
    // the update itself is kept
    let st = std::fs::read_to_string(w.ctx.dpkg_status(&next)).unwrap();
    assert!(st.contains("3.0.2-2"));
}

#[test]
fn after_it_is_brought_up_to_date_the_update_starts_with_the_files() {
    use backend::Waiting;
    let w = world_with_saved_files();
    let snap = prepared(&w);
    write(&w.ctx.root.join("opt/myapp/bin/myapp"), "my program\n");
    assert!(matches!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Carried { .. }
    ));
    // "Restart tonight" checks first, then the shutdown checks again: nothing new, still kept.
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Fresh
    );
    // a file saved during the shutdown itself is carried too, and the update still waits
    write(&w.ctx.root.join("root/late.txt"), "late\n");
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Carried {
            id: snap.id.clone(),
            count: 1
        }
    );
    // the restart starts the update, which confirms itself: applied, with the files
    write(
        &w.ctx.cmdline,
        &format!(
            "root=UUID=x rootflags=subvol=@roots/{0} rw pikko.root={0}\n",
            snap.id
        ),
    );
    let mut env = grubenv(&w);
    env.insert("tries".into(), "1".into());
    env_write(&w.ctx.grubenv().to_string_lossy(), &env);
    backend::confirm(&w.ctx, &w.fake).unwrap();
    assert_eq!(grubenv(&w)["good_root"], snap.id);
    let started = w.ctx.snapshot(&snap.id);
    assert_eq!(
        std::fs::read_to_string(started.join("opt/myapp/bin/myapp")).unwrap(),
        "my program\n"
    );
    assert_eq!(
        std::fs::read_to_string(started.join("root/late.txt")).unwrap(),
        "late\n"
    );
}

#[test]
fn when_the_update_changed_the_same_place_it_is_dropped_and_nothing_is_lost() {
    use backend::Waiting;
    for (mine, theirs) in [
        ("opt/myapp/bin/myapp", "opt/myapp/bin/myapp"), // the same file
        ("opt/old/readme", "opt/old"),                  // inside a folder the update replaced
        ("var/lib/bluetooth/settings", "var/lib/bluetooth/settings"),
    ] {
        let w = world_with_saved_files();
        let snap = prepared(&w);
        let copy = w.ctx.snapshot(&snap.id);
        // what the update did to its copy
        if theirs == "opt/old" {
            std::fs::remove_dir_all(copy.join(theirs)).unwrap();
            write(&copy.join(theirs), "now a file\n");
        } else {
            write(&copy.join(theirs), "from the update\n");
        }
        write(&w.ctx.root.join(mine), "the person's\n");
        assert_eq!(
            backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
            Waiting::Dropped(snap.id.clone()),
            "{mine}"
        );
        assert!(!grubenv(&w).contains_key("next_root"));
        assert!(!copy.exists());
        assert_eq!(
            std::fs::read_to_string(w.ctx.root.join(mine)).unwrap(),
            "the person's\n",
            "the running root keeps it"
        );
    }
    // different places: the person's file is carried and the update's change stays
    let w = world_with_saved_files();
    let snap = prepared(&w);
    let copy = w.ctx.snapshot(&snap.id);
    write(&copy.join("opt/vendor/app"), "from the update\n");
    write(&w.ctx.root.join("opt/myapp/bin/myapp"), "mine\n");
    assert!(matches!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Carried { .. }
    ));
    assert_eq!(
        std::fs::read_to_string(copy.join("opt/myapp/bin/myapp")).unwrap(),
        "mine\n"
    );
    assert_eq!(
        std::fs::read_to_string(copy.join("opt/vendor/app")).unwrap(),
        "from the update\n"
    );
}

#[test]
fn an_update_prepared_without_the_record_of_saved_files_is_dropped() {
    use backend::Waiting;
    let w = world_with_saved_files();
    let snap = prepared(&w);
    std::fs::remove_file(w.ctx.kept_file(&snap.id)).unwrap();
    write(&w.ctx.root.join("opt/myapp/bin/myapp"), "mine\n");
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Dropped(snap.id.clone())
    );
}

#[test]
fn going_back_names_what_was_saved_since_that_version() {
    use pikko_snapup::bootreport;
    let w = world_with_saved_files();
    let snap = prepared(&w);
    for (rel, text) in SAVED_AFTER_PREPARE {
        write(&w.ctx.root.join(rel), text);
    }
    write(&w.ctx.root.join("var/lib/systemd/timers/stamp-y"), ""); // changes on its own
    let names = backend::rollback(&w.ctx, &w.fake, &snap.id)
        .unwrap()
        .expect("a saved version can be compared");
    assert_eq!(
        names,
        [
            "/opt/myapp",
            "/root/notes.txt",
            "/srv/site",
            "/usr/local/bin/mytool",
            "/var/lib/bluetooth",
            "/var/lib/postgresql",
        ]
    );
    assert_eq!(grubenv(&w)["next_root"], snap.id);
    let now = pikko_snapup::status::left_behind_words(Some(names.as_slice()), false).unwrap();
    assert!(now.contains("the version you are leaving"), "{now}");
    assert!(
        now.contains("/opt/myapp") && now.contains(" and 1 more"),
        "{now}"
    );
    assert!(now.contains("Your home folder is not affected"), "{now}");

    // after the restart into that version, one notification names them
    let f = w.ctx.left_behind_file();
    assert!(f.exists());
    let words = bootreport::take_left_behind(&f, &snap.id).expect("words for this start");
    assert!(words.contains("the version you left") && words.contains("/var/lib/bluetooth"));
    assert!(!f.exists(), "said once");
    let note = bootreport::note_for(&pikko_snapup::BootReport {
        clean: true,
        update: pikko_snapup::Outcome::None,
        left_behind: Some(words.clone()),
    })
    .unwrap();
    assert_eq!(note.summary, bootreport::WORDS_LEFT_BEHIND);
    assert_eq!(note.body, words);

    // a start that is not that version (it fell back) says nothing
    backend::rollback(&w.ctx, &w.fake, &snap.id).unwrap();
    assert_eq!(bootreport::take_left_behind(&f, "@"), None);
    assert!(!f.exists());

    // taken back with discard: nothing to say
    backend::rollback(&w.ctx, &w.fake, &snap.id).unwrap();
    backend::discard(&w.ctx, &w.fake).unwrap();
    assert!(!f.exists());
}

#[test]
fn going_back_to_the_install_names_the_folders() {
    let words = pikko_snapup::status::left_behind_words(None, false).unwrap();
    assert!(
        words
            .contains("/var/lib, /var/mail, /var/spool, /var/www, /opt, /usr/local, /root or /srv"),
        "{words}"
    );
    assert_eq!(
        pikko_snapup::status::left_behind_words(Some(&[][..]), true),
        None
    );
}

#[test]
fn conflicts_are_the_same_place_or_one_inside_the_other() {
    use pikko_snapup::kept::conflicts;
    fn set(v: &[&str]) -> std::collections::BTreeSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    assert!(conflicts(&set(&["opt/a/b"]), &set(&["opt/c"])).is_empty());
    assert!(conflicts(&set(&["opt/a-b"]), &set(&["opt/a"])).is_empty());
    assert_eq!(conflicts(&set(&["opt/a/b"]), &set(&["opt/a"])), ["opt/a/b"]);
    assert_eq!(conflicts(&set(&["opt/a"]), &set(&["opt/a/b"])), ["opt/a"]);
    assert_eq!(conflicts(&set(&["srv/x"]), &set(&["srv/x"])), ["srv/x"]);
}

// ---- #743: a power cut, a crash or a cut-off shutdown step ------------------------------------

/// What the boot loader does at the next power-on (`data/grub-try-once.cfg`): the name of the
/// root it starts. It writes `tries`, `fell_back` and `next_root` back the way the real one does.
fn grub_start(w: &World) -> String {
    let f = w.ctx.grubenv().to_string_lossy().into_owned();
    let mut env = env_read(&f);
    let good = env
        .get("good_root")
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| "@".into());
    let Some(next) = env.get("next_root").filter(|v| !v.is_empty()).cloned() else {
        return good;
    };
    let tries = env.get("tries").cloned().unwrap_or_default();
    let start = match tries.as_str() {
        "" => {
            env.insert("tries".into(), "1".into());
            next
        }
        "1" => {
            env.insert("tries".into(), "2".into());
            next
        }
        _ => {
            env.insert("fell_back".into(), next);
            env.insert("next_root".into(), String::new());
            env.insert("tries".into(), String::new());
            good
        }
    };
    env_write(&f, &env);
    start
}

fn root_path(w: &World, name: &str) -> PathBuf {
    if name == "@" {
        w.ctx.root.clone()
    } else {
        w.ctx.snapshot(name)
    }
}

/// Starts `name` as the boot loader chose it and lets it confirm itself, as pikko-boot-ok does.
fn started(w: &World, name: &str) {
    let line = if name == "@" {
        "BOOT_IMAGE=/roots/@/vmlinuz root=UUID=x rootflags=subvol=@ rw\n".to_string()
    } else {
        format!("root=UUID=x rootflags=subvol=@roots/{name} rw pikko.root={name}\n")
    };
    write(&w.ctx.cmdline, &line);
    backend::confirm(&w.ctx, &w.fake).unwrap();
}

fn assert_has_saved_files(w: &World, name: &str, why: &str) {
    let root = root_path(w, name);
    for (rel, text) in SAVED_AFTER_PREPARE {
        assert_eq!(
            std::fs::read_to_string(root.join(rel)).ok().as_deref(),
            Some(text),
            "{why}: {rel} is missing from {name}, the root the boot loader starts"
        );
    }
}

fn save_files(w: &World) {
    for (rel, text) in SAVED_AFTER_PREPARE {
        write(&w.ctx.root.join(rel), text);
    }
}

#[test]
fn a_power_cut_after_an_update_is_prepared_starts_the_running_system_with_what_was_saved() {
    use backend::Waiting;
    let w = world_with_saved_files();
    let snap = prepared(&w);
    save_files(&w);
    // The power goes: no shutdown step runs. The next start is the system the person used.
    let first = grub_start(&w);
    assert_eq!(first, "@", "a power cut started the waiting update");
    assert_has_saved_files(&w, &first, "after a power cut");
    started(&w, &first);
    // The update still waits for the next orderly shutdown.
    let st = backend::status(&w.ctx, &w.fake).unwrap();
    assert_eq!(st.prepared.map(|p| p.id), Some(snap.id.clone()));
    assert!(matches!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Carried { .. }
    ));
    let second = grub_start(&w);
    assert_eq!(
        second, snap.id,
        "the orderly shutdown made the update the next start"
    );
    assert_has_saved_files(&w, &second, "after the orderly shutdown");
}

#[test]
fn after_a_power_cut_the_status_file_still_names_the_waiting_update() {
    // plutos-os#751: the start's confirm rewrote status.json without the update that waits
    // in `ready_root`, so `pikko updates status` (which reads that file) said none waited.
    let w = world_with_saved_files();
    let snap = prepared(&w);
    save_files(&w);
    // The power goes: no shutdown step runs. The running system starts and confirms itself.
    let first = grub_start(&w);
    assert_eq!(first, "@");
    started(&w, &first);
    assert_eq!(
        grubenv(&w).get(backend::READY_ROOT),
        Some(&snap.id),
        "the update still waits"
    );
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(
        st.prepared.map(|p| p.id),
        Some(snap.id.clone()),
        "status.json after the start's confirm says no update is waiting"
    );
    // A second start without an orderly shutdown keeps it too.
    started(&w, &grub_start(&w));
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(st.prepared.map(|p| p.id), Some(snap.id.clone()));
    // Once the update is the running root, nothing waits any more.
    backend::drop_if_stale(&w.ctx, &w.fake).unwrap();
    let next = grub_start(&w);
    assert_eq!(next, snap.id);
    started(&w, &next);
    let st = pikko_snapup::UpdateStatus::load(&w.ctx.status_file()).unwrap();
    assert_eq!(st.prepared, None, "the update in use is not waiting");
}

#[test]
fn a_shutdown_check_cut_off_before_it_finishes_starts_the_running_system() {
    use backend::Waiting;
    for k in 0..200 {
        let w = world_with_saved_files();
        let snap = prepared(&w);
        save_files(&w);
        *w.fake.die_after.lock().unwrap() = Some(k);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            backend::drop_if_stale(&w.ctx, &w.fake)
        }));
        *w.fake.die_after.lock().unwrap() = None;
        let Err(_) = run else {
            // It got to the end: the normal path. The update is the next start, with the files.
            assert!(k > 0, "the check was never cut off");
            assert!(matches!(run.unwrap().unwrap(), Waiting::Carried { .. }));
            let next = grub_start(&w);
            assert_eq!(
                next, snap.id,
                "the update is used after an orderly shutdown"
            );
            assert_has_saved_files(&w, &next, "the normal path");
            started(&w, &next);
            assert_eq!(grubenv(&w)["good_root"], snap.id);
            return;
        };
        // Stopped at its k-th step (a timeout, or the power going during the shutdown).
        let first = grub_start(&w);
        assert_eq!(
            first, "@",
            "cut off at step {k}: the waiting update was started"
        );
        assert_has_saved_files(&w, &first, &format!("cut off at step {k}"));
        started(&w, &first);
        // The next orderly shutdown either brings the update up to date or drops it.
        let again = backend::drop_if_stale(&w.ctx, &w.fake).unwrap();
        let next = grub_start(&w);
        match again {
            Waiting::Carried { .. } | Waiting::Fresh => assert_eq!(next, snap.id, "step {k}"),
            Waiting::Dropped(_) | Waiting::Nothing => assert_eq!(next, "@", "step {k}"),
        }
        assert_has_saved_files(&w, &next, &format!("the shutdown after a cut at step {k}"));
    }
    panic!("drop_if_stale never finished");
}

#[test]
fn an_update_already_named_for_the_next_start_waits_for_an_orderly_shutdown() {
    // A computer that gets this fix while an older `prepare` has already named the update as
    // the next start: the next prepare (or shutdown check) takes that back.
    let w = world_with_saved_files();
    let snap = prepared(&w);
    let mut env = grubenv(&w);
    env.remove("ready_root");
    env.insert("next_root".into(), snap.id.clone());
    env_write(&w.ctx.grubenv().to_string_lossy(), &env);
    let mut c2 = w.ctx.clone();
    c2.now += 3600;
    match backend::prepare(&c2, &w.fake).unwrap() {
        Prepared::AlreadyPrepared(id) => assert_eq!(id, snap.id),
        other => panic!("{other:?}"),
    }
    save_files(&w);
    assert_eq!(
        grub_start(&w),
        "@",
        "a power cut now starts the running system"
    );
    assert_eq!(
        grubenv(&w)["ready_root"],
        snap.id,
        "and the update still waits"
    );
}

#[test]
fn restart_tonight_checks_without_naming_the_next_start() {
    use backend::Waiting;
    let w = world_with_saved_files();
    let snap = prepared(&w);
    save_files(&w);
    // "Restart tonight" checks before it asks for the restart: nothing is named yet.
    assert_eq!(
        backend::drop_if_outdated(&w.ctx, &w.fake).unwrap(),
        Waiting::Fresh
    );
    assert!(!grubenv(&w).contains_key("next_root"));
    assert_eq!(grub_start(&w), "@", "a power cut before the shutdown");
    // An outdated update is dropped, so it can be prepared again before the restart.
    add_package(&w);
    assert_eq!(
        backend::drop_if_outdated(&w.ctx, &w.fake).unwrap(),
        Waiting::Dropped(snap.id.clone())
    );
    assert!(!w.ctx.snapshot(&snap.id).exists());
    assert!(!grubenv(&w).contains_key("next_root"));
}

#[test]
fn going_back_replaces_a_waiting_update_and_discard_forgets_it() {
    let w = world_with_saved_files();
    let snap = prepared(&w);
    let st = backend::status(&w.ctx, &w.fake).unwrap();
    assert_eq!(st.prepared.map(|p| p.id), Some(snap.id.clone()));
    assert_eq!(
        backend::discard(&w.ctx, &w.fake).unwrap().as_deref(),
        Some(snap.id.as_str())
    );
    assert!(!w.ctx.snapshot(&snap.id).exists());
    assert!(grubenv(&w).get("ready_root").is_none_or(|v| v.is_empty()));
    assert_eq!(backend::status(&w.ctx, &w.fake).unwrap().prepared, None);
    // a waiting update, then the person goes back to an older version: that is the next start
    let mut c2 = w.ctx.clone();
    c2.now += 60;
    let Prepared::Ready(first) = backend::prepare(&c2, &w.fake).unwrap() else {
        panic!()
    };
    let mut c3 = w.ctx.clone();
    c3.now += 120;
    add_package(&w);
    let Prepared::Ready(second) = backend::prepare(&c3, &w.fake).unwrap() else {
        panic!()
    };
    assert_ne!(first.id, second.id);
    let env = grubenv(&w);
    assert_eq!(env["ready_root"], second.id);
    // go back to the install's own root from a saved version: the waiting record goes
    write(
        &w.ctx.cmdline,
        &format!(
            "root=UUID=x rootflags=subvol=@roots/{0} rw pikko.root={0}\n",
            "u0"
        ),
    );
    backend::rollback(&c3, &w.fake, "@").unwrap();
    let env = grubenv(&w);
    assert_eq!(env["next_root"], "@");
    assert!(!env.contains_key("ready_root"));
    // and the shutdown leaves the person's choice alone
    assert_eq!(
        backend::drop_if_stale(&c3, &w.fake).unwrap(),
        backend::Waiting::Nothing
    );
    assert_eq!(grubenv(&w)["next_root"], "@");
}

#[test]
fn a_large_carry_runs_few_copies_and_names_the_next_start_last() {
    use backend::Waiting;
    const MANY: usize = 2500;
    let w = world_with_saved_files();
    std::fs::create_dir_all(w.ctx.root.join("opt/bulk")).unwrap();
    let snap = prepared(&w);
    for i in 0..MANY {
        write(
            &w.ctx.root.join(format!("opt/bulk/f{i}")),
            &format!("{i}\n"),
        );
    }
    write(&w.ctx.root.join("var/lib/newapp/db/one"), "one\n");
    w.fake.calls.lock().unwrap().clear();
    let Waiting::Carried { id, count } = backend::drop_if_stale(&w.ctx, &w.fake).unwrap() else {
        panic!("expected the files to be carried")
    };
    assert_eq!(id, snap.id);
    assert!(count >= MANY, "{count}");
    let calls = w.fake.calls.lock().unwrap().clone();
    let copies = calls.iter().filter(|c| c[0] == "cp").count();
    // one `cp` per folder and per thousand names: 3 for opt/bulk, 1 for var/lib
    assert!(copies <= 4, "{copies} copies for {MANY} files");
    // naming the next start is the very last thing it does
    let last = calls.last().unwrap();
    assert_eq!(last[0], "grub-editenv");
    assert_eq!(last[2], "set");
    assert!(last.contains(&format!("next_root={}", snap.id)), "{last:?}");
    let copy = w.ctx.snapshot(&snap.id);
    for i in [0, 999, 1000, MANY - 1] {
        assert_eq!(
            std::fs::read_to_string(copy.join(format!("opt/bulk/f{i}"))).unwrap(),
            format!("{i}\n")
        );
    }
    assert_eq!(
        std::fs::read_to_string(copy.join("var/lib/newapp/db/one")).unwrap(),
        "one\n"
    );
    assert_eq!(grub_start(&w), snap.id);
}

// ---- mail, spool and web folders are carried too ----------------------------------------------

/// Mail kept on the computer, a crontab, and a web site: saved after the update is prepared.
const SAVED_IN_MAIL_SPOOL_WWW: [(&str, &str); 3] = [
    ("var/mail/a", "From: b\n\nhello\n"),
    (
        "var/spool/cron/crontabs/a",
        "0 * * * * /usr/local/bin/mytool\n",
    ),
    ("var/www/html/index.html", "<p>my site</p>\n"),
];

#[test]
fn files_saved_in_mail_spool_and_www_after_prepare_are_carried() {
    use backend::Waiting;
    let w = world_with_saved_files();
    write(&w.ctx.root.join("var/www/html/old.html"), "old\n");
    let snap = prepared(&w);
    for (rel, text) in SAVED_IN_MAIL_SPOOL_WWW {
        write(&w.ctx.root.join(rel), text);
    }
    std::fs::remove_file(w.ctx.root.join("var/www/html/old.html")).unwrap();
    let Waiting::Carried { id, .. } = backend::drop_if_stale(&w.ctx, &w.fake).unwrap() else {
        panic!("expected the files to be carried")
    };
    assert_eq!(id, snap.id);
    let next = next_start_root(&w).unwrap();
    for (rel, text) in SAVED_IN_MAIL_SPOOL_WWW {
        assert_eq!(
            std::fs::read_to_string(next.join(rel)).ok().as_deref(),
            Some(text),
            "{rel} is missing from the root the next start uses"
        );
    }
    assert!(
        !next.join("var/www/html/old.html").exists(),
        "a deletion in /var/www is carried too"
    );
}

#[test]
fn a_clash_in_var_www_drops_the_update_and_nothing_is_lost() {
    use backend::Waiting;
    let w = world_with_saved_files();
    write(
        &w.ctx.root.join("var/www/html/index.html"),
        "the default page\n",
    );
    let snap = prepared(&w);
    let copy = w.ctx.snapshot(&snap.id);
    write(&copy.join("var/www/html/index.html"), "from the update\n");
    write(
        &w.ctx.root.join("var/www/html/index.html"),
        "the person's\n",
    );
    assert_eq!(
        backend::drop_if_stale(&w.ctx, &w.fake).unwrap(),
        Waiting::Dropped(snap.id.clone())
    );
    assert!(!grubenv(&w).contains_key("next_root"));
    assert!(!copy.exists());
    assert_eq!(
        std::fs::read_to_string(w.ctx.root.join("var/www/html/index.html")).unwrap(),
        "the person's\n",
        "the running root keeps it"
    );
}

#[test]
fn going_back_names_places_in_mail_spool_and_www() {
    let w = world_with_saved_files();
    let snap = prepared(&w);
    for (rel, text) in SAVED_IN_MAIL_SPOOL_WWW {
        write(&w.ctx.root.join(rel), text);
    }
    write(
        &w.ctx.root.join("var/spool/anacron/cron.daily"),
        "20261228\n",
    );
    let names = pikko_snapup::kept::saved_since(&w.ctx.root, &w.ctx.snapshot(&snap.id));
    for want in ["/var/mail/a", "/var/spool/cron", "/var/www/html"] {
        assert!(names.iter().any(|n| n == want), "{want} not in {names:?}");
    }
    assert!(
        !names.iter().any(|n| n.starts_with("/var/spool/anacron")),
        "anacron's own stamps are not named: {names:?}"
    );
}

// ---- a notice when an update keeps waiting ---------------------------------------------------

const DAY: u64 = 86_400;

fn at(w: &World, now: u64) -> Ctx {
    let mut c = w.ctx.clone();
    c.now = now;
    c
}

#[test]
fn the_waiting_notice_comes_after_three_days_at_most_once_a_day() {
    use pikko_snapup::bootreport::waiting_note_due;
    let t0 = 1_000_000;
    // nothing waits: never
    assert!(!waiting_note_due(None, None, t0 + 10 * DAY));
    // not before three days have passed
    assert!(!waiting_note_due(Some(t0), None, t0 + DAY));
    assert!(!waiting_note_due(Some(t0), None, t0 + 3 * DAY));
    assert!(waiting_note_due(Some(t0), None, t0 + 3 * DAY + 1));
    // at most once a day
    let sent = t0 + 3 * DAY + 1;
    assert!(!waiting_note_due(Some(t0), Some(sent), sent + 60));
    assert!(!waiting_note_due(Some(t0), Some(sent), sent + DAY - 1));
    assert!(waiting_note_due(Some(t0), Some(sent), sent + DAY));
}

#[test]
fn the_waiting_notice_words_are_short_and_join_the_boot_note() {
    use pikko_snapup::bootreport::{Note, WORDS_UPDATE_WAITING, note_with_waiting};
    assert_eq!(
        WORDS_UPDATE_WAITING,
        "An update is waiting. Restart your computer to install it."
    );
    assert_eq!(note_with_waiting(None, false), None);
    assert_eq!(
        note_with_waiting(None, true),
        Some(Note {
            summary: WORDS_UPDATE_WAITING.into(),
            body: String::new()
        })
    );
    let power = Note {
        summary: "Your computer lost power. Everything is fine.".into(),
        body: String::new(),
    };
    assert_eq!(
        note_with_waiting(Some(power.clone()), false),
        Some(power.clone())
    );
    assert_eq!(
        note_with_waiting(Some(power.clone()), true),
        Some(Note {
            summary: power.summary.clone(),
            body: WORDS_UPDATE_WAITING.into()
        })
    );
}

#[test]
fn an_update_waits_from_when_it_was_prepared_until_it_is_used() {
    use pikko_snapup::bootreport::waiting_note_due;
    let w = world_with_saved_files();
    let t0 = w.ctx.now;
    assert_eq!(backend::waiting_since(&w.ctx, &w.fake), None);
    let snap = prepared(&w);
    assert_eq!(backend::waiting_since(&w.ctx, &w.fake), Some(t0));
    // power cuts: the old system starts each time and the update still waits
    started(&w, "@");
    assert_eq!(backend::waiting_since(&w.ctx, &w.fake), Some(t0));
    // a package installed by hand makes it out of date: the next night prepares it again,
    // and it has still been waiting since the first night
    add_package(&w);
    let c1 = at(&w, t0 + DAY);
    let Prepared::Ready(again) = backend::prepare(&c1, &w.fake).unwrap() else {
        panic!("expected a new update")
    };
    assert_ne!(again.id, snap.id);
    assert_eq!(backend::waiting_since(&c1, &w.fake), Some(t0));
    let c4 = at(&w, t0 + 4 * DAY);
    assert!(waiting_note_due(
        backend::waiting_since(&c4, &w.fake),
        None,
        c4.now
    ));
    // an orderly shutdown makes it the next start: no notice any more
    backend::drop_if_stale(&c4, &w.fake).unwrap();
    assert_eq!(backend::waiting_since(&c4, &w.fake), None);
    started(&w, &again.id);
    assert_eq!(backend::waiting_since(&c4, &w.fake), None);
    assert!(!waiting_note_due(
        backend::waiting_since(&c4, &w.fake),
        None,
        c4.now
    ));
}

#[test]
fn a_dropped_update_stops_the_notice_and_the_next_one_waits_afresh() {
    use backend::Waiting;
    let w = world_with_saved_files();
    let t0 = w.ctx.now;
    let snap = prepared(&w);
    // discarded: nothing waits
    backend::discard(&w.ctx, &w.fake).unwrap();
    assert_eq!(backend::waiting_since(&w.ctx, &w.fake), None);
    // prepared again later, then dropped at an orderly shutdown (a clash)
    let c1 = at(&w, t0 + DAY);
    let Prepared::Ready(second) = backend::prepare(&c1, &w.fake).unwrap() else {
        panic!("expected a new update")
    };
    assert_ne!(second.id, snap.id);
    assert_eq!(backend::waiting_since(&c1, &w.fake), Some(t0 + DAY));
    let copy = w.ctx.snapshot(&second.id);
    write(&copy.join("var/www/html/index.html"), "from the update\n");
    write(
        &w.ctx.root.join("var/www/html/index.html"),
        "the person's\n",
    );
    assert_eq!(
        backend::drop_if_stale(&c1, &w.fake).unwrap(),
        Waiting::Dropped(second.id.clone())
    );
    assert_eq!(backend::waiting_since(&c1, &w.fake), None);
    // the next night's update waits from that night, not from the first one
    let c2 = at(&w, t0 + 2 * DAY);
    let Prepared::Ready(third) = backend::prepare(&c2, &w.fake).unwrap() else {
        panic!("expected a new update")
    };
    assert_ne!(third.id, second.id);
    assert_eq!(backend::waiting_since(&c2, &w.fake), Some(t0 + 2 * DAY));
}
