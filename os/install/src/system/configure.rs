//! `Configure`: make the copied system this computer's. Steps are numbered
//! units (a resume skips the finished ones); the account step is run every
//! time so a password typed again after a resume is the one that is set.

use super::account::create_account;
use super::{check_target, fail, run_ok};
use crate::journal::InstallJournal;
use crate::plan::{Mode, SUBVOLS};
use crate::secrets::SecretKind;
use crate::stages::{Ctx, PauseReason, Stage, StageError, StageId};
use pikko_os_core::Runner;
use std::path::{Path, PathBuf};

/// SP3's per-user first-run reads this.
pub const FIRST_RUN_MARKER: &str = "etc/pikko/first-run";
/// Task 39's `Safety`: full snapshots are on only when this exists.
pub const SNAPUP_MARKER: &str = "var/lib/pikko/snapup/enabled";

/// Pikko's `grub.cfg` is written by the installer and holds the Windows entry, the try-once
/// logic and recovery. Ubuntu's own tools would replace it with a generated menu: the kernel
/// hook `zz-update-grub`, grub-common's triggers and `pikko-boot-theme` all end in `update-grub`,
/// and grub-efi's postinst runs `grub-install`. The target therefore gets these four paths
/// diverted (`dpkg-divert --rename`, so a later upgrade of the grub packages keeps the diversion)
/// and a small script put in their place. The menu needs no regeneration: kernels are named by
/// the `vmlinuz` / `initrd.img` links in `/boot/roots/<name>`, which the kernel hook keeps.
const GRUB_NOOP_WORDS: &str =
    "Plutos OS keeps its own boot menu in /boot/grub/grub.cfg, so nothing was changed.";

const UPDATE_GRUB_STUB: &str = "#!/bin/sh\n# Plutos OS: replaces update-grub (the original is /usr/sbin/<name>.distrib).\necho \"$(basename \"$0\"): Plutos OS keeps its own boot menu in /boot/grub/grub.cfg, so nothing was changed.\" >&2\nexit 0\n";

/// Writing a menu (`-o`) is refused; printing one to the screen is left alone.
const GRUB_MKCONFIG_STUB: &str = "#!/bin/sh\n# Plutos OS: grub-mkconfig must not replace Plutos's own menu. The original is /usr/sbin/grub-mkconfig.distrib.\nprev=\nfor a in \"$@\"; do\n  case \"$prev$a\" in\n    -o*|--output*|-o|--output) echo \"grub-mkconfig: Plutos OS keeps its own boot menu in /boot/grub/grub.cfg, so nothing was written.\" >&2; exit 0 ;;\n  esac\n  prev=\n  case \"$a\" in -o|--output) prev=$a ;; esac\ndone\nexec /usr/sbin/grub-mkconfig.distrib \"$@\"\n";

/// Package maintainer scripts (grub-efi's postinst on an upgrade) must not lay a new GRUB over
/// Pikko's ESP layout; a person running it by hand still can.
const GRUB_INSTALL_STUB: &str = "#!/bin/sh\n# Plutos OS: grub-install run by a package script is a no-op. The original is /usr/sbin/grub-install.distrib.\nif [ -n \"${DPKG_MAINTSCRIPT_NAME:-}\" ]; then\n  echo \"grub-install: Plutos OS manages its own boot loader, so the package script's run was skipped.\" >&2\n  exit 0\nfi\nexec /usr/sbin/grub-install.distrib \"$@\"\n";

const GRUB_DIVERTS: [(&str, &str); 4] = [
    ("usr/sbin/update-grub", UPDATE_GRUB_STUB),
    ("usr/sbin/update-grub2", UPDATE_GRUB_STUB),
    ("usr/sbin/grub-mkconfig", GRUB_MKCONFIG_STUB),
    ("usr/sbin/grub-install", GRUB_INSTALL_STUB),
];

/// Answers for grub-efi's postinst: no firmware entry, no extra removable-media copy.
const GRUB_DEBCONF: &str = "grub-efi-amd64 grub2/update_nvram boolean false\ngrub-efi-amd64 grub2/force_efi_extra_removable boolean false\ngrub-efi-amd64 grub-efi/install_devices string \n";

/// Run in the new system by `drivers`, and once at first start by `pikko-drivers.service`
/// when the computer was offline. `ubuntu-drivers install` takes Canonical's prebuilt, signed
/// `linux-modules-nvidia-*` packages, which load under Secure Boot with no key to enrol. With
/// Secure Boot on, a DKMS build (nvidia-dkms-*, broadcom-sta-dkms) would be unsigned and would
/// not load, so it is removed again and the run counts as failed.
const DRIVERS_SCRIPT: &str = r#"#!/bin/sh
# Pikko OS: installs the graphics and Wi-Fi drivers this computer needs.
marker=/var/lib/pikko/install-drivers
result=/var/lib/pikko/drivers-result
mode=${1:-install}
export DEBIAN_FRONTEND=noninteractive
secure_boot() {
  f=$(ls /sys/firmware/efi/efivars/SecureBoot-* 2>/dev/null | head -n 1)
  [ -n "$f" ] && [ "$(od -An -t u1 -j4 -N1 "$f" | tr -d ' ')" = 1 ]
}
notify() {
  for d in /run/user/*; do
    [ -S "$d/bus" ] || continue
    u=$(id -nu "$(basename "$d")" 2>/dev/null) || continue
    runuser -u "$u" -- env DBUS_SESSION_BUS_ADDRESS="unix:path=$d/bus" notify-send "Plutos OS" "$1" || true
  done
}
if [ "$mode" = firstboot ]; then
  # Wait for a connection; with none the marker stays and the next start tries again.
  nm-online -q -t 60 || exit 0
fi
ok=1
apt-get update -q || true
ubuntu-drivers install || ok=0
if secure_boot; then
  bad=$(dpkg-query -W -f='${db:Status-Abbrev} ${Package}\n' 'nvidia-dkms-*' broadcom-sta-dkms 2>/dev/null | awk '$1=="ii"{print $2}')
  if [ -n "$bad" ]; then
    echo "pikko-drivers: Secure Boot is on, so unsigned driver builds were removed: $bad" >&2
    apt-get purge -y $bad || true
    ok=0
  fi
fi
mkdir -p /var/lib/pikko
if [ "$ok" = 1 ]; then echo ok > "$result"; else echo failed > "$result"; fi
if [ "$mode" = firstboot ]; then
  rm -f "$marker"
  if [ "$ok" = 1 ]; then
    notify "The graphics and Wi-Fi drivers for this computer are installed. Restart to start using them."
  else
    notify "The graphics and Wi-Fi drivers could not be installed. Everything still works with the standard drivers."
  fi
fi
[ "$ok" = 1 ]
"#;

const DRIVERS_UNIT: &str = "[Unit]\nDescription=Install the graphics and Wi-Fi drivers once the computer is online\nConditionPathExists=/var/lib/pikko/install-drivers\nWants=network-online.target\nAfter=network-online.target\n\n[Service]\nType=oneshot\nExecStart=/usr/lib/pikko/install-drivers firstboot\nTimeoutStartSec=30min\n\n[Install]\nWantedBy=multi-user.target\n";

/// The installer's note for the last page (Settings ini read by pikko-finish.qml).
pub const RESULT_FILE: &str = "/run/pikko-installer/result.ini";

const NEEDS: &[SecretKind] = &[SecretKind::AccountPassword];

pub struct Configure {
    pub target: PathBuf,
    /// The live session's NetworkManager connections.
    pub nm_source: PathBuf,
    /// Where picture names are looked up (a name has no slash).
    pub picture_dir: PathBuf,
    /// Where the post-install driver note is left for the last page.
    pub result_path: PathBuf,
}

impl Configure {
    pub fn new(target: PathBuf) -> Configure {
        Configure {
            target,
            nm_source: PathBuf::from("/etc/NetworkManager/system-connections"),
            picture_dir: PathBuf::from("/usr/share/pixmaps/faces"),
            result_path: PathBuf::from(RESULT_FILE),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mount {
    /// Inside the target, "/" for the root.
    pub at: String,
    pub dev: String,
    pub fstype: String,
    pub subvol: Option<String>,
}

fn unescape(s: &str) -> String {
    // `findmnt -r` writes a space as \x20.
    s.replace("\\x20", " ")
}

/// `findmnt -rn -o TARGET,SOURCE,FSTYPE,OPTIONS --submounts <target>`: real
/// file systems only, the way they are mounted now.
pub(crate) fn parse_mounts(text: &str, target: &str) -> Vec<Mount> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        if f.len() < 4 {
            continue;
        }
        let (tgt, src, fst, opts) = (unescape(f[0]), f[1], f[2], f[3]);
        if !matches!(fst, "btrfs" | "ext4" | "ext3" | "ext2" | "xfs" | "vfat") {
            continue;
        }
        let Some(rel) = tgt.strip_prefix(target) else {
            continue;
        };
        let at = if rel.is_empty() {
            "/".to_string()
        } else {
            rel.to_string()
        };
        if !at.starts_with('/') || !src.starts_with("/dev/") {
            continue;
        }
        let dev = src.split('[').next().unwrap_or(src).to_string();
        let subvol = opts
            .split(',')
            .find_map(|o| o.strip_prefix("subvol="))
            .map(|v| v.trim_start_matches('/').to_string());
        out.push(Mount {
            at,
            dev,
            fstype: fst.to_string(),
            subvol,
        });
    }
    out.sort_by_key(|m| (m.at.matches('/').count(), m.at.clone()));
    out
}

fn blkid(r: &dyn Runner, dev: &str) -> Result<String, StageError> {
    let o = run_ok(r, &["blkid", "-o", "value", "-s", "UUID", dev], None)?;
    let u = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if u.is_empty() || !u.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(fail("a partition has no UUID, so fstab cannot name it"));
    }
    Ok(u)
}

fn put(path: &Path, body: &str) -> Result<(), StageError> {
    crate::disk::write_atomic(path, body)
        .map_err(|e| fail(format!("cannot write {}: {e}", path.display())))
}

/// Mounts the chroot tools need, undone when dropped.
struct ChrootMounts {
    dirs: Vec<String>,
}

impl ChrootMounts {
    fn new(r: &dyn Runner, target: &str) -> Result<ChrootMounts, StageError> {
        let mut m = ChrootMounts { dirs: vec![] };
        for d in ["dev", "proc", "sys"] {
            let dst = format!("{target}/{d}");
            let busy = matches!(r.run(&["mountpoint", "-q", &dst]), Ok(o) if o.status.success());
            if busy {
                continue;
            }
            std::fs::create_dir_all(&dst).map_err(|e| fail(format!("cannot make {dst}: {e}")))?;
            run_ok(r, &["mount", "--rbind", &format!("/{d}"), &dst], None)?;
            m.dirs.push(dst.clone());
            // Nothing done in here may travel back out to the live system.
            run_ok(r, &["mount", "--make-rslave", &dst], None)?;
        }
        Ok(m)
    }

    fn release(self, r: &dyn Runner) {
        for d in self.dirs.iter().rev() {
            let _ = r.run(&["umount", "-R", d]);
        }
    }
}

/// `sfdisk -d` names a partition's GPT type GUID: Microsoft basic data or Microsoft reserved
/// means Windows was on the drive (a Linux install never makes either).
fn has_windows_partitions(dump: &str) -> bool {
    let d = dump.to_ascii_lowercase();
    d.contains("ebd0a0a2-b9e5-4433-87c0-68b6b72699c7")
        || d.contains("e3c9e316-0b5c-4db8-817d-f92df00215ae")
}

fn valid_hostname(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 63
        && !h.starts_with('-')
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn safe_word(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '-' | '.' | '/' | '@' | '+' | ':' | '(' | ')')
        })
        && !s.contains("..")
}

impl Configure {
    fn t(&self, rel: &str) -> PathBuf {
        self.target.join(rel)
    }

    fn mounts(&self, r: &dyn Runner) -> Result<Vec<Mount>, StageError> {
        let t = self.target.to_string_lossy().into_owned();
        let o = run_ok(
            r,
            &[
                "findmnt",
                "-rn",
                "-o",
                "TARGET,SOURCE,FSTYPE,OPTIONS",
                "--submounts",
                &t,
            ],
            None,
        )?;
        let ms = parse_mounts(&String::from_utf8_lossy(&o.stdout), &t);
        if !ms.iter().any(|m| m.at == "/") {
            return Err(fail(
                "the target is not mounted, so fstab cannot be written",
            ));
        }
        Ok(ms)
    }

    fn fstab_and_crypttab(&self, ctx: &mut Ctx, ms: &[Mount]) -> Result<(), StageError> {
        let mut fstab = String::from(
            "# Written by the Plutos OS installer. Devices by UUID; the root subvolume is chosen\n\
             # on the kernel command line, so this one file serves every root.\n",
        );
        for m in ms {
            let uuid = blkid(ctx.runner, &m.dev)?;
            let (opts, pass) = match m.fstype.as_str() {
                "btrfs" => match (m.at.as_str(), m.subvol.as_deref()) {
                    ("/", None | Some("@")) => ("defaults".to_string(), 0),
                    (_, Some(s)) => (format!("subvol={s}"), 0),
                    (_, None) => ("defaults".to_string(), 0),
                },
                "vfat" => ("umask=0077".to_string(), 1),
                _ => ("defaults".to_string(), if m.at == "/" { 1 } else { 2 }),
            };
            fstab.push_str(&format!(
                "UUID={uuid} {} {} {opts} 0 {pass}\n",
                m.at, m.fstype
            ));
        }
        put(&self.t("etc/fstab"), &fstab)?;
        let root = ms
            .iter()
            .find(|m| m.at == "/")
            .ok_or_else(|| fail("no root"))?;
        if let Some(name) = root.dev.strip_prefix("/dev/mapper/") {
            let o = run_ok(ctx.runner, &["cryptsetup", "status", name], None)?;
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            let dev = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("device:"))
                .map(|d| d.trim().to_string())
                .ok_or_else(|| fail("cryptsetup does not say which partition is encrypted"))?;
            let uuid = blkid(ctx.runner, &dev)?;
            put(
                &self.t("etc/crypttab"),
                &format!("{name} UUID={uuid} none luks,discard\n"),
            )?;
        } else if ctx.journal.answers.encrypt {
            return Err(fail(
                "encryption was chosen but the root is not on a mapper device",
            ));
        }
        Ok(())
    }

    fn names_and_locale(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let a = ctx.journal.answers.clone();
        if !valid_hostname(&a.hostname) {
            return Err(fail("the computer name has characters a name cannot have"));
        }
        put(&self.t("etc/hostname"), &format!("{}\n", a.hostname))?;
        put(
            &self.t("etc/hosts"),
            &format!(
                "127.0.0.1 localhost\n127.0.1.1 {}\n::1 localhost ip6-localhost ip6-loopback\n",
                a.hostname
            ),
        )?;
        if !safe_word(&a.locale) || !safe_word(&a.keyboard) || !safe_word(&a.timezone) {
            return Err(fail(
                "the language, keyboard or time zone has odd characters",
            ));
        }
        put(
            &self.t("etc/default/locale"),
            &format!("LANG={}\n", a.locale),
        )?;
        let (layout, variant) = a
            .keyboard
            .split_once(':')
            .unwrap_or((a.keyboard.as_str(), ""));
        put(
            &self.t("etc/default/keyboard"),
            &format!(
                "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"{layout}\"\nXKBVARIANT=\"{variant}\"\nXKBOPTIONS=\"\"\nBACKSPACE=\"guess\"\n"
            ),
        )?;
        put(&self.t("etc/timezone"), &format!("{}\n", a.timezone))?;
        let lt = self.t("etc/localtime");
        let _ = std::fs::remove_file(&lt);
        std::os::unix::fs::symlink(format!("/usr/share/zoneinfo/{}", a.timezone), &lt)
            .map_err(|e| fail(format!("cannot set the time zone: {e}")))?;
        let t = self.target.to_string_lossy().into_owned();
        if self.t("usr/sbin/locale-gen").exists() {
            let loc = a.locale.clone();
            run_ok(ctx.runner, &["chroot", &t, "locale-gen", &loc], None)?;
        }
        Ok(())
    }

    fn account(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let pw = ctx
            .secrets
            .get(SecretKind::AccountPassword)
            .ok_or_else(|| StageError::Paused(PauseReason::NeedSecrets(NEEDS.to_vec())))?;
        let a = &ctx.journal.answers;
        create_account(ctx.runner, &self.target, &a.login, &a.full_name, pw)
    }

    /// The live session's passwordless sudo, its installer polkit rule and its
    /// dconf default belong to the live boot only. The installed system must
    /// never have them, so they are removed from the target and the live unit is
    /// masked there (the unit also needs the casper medium to run at all).
    fn retire_live(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        for f in [
            "etc/sudoers.d/99-pikko-live",
            "etc/polkit-1/rules.d/49-pikko-live-installer.rules",
            "etc/dconf/db/pikko.d/00-live",
            "etc/systemd/system/multi-user.target.wants/pikko-live-config.service",
        ] {
            let _ = std::fs::remove_file(self.t(f));
        }
        let units = self.t("etc/systemd/system");
        std::fs::create_dir_all(&units)
            .map_err(|e| fail(format!("cannot make /etc/systemd/system: {e}")))?;
        let l = units.join("pikko-live-config.service");
        let _ = std::fs::remove_file(&l);
        #[cfg(unix)]
        std::os::unix::fs::symlink("/dev/null", &l)
            .map_err(|e| fail(format!("cannot mask pikko-live-config.service: {e}")))?;
        ctx.log(
            "live session: passwordless sudo and live-only rules removed; pikko-live-config masked",
        );
        Ok(())
    }

    /// "Get test builds": what `pikko updates channel testing` writes, so the new system follows
    /// the testing suite of the Pikko apt site: the
    /// source (the stable source's address and key, suite testing) and the unattended-upgrades
    /// pattern. Nothing is written unless the person ticked the box.
    fn testing_channel(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        if !ctx.journal.answers.testing {
            return Ok(());
        }
        let stable = std::fs::read_to_string(self.t("etc/apt/sources.list.d/pikko.sources"))
            .unwrap_or_default();
        let field = |name: &str, default: &str| {
            let prefix = format!("{name}:");
            stable
                .lines()
                .take_while(|l| !l.trim().is_empty())
                .find_map(|l| l.strip_prefix(prefix.as_str()))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        let (uri, key) = (
            field(
                "URIs",
                "https://plutos-operating-system.github.io/plutos-os",
            ),
            field("Signed-By", "/etc/apt/keyrings/pikko.gpg"),
        );
        put(
            &self.t("etc/apt/sources.list.d/pikko-testing.sources"),
            &format!(
                "# Written by the installer (Get test builds). Remove with: sudo pikko updates channel stable\nTypes: deb\nURIs: {uri}\nSuites: testing\nComponents: main\nSigned-By: {key}\n"
            ),
        )?;
        put(
            &self.t("etc/apt/apt.conf.d/54pikko-testing-channel"),
            "// Written by the installer (Get test builds). Lets unattended-upgrades install the\n// Pikko test builds. Remove with: sudo pikko updates channel stable\nUnattended-Upgrade::Origins-Pattern {\n\t\"origin=Pikko,codename=testing\";\n};\n",
        )?;
        ctx.log(
            "updates: this computer follows the testing channel (the person asked for test builds)",
        );
        Ok(())
    }

    fn icon(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let a = ctx.journal.answers.clone();
        let Some(pic) = a.picture.filter(|p| !p.is_empty()) else {
            return Ok(());
        };
        if pic.contains('/') || pic.contains("..") {
            return Err(fail("the picture name must be a plain file name"));
        }
        let src = self.picture_dir.join(&pic);
        if !src.is_file() {
            ctx.log("account picture not found; the default picture is used");
            return Ok(());
        }
        let dir = self.t("var/lib/AccountsService");
        std::fs::create_dir_all(dir.join("icons"))
            .map_err(|e| fail(format!("no icons folder: {e}")))?;
        let dst = dir.join("icons").join(&a.login);
        std::fs::copy(&src, &dst).map_err(|e| fail(format!("cannot copy the picture: {e}")))?;
        put(
            &dir.join("users").join(&a.login),
            &format!(
                "[User]\nIcon=/var/lib/AccountsService/icons/{}\nSystemAccount=false\n",
                a.login
            ),
        )
    }

    /// Wi-Fi and wired connections as NetworkManager keeps them. `install`
    /// copies each file with mode 0600; their contents never pass through us.
    fn network(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let Ok(rd) = std::fs::read_dir(&self.nm_source) else {
            return Ok(());
        };
        let dst_dir = self.t("etc/NetworkManager/system-connections");
        std::fs::create_dir_all(&dst_dir)
            .map_err(|e| fail(format!("no connections folder: {e}")))?;
        let dd = dst_dir.to_string_lossy().into_owned();
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".nmconnection") && !n.contains('/'))
            .collect();
        names.sort();
        for n in &names {
            let src = self.nm_source.join(n).to_string_lossy().into_owned();
            let dst = format!("{dd}/{n}");
            run_ok(
                ctx.runner,
                &[
                    "install", "-m", "0600", "-o", "root", "-g", "root", "--", &src, &dst,
                ],
                None,
            )?;
        }
        ctx.log(format!("network: {} connections copied", names.len()));
        Ok(())
    }

    /// Builds the initramfs for every kernel in the target's `/boot`. The image ships the kernel
    /// but may ship no initramfs, and `update-initramfs -u` has nothing to update then, so a
    /// kernel without one gets `-c` (the image ships none), and one with one gets `-u`. With no kernel
    /// found `-c -k all` runs, and the Bootloader stage reports the missing kernel in plain words.
    fn initramfs(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let t = self.target.to_string_lossy().into_owned();
        let boot = self.t("boot");
        let mut versions: Vec<String> = std::fs::read_dir(&boot)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .strip_prefix("vmlinuz-")
                            .filter(|v| safe_word(v))
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        versions.sort();
        if versions.is_empty() {
            run_ok(
                ctx.runner,
                &["chroot", &t, "update-initramfs", "-c", "-k", "all"],
                None,
            )?;
            return Ok(());
        }
        for v in &versions {
            let mode = if boot.join(format!("initrd.img-{v}")).exists() {
                "-u"
            } else {
                "-c"
            };
            run_ok(
                ctx.runner,
                &["chroot", &t, "update-initramfs", mode, "-k", v],
                None,
            )?;
            // the /boot/vmlinuz and /boot/initrd.img links must point at files that exist now
            run_ok(
                ctx.runner,
                &[
                    "chroot",
                    &t,
                    "linux-update-symlinks",
                    "install",
                    v,
                    &format!("/boot/vmlinuz-{v}"),
                ],
                None,
            )?;
        }
        Ok(())
    }

    /// Diverts the tools that would overwrite Pikko's menu or boot loader (see `GRUB_DIVERTS`).
    /// Idempotent: adding an identical diversion again is a no-op, and the stubs are rewritten.
    fn guard_boot_tools(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let t = self.target.to_string_lossy().into_owned();
        for (path, stub) in GRUB_DIVERTS {
            let abs = format!("/{path}");
            run_ok(
                ctx.runner,
                &[
                    "chroot",
                    &t,
                    "dpkg-divert",
                    "--local",
                    "--rename",
                    "--divert",
                    &format!("{abs}.distrib"),
                    "--add",
                    &abs,
                ],
                None,
            )?;
            let dst = self.t(path);
            // the diverted original may have been a symlink (update-grub2): never write through it
            let _ = std::fs::remove_file(&dst);
            put(&dst, stub)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| fail(format!("cannot make {} runnable: {e}", dst.display())))?;
            }
        }
        // Best effort: a missing debconf only means the stubs are the one line of defence.
        let _ = ctx.runner.run_with_stdin(
            &["chroot", &t, "debconf-set-selections"],
            GRUB_DEBCONF.as_bytes(),
        );
        ctx.log(GRUB_NOOP_WORDS);
        Ok(())
    }

    fn snapper(&self, ctx: &mut Ctx, btrfs_root: bool) -> Result<(), StageError> {
        if !btrfs_root || self.t("etc/snapper/configs/root").exists() {
            return Ok(());
        }
        // On the R3 layout @snapshots is already mounted at /.snapshots, and `snapper
        // create-config` would try to make that folder itself. The Task 5 spike wrote the
        // config by hand instead (template with SUBVOLUME="/", SNAPPER_CONFIGS="root");
        // create-config stays only as the fallback when the image has no template.
        let tpl = self.t("usr/share/snapper/config-templates/default");
        if let Ok(body) = std::fs::read_to_string(&tpl) {
            let mut cfg: Vec<String> = body
                .lines()
                .filter(|l| !l.trim_start().starts_with("SUBVOLUME="))
                .map(str::to_string)
                .collect();
            cfg.push("SUBVOLUME=\"/\"".to_string());
            std::fs::create_dir_all(self.t("etc/snapper/configs"))
                .map_err(|e| fail(format!("cannot make /etc/snapper/configs: {e}")))?;
            put(
                &self.t("etc/snapper/configs/root"),
                &(cfg.join("\n") + "\n"),
            )?;
            let dflt = self.t("etc/default/snapper");
            let old = std::fs::read_to_string(&dflt).unwrap_or_default();
            let mut lines: Vec<String> = old
                .lines()
                .filter(|l| !l.trim_start().starts_with("SNAPPER_CONFIGS="))
                .map(str::to_string)
                .collect();
            lines.push("SNAPPER_CONFIGS=\"root\"".to_string());
            std::fs::create_dir_all(self.t("etc/default"))
                .map_err(|e| fail(format!("cannot make /etc/default: {e}")))?;
            put(&dflt, &(lines.join("\n") + "\n"))?;
            ctx.log("snapper: root config written from the template");
            return Ok(());
        }
        let t = self.target.to_string_lossy().into_owned();
        run_ok(
            ctx.runner,
            &[
                "chroot",
                &t,
                "snapper",
                "--no-dbus",
                "-c",
                "root",
                "create-config",
                "/",
            ],
            None,
        )?;
        Ok(())
    }

    /// Decision: on a full-snapshot (R3 btrfs) install every package update goes through
    /// `pikko-snapup`, which prepares it in a snapshot, tries it once and falls back. Ubuntu's
    /// `apt-daily-upgrade` (unattended-upgrades run in place on the live root) would bypass the
    /// snapshot and the rollback, so its timer and service are masked and
    /// `APT::Periodic::Unattended-Upgrade` is set to "0". `apt-daily` (the list refresh) stays.
    /// `pikko-snapup` runs `unattended-upgrade` itself inside the snapshot, which does not read
    /// that setting, and still uses the `52pikko-auto-updates` origin rules. Installs that are
    /// not R3 btrfs keep Ubuntu's unattended-upgrades (package safety only, as logged).
    fn route_updates_through_snapup(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let units = self.t("etc/systemd/system");
        std::fs::create_dir_all(&units)
            .map_err(|e| fail(format!("cannot make /etc/systemd/system: {e}")))?;
        for u in ["apt-daily-upgrade.timer", "apt-daily-upgrade.service"] {
            let l = units.join(u);
            let _ = std::fs::remove_file(&l);
            #[cfg(unix)]
            std::os::unix::fs::symlink("/dev/null", &l)
                .map_err(|e| fail(format!("cannot mask {u}: {e}")))?;
        }
        put(
            &self.t("etc/apt/apt.conf.d/53pikko-updates-via-snapup"),
            "// Written by the Plutos installer: updates are prepared by pikko-snapup in a snapshot,\n// not installed in place on the running system.\nAPT::Periodic::Unattended-Upgrade \"0\";\n",
        )?;
        ctx.log("updates: apt-daily-upgrade masked; pikko-snapup installs updates");
        Ok(())
    }

    /// Proprietary graphics and Wi-Fi drivers, only when the person ticked the box. Online:
    /// `ubuntu-drivers install` runs now in the new system (see `DRIVERS_SCRIPT`). Offline: a
    /// marker and a oneshot unit do it once at the first start that has a connection. Either way
    /// a failure never fails the install: it is logged and left as a note for the last page.
    fn drivers(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        if !ctx.journal.answers.drivers {
            return Ok(());
        }
        let outcome = match self.drivers_setup(ctx) {
            Ok(o) => o,
            Err(e) => {
                ctx.log(format!("drivers: could not be set up ({e:?}); not fatal"));
                "failed"
            }
        };
        ctx.log(format!("drivers: {outcome}"));
        let _ = self.note("drivers", outcome);
        Ok(())
    }

    fn drivers_setup(&self, ctx: &mut Ctx) -> Result<&'static str, StageError> {
        let t = self.target.to_string_lossy().into_owned();
        let script = self.t("usr/lib/pikko/install-drivers");
        let marker = self.t("var/lib/pikko/install-drivers");
        for d in [script.parent(), marker.parent()].into_iter().flatten() {
            std::fs::create_dir_all(d)
                .map_err(|e| fail(format!("cannot make {}: {e}", d.display())))?;
        }
        put(&script, DRIVERS_SCRIPT)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| fail(format!("cannot make the driver script runnable: {e}")))?;
        }
        put(
            &self.t("etc/systemd/system/pikko-drivers.service"),
            DRIVERS_UNIT,
        )?;
        let wants = self.t("etc/systemd/system/multi-user.target.wants");
        std::fs::create_dir_all(&wants)
            .map_err(|e| fail(format!("cannot make the wants folder: {e}")))?;
        let link = wants.join("pikko-drivers.service");
        let _ = std::fs::remove_file(&link);
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/systemd/system/pikko-drivers.service", &link)
            .map_err(|e| fail(format!("cannot enable pikko-drivers.service: {e}")))?;

        let online =
            matches!(ctx.runner.run(&["nm-online", "-q", "-t", "5"]), Ok(o) if o.status.success());
        if !online {
            put(&marker, "pending\n")?;
            ctx.log("drivers: no network now; they install once at the first start that is online");
            return Ok("later");
        }
        // The new system's resolv.conf points into /run/systemd/resolve; lend it the live one.
        let live = Path::new("/run/systemd/resolve");
        let dst = self.t("run/systemd/resolve");
        let lent = live.is_dir()
            && std::fs::create_dir_all(&dst).is_ok()
            && run_ok(
                ctx.runner,
                &[
                    "mount",
                    "--bind",
                    "/run/systemd/resolve",
                    &dst.to_string_lossy(),
                ],
                None,
            )
            .is_ok();
        let res = run_ok(
            ctx.runner,
            &["chroot", &t, "/usr/lib/pikko/install-drivers", "install"],
            None,
        );
        if lent {
            let _ = ctx.runner.run(&["umount", &dst.to_string_lossy()]);
        }
        match res {
            Ok(_) => Ok("ok"),
            Err(e) => {
                // Try once more at the first start; the note tells the person.
                ctx.log(format!("drivers: install failed in the new system: {e:?}"));
                put(&marker, "pending\n")?;
                Ok("failed")
            }
        }
    }

    /// One line the last page shows. Best effort: nothing depends on it.
    fn note(&self, key: &str, value: &str) -> std::io::Result<()> {
        if let Some(d) = self.result_path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&self.result_path, format!("[pikko]\n{key}={value}\n"))
    }

    /// Dual boot clock. Windows keeps the hardware clock (RTC) in local time; Linux keeps it in
    /// UTC. With both on one computer, whichever starts second shows the wrong time until it
    /// re-syncs. The usual remedy (Ubuntu's old installer, ubiquity, did exactly this when it
    /// found Windows) is to put Linux on local time too, which is what `timedatectl
    /// set-local-rtc 1` writes: the word LOCAL on the third line of /etc/adjtime. Done here
    /// offline, since the target is not running. Replace mode wipes Windows, so it keeps the
    /// default (UTC, no file). Beside always has Windows; Advanced only when the drive's
    /// original partition table held Microsoft partition types.
    fn rtc_clock(&self, ctx: &mut Ctx) -> Result<(), StageError> {
        let j = &ctx.journal;
        let windows = match &j.mode {
            Mode::Beside { .. } => true,
            Mode::Replace { .. } => false,
            Mode::Advanced => has_windows_partitions(&j.original.ptable_dump),
        };
        if !windows {
            ctx.log("clock: no Windows kept, the hardware clock stays in UTC");
            return Ok(());
        }
        put(&self.t("etc/adjtime"), "0.000000 0 0\n0\nLOCAL\n")?;
        ctx.log("clock: Windows is on this drive, so the hardware clock is kept in local time");
        Ok(())
    }

    fn markers(&self, ctx: &mut Ctx, ms: &[Mount]) -> Result<(), StageError> {
        put(&self.t(FIRST_RUN_MARKER), "pending\n")?;
        let root_btrfs = ms.iter().any(|m| m.at == "/" && m.fstype == "btrfs");
        let r3 = root_btrfs
            && SUBVOLS.iter().filter(|s| **s != "@").all(|s| {
                ms.iter()
                    .any(|m| m.fstype == "btrfs" && m.subvol.as_deref() == Some(*s))
            });
        if r3 {
            put(&self.t(SNAPUP_MARKER), "full-snapshots\n")?;
            self.route_updates_through_snapup(ctx)?;
        } else {
            ctx.log("not the R3 btrfs layout: updates are package safety only");
        }
        Ok(())
    }
}

impl Stage for Configure {
    fn id(&self) -> StageId {
        StageId::Configure
    }

    fn needs(&self, _: &InstallJournal) -> &'static [SecretKind] {
        NEEDS
    }

    fn run(&self, ctx: &mut Ctx, resume_from: u64) -> Result<(), StageError> {
        check_target(&self.target)?;
        let t = self.target.to_string_lossy().into_owned();
        let ms = self.mounts(ctx.runner)?;
        let btrfs_root = ms.iter().any(|m| m.at == "/" && m.fstype == "btrfs");
        let mut unit = 0u64;
        macro_rules! step {
            ($body:expr) => {{
                unit += 1;
                if unit > resume_from {
                    $body?;
                    ctx.report(unit)?;
                }
            }};
        }
        step!(self.fstab_and_crypttab(ctx, &ms));
        step!(self.names_and_locale(ctx));
        // Always: a password typed again after a resume is the one that is set.
        self.account(ctx)?;
        // Always, and not a counted step: it only removes files, so it is safe
        // to repeat and does not move the resume points of a saved install.
        self.retire_live(ctx)?;
        // Also always and not counted: two small files, the same ones every time.
        self.testing_channel(ctx)?;
        unit += 1;
        ctx.report(unit.max(resume_from))?;
        step!(self.icon(ctx));
        step!(self.network(ctx));
        // The tools below run inside the new system.
        let mounts = ChrootMounts::new(ctx.runner, &t)?;
        let res = (|| -> Result<(), StageError> {
            step!(self.snapper(ctx, btrfs_root));
            step!(self.initramfs(ctx));
            step!(self.guard_boot_tools(ctx));
            step!(self.drivers(ctx));
            Ok(())
        })();
        mounts.release(ctx.runner);
        res?;
        step!(self.rtc_clock(ctx));
        step!(self.markers(ctx, &ms));
        Ok(())
    }

    fn safe_point(&self) -> bool {
        true
    }
}
