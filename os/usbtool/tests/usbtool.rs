use pikko_usbtool::devices::{LSBLK_ARGV, LinuxDevices, parse_lsblk};
use pikko_usbtool::verify::{VerifyError, verify_with_key};
use pikko_usbtool::write::{Confirm, Target, WriteError, write_with};
use pikko_usbtool::{Devices, Http, UsbDevice, latest_release, user_agent};
use std::cell::{Cell, RefCell};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

// ---------------------------------------------------------------- helpers

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(7) % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    pikko_usbtool::verify::hex(&Sha256::digest(bytes))
}

struct Signed {
    dir: tempfile::TempDir,
    iso: PathBuf,
    sums: PathBuf,
    sig: PathBuf,
    key: minisign_verify::PublicKey,
}

fn sign_with(kp: &minisign::KeyPair, data: &[u8]) -> String {
    minisign::sign(Some(&kp.pk), &kp.sk, Cursor::new(data), None, None)
        .unwrap()
        .into_string()
}

fn signed_set(iso_bytes: &[u8]) -> Signed {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("pikko-os-0.0.0-amd64.iso");
    std::fs::write(&iso, iso_bytes).unwrap();
    let sums_text = format!("{}  pikko-os-0.0.0-amd64.iso\n", sha(iso_bytes));
    let sums = dir.path().join("SHA256SUMS");
    std::fs::write(&sums, &sums_text).unwrap();
    let sig = dir.path().join("SHA256SUMS.minisig");
    std::fs::write(&sig, sign_with(&kp, sums_text.as_bytes())).unwrap();
    let key = minisign_verify::PublicKey::from_base64(&kp.pk.to_base64()).unwrap();
    Signed {
        dir,
        iso,
        sums,
        sig,
        key,
    }
}

fn stick(name: &str, size: u64) -> UsbDevice {
    UsbDevice {
        id: "/dev/test-stick".into(),
        name: name.into(),
        size_bytes: size,
        removable: true,
        is_system: false,
    }
}

fn confirm(s: &str) -> Confirm {
    Confirm {
        typed_device_name: s.into(),
    }
}

/// A disk in memory. `corrupt_at` flips one byte in the block written at that offset.
#[derive(Clone)]
struct MemDisk {
    data: Rc<RefCell<Vec<u8>>>,
    opens_for_write: Rc<Cell<u32>>,
    corrupt_at: Option<usize>,
    sector: usize,
    /// Buffer address alignment the handle demands (unbuffered Windows I/O).
    align: usize,
    /// Models the OS page cache: every write also lands here as written, and reads are served
    /// from it until a handle calls `drop_cache`.
    cache: Option<Rc<RefCell<Option<Vec<u8>>>>>,
}

impl MemDisk {
    fn new(size: usize) -> Self {
        MemDisk {
            data: Rc::new(RefCell::new(vec![0xEE; size])),
            opens_for_write: Rc::new(Cell::new(0)),
            corrupt_at: None,
            sector: 1,
            align: 1,
            cache: None,
        }
    }
    fn opener(&self) -> impl Fn(&UsbDevice, bool) -> io::Result<Box<dyn Target>> + '_ {
        move |_d, write| {
            if write {
                self.opens_for_write.set(self.opens_for_write.get() + 1);
            }
            Ok(Box::new(MemHandle {
                disk: self.clone(),
                pos: 0,
            }) as Box<dyn Target>)
        }
    }
}

struct MemHandle {
    disk: MemDisk,
    pos: usize,
}

impl Read for MemHandle {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let d = self.disk.data.borrow();
        let cached = self.disk.cache.as_ref().and_then(|c| c.borrow().clone());
        let d: &Vec<u8> = cached.as_ref().unwrap_or(&d);
        assert_eq!(buf.len() % self.disk.sector, 0, "read not sector aligned");
        assert_eq!(
            buf.as_ptr() as usize % self.disk.align,
            0,
            "read buffer misaligned"
        );
        let n = buf.len().min(d.len().saturating_sub(self.pos));
        buf[..n].copy_from_slice(&d[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Write for MemHandle {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        assert_eq!(buf.len() % self.disk.sector, 0, "write not sector aligned");
        assert_eq!(
            buf.as_ptr() as usize % self.disk.align,
            0,
            "write buffer misaligned"
        );
        let mut d = self.disk.data.borrow_mut();
        d[self.pos..self.pos + buf.len()].copy_from_slice(buf);
        if let Some(c) = &self.disk.cache {
            let mut c = c.borrow_mut();
            let v = c.get_or_insert_with(|| vec![0xEE; d.len()]);
            v[self.pos..self.pos + buf.len()].copy_from_slice(buf);
        }
        if let Some(at) = self.disk.corrupt_at
            && at >= self.pos
            && at < self.pos + buf.len()
        {
            d[at] ^= 0x01;
        }
        self.pos += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for MemHandle {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if let SeekFrom::Start(p) = to {
            self.pos = p as usize;
        }
        Ok(self.pos as u64)
    }
}

impl Target for MemHandle {
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn sector(&self) -> usize {
        self.disk.sector
    }
    fn align(&self) -> usize {
        self.disk.align
    }
    fn drop_cache(&mut self) -> io::Result<()> {
        if let Some(c) = &self.disk.cache {
            *c.borrow_mut() = None;
        }
        Ok(())
    }
}

fn never_opened(_: &UsbDevice, _: bool) -> io::Result<Box<dyn Target>> {
    panic!("the disk must not be opened");
}

// ---------------------------------------------------------------- verify

#[test]
fn good_image_verifies() {
    let s = signed_set(&pattern(100_000));
    assert_eq!(verify_with_key(&s.key, &s.iso, &s.sums, &s.sig), Ok(()));
}

#[test]
fn flipped_byte_fails_verify() {
    let s = signed_set(&pattern(100_000));
    let mut bytes = std::fs::read(&s.iso).unwrap();
    bytes[50_000] ^= 0x01;
    std::fs::write(&s.iso, bytes).unwrap();
    assert_eq!(
        verify_with_key(&s.key, &s.iso, &s.sums, &s.sig),
        Err(VerifyError::ImageDamaged)
    );
}

#[test]
fn wrong_signature_fails_verify() {
    let s = signed_set(&pattern(10_000));
    // A signature over the same list, made by someone else.
    let other = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    std::fs::write(&s.sig, sign_with(&other, &std::fs::read(&s.sums).unwrap())).unwrap();
    assert_eq!(
        verify_with_key(&s.key, &s.iso, &s.sums, &s.sig),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn edited_checksum_list_fails_verify() {
    let s = signed_set(&pattern(10_000));
    // The attacker swaps both the image and its listed hash; the signature no longer fits.
    let evil = pattern(10_001);
    std::fs::write(&s.iso, &evil).unwrap();
    std::fs::write(
        &s.sums,
        format!("{}  pikko-os-0.0.0-amd64.iso\n", sha(&evil)),
    )
    .unwrap();
    assert_eq!(
        verify_with_key(&s.key, &s.iso, &s.sums, &s.sig),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn image_not_in_signed_list_fails_verify() {
    let s = signed_set(&pattern(10_000));
    let renamed: PathBuf = s.dir.path().join("pikko-os-9.9.9-amd64.iso");
    std::fs::copy(&s.iso, &renamed).unwrap();
    assert!(matches!(
        verify_with_key(&s.key, &renamed, &s.sums, &s.sig),
        Err(VerifyError::NotListed(_))
    ));
}

#[test]
fn garbage_signature_file_fails_verify() {
    let s = signed_set(&pattern(10_000));
    std::fs::write(&s.sig, "not a signature").unwrap();
    assert_eq!(
        verify_with_key(&s.key, &s.iso, &s.sums, &s.sig),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn tool_without_embedded_key_refuses_everything() {
    // No os/keys/pikko-image.pub at build time means no key and a refusal, never a pass.
    if pikko_usbtool::key::EMBEDDED_B64.is_none() {
        let s = signed_set(&pattern(1000));
        assert_eq!(
            pikko_usbtool::verify(&s.iso, &s.sums, &s.sig),
            Err(VerifyError::NoKey)
        );
    }
}

// ---------------------------------------------------------------- write

#[test]
fn never_writes_to_system_disk() {
    let s = signed_set(&pattern(4096));
    let mut dev = stick("Test Stick", 1 << 20);
    dev.is_system = true;
    let r = write_with(&s.iso, &dev, &confirm("Test Stick"), &|_| {}, &never_opened);
    assert_eq!(r, Err(WriteError::SystemDisk));
    // Even when it also claims to be removable and the name is right, and even through the public entry point.
    let r = pikko_usbtool::write(&s.iso, &dev, &confirm("Test Stick"), &|_| {});
    assert_eq!(r, Err(WriteError::SystemDisk));
}

#[test]
fn never_writes_to_fixed_disk() {
    let s = signed_set(&pattern(4096));
    let mut dev = stick("Internal", 1 << 20);
    dev.removable = false;
    assert_eq!(
        write_with(&s.iso, &dev, &confirm("Internal"), &|_| {}, &never_opened),
        Err(WriteError::NotRemovable)
    );
}

#[test]
fn public_write_refuses_a_disk_that_is_not_listed() {
    let s = signed_set(&pattern(4096));
    let dev = stick("Made Up", 1 << 20);
    let r = pikko_usbtool::write(&s.iso, &dev, &confirm("Made Up"), &|_| {});
    assert_eq!(r, Err(WriteError::UnknownDevice));
}

#[test]
fn typed_name_must_match_exactly() {
    let s = signed_set(&pattern(4096));
    let dev = stick("SanDisk Ultra", 1 << 20);
    for typed in [
        "sandisk ultra",
        "SanDisk Ultra ",
        " SanDisk Ultra",
        "SanDisk",
        "",
        "SanDisk  Ultra",
    ] {
        let r = write_with(&s.iso, &dev, &confirm(typed), &|_| {}, &never_opened);
        assert_eq!(r, Err(WriteError::NameMismatch), "typed {typed:?}");
    }
    let disk = MemDisk::new(1 << 20);
    assert_eq!(
        write_with(
            &s.iso,
            &dev,
            &confirm("SanDisk Ultra"),
            &|_| {},
            &disk.opener()
        ),
        Ok(())
    );
}

#[test]
fn readback_bypasses_the_cache_so_a_failing_stick_is_caught() {
    let bytes = pattern(3 * (1 << 20) + 12_345);
    let s = signed_set(&bytes);
    let dev = stick("Bad Stick", 8 << 20);
    let mut disk = MemDisk::new(8 << 20);
    disk.corrupt_at = Some(2 * (1 << 20) + 17);
    disk.cache = Some(Rc::new(RefCell::new(None)));
    let r = write_with(&s.iso, &dev, &confirm("Bad Stick"), &|_| {}, &disk.opener());
    assert_eq!(r, Err(WriteError::ReadbackMismatch));
}

#[test]
fn readback_mismatch_is_reported() {
    let bytes = pattern(3 * (1 << 20) + 12_345);
    let s = signed_set(&bytes);
    let dev = stick("Bad Stick", 8 << 20);
    let mut disk = MemDisk::new(8 << 20);
    disk.corrupt_at = Some(2 * (1 << 20) + 17); // one byte in the third block
    let r = write_with(&s.iso, &dev, &confirm("Bad Stick"), &|_| {}, &disk.opener());
    assert_eq!(r, Err(WriteError::ReadbackMismatch));
}

#[test]
fn good_write_is_byte_identical_and_reports_progress() {
    let bytes = pattern(3 * (1 << 20) + 12_345);
    let s = signed_set(&bytes);
    let dev = stick("Good Stick", 8 << 20);
    let disk = MemDisk::new(8 << 20);
    let seen = RefCell::new(Vec::new());
    write_with(
        &s.iso,
        &dev,
        &confirm("Good Stick"),
        &|n| seen.borrow_mut().push(n),
        &disk.opener(),
    )
    .unwrap();
    let d = disk.data.borrow();
    assert_eq!(&d[..bytes.len()], &bytes[..]);
    assert!(
        d[bytes.len()..].iter().all(|b| *b == 0xEE),
        "nothing past the image is touched"
    );
    let seen = seen.into_inner();
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(*seen.last().unwrap(), bytes.len() as u64);
}

#[test]
fn raw_drives_get_sector_sized_io() {
    let bytes = pattern((1 << 20) + 700);
    let s = signed_set(&bytes);
    let dev = stick("Raw Stick", 4 << 20);
    let mut disk = MemDisk::new(4 << 20);
    disk.sector = 512;
    write_with(&s.iso, &dev, &confirm("Raw Stick"), &|_| {}, &disk.opener()).unwrap();
    assert_eq!(&disk.data.borrow()[..bytes.len()], &bytes[..]);
}

#[test]
fn image_larger_than_the_disk_is_refused_before_opening() {
    let s = signed_set(&pattern(10_000));
    let dev = stick("Tiny", 5_000);
    assert!(matches!(
        write_with(&s.iso, &dev, &confirm("Tiny"), &|_| {}, &never_opened),
        Err(WriteError::TooSmall { .. })
    ));
}

// ---------------------------------------------------------------- devices

const LSBLK: &str = r#"{"blockdevices":[
 {"name":"nvme0n1","path":"/dev/nvme0n1","size":512110190592,"rm":false,"hotplug":false,"type":"disk","model":"Samsung SSD","vendor":null,"tran":"nvme","mountpoints":[null],
  "children":[{"name":"nvme0n1p1","path":"/dev/nvme0n1p1","size":1,"rm":false,"hotplug":false,"type":"part","mountpoints":["/boot/efi"]},
              {"name":"nvme0n1p2","path":"/dev/nvme0n1p2","size":1,"rm":false,"hotplug":false,"type":"part","mountpoints":["/"]}]},
 {"name":"sda","path":"/dev/sda","size":15500000000,"rm":true,"hotplug":true,"type":"disk","model":"Ultra  Fit","vendor":"SanDisk ","tran":"usb","mountpoints":[null],
  "children":[{"name":"sda1","path":"/dev/sda1","size":15000000000,"rm":true,"hotplug":true,"type":"part","mountpoints":["/media/me/DATA"]}]},
 {"name":"sdb","path":"/dev/sdb","size":32000000000,"rm":"1","hotplug":"1","type":"disk","model":"Rootstick","vendor":"Acme","tran":"usb","mountpoints":[null],
  "children":[{"name":"sdb1","path":"/dev/sdb1","size":1,"rm":true,"hotplug":true,"type":"part","mountpoints":["/"]}]},
 {"name":"sdc","path":"/dev/sdc","size":2000000000000,"rm":false,"hotplug":true,"type":"disk","model":"eSATA bay","vendor":"X","tran":"sata","mountpoints":[null]},
 {"name":"loop0","path":"/dev/loop0","size":1,"rm":false,"hotplug":false,"type":"loop","mountpoints":["/snap/core"]}
]}"#;

#[test]
fn lsblk_finds_usb_sticks_and_marks_system_disks() {
    let devs = parse_lsblk(LSBLK);
    let ids: Vec<_> = devs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        ids,
        ["/dev/sda", "/dev/sdb"],
        "internal, eSATA and loop devices are not offered"
    );
    assert_eq!(devs[0].name, "SanDisk Ultra Fit");
    assert_eq!(devs[0].size_bytes, 15_500_000_000);
    assert!(
        !devs[0].is_system,
        "a stick with a mounted data partition is still a stick"
    );
    assert!(
        devs[1].is_system,
        "a disk holding / is the system disk even over USB"
    );
    assert!(devs.iter().all(|d| d.removable));
}

#[test]
fn lsblk_garbage_gives_no_devices() {
    assert!(parse_lsblk("not json").is_empty());
    assert!(parse_lsblk("{}").is_empty());
}

#[test]
fn linux_backend_uses_the_fixed_argv_only() {
    let seen: RefCell<Vec<Vec<String>>> = RefCell::new(Vec::new());
    let be = LinuxDevices::new(|argv: &[&str]| {
        seen.borrow_mut()
            .push(argv.iter().map(|s| s.to_string()).collect());
        Some(LSBLK.to_string())
    });
    assert_eq!(be.removable().len(), 2);
    let seen = seen.into_inner();
    assert_eq!(seen.len(), 1);
    assert_eq!(&seen[0][..4], ["lsblk", "-J", "-b", "-o"]);
    assert_eq!(
        seen[0],
        LSBLK_ARGV.iter().map(|s| s.to_string()).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------- release check

type Call = (String, Vec<(String, String)>);

struct FakeHttp {
    answer: String,
    seen: RefCell<Vec<Call>>,
}

impl Http for FakeHttp {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>, String> {
        self.seen.borrow_mut().push((
            url.into(),
            headers
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        ));
        Ok(self.answer.clone().into_bytes())
    }
}

fn release_json(pre: bool) -> String {
    format!(
        r#"{{"tag_name":"v0.3.0","prerelease":{pre},"draft":false,"assets":[
 {{"name":"pikko-os-0.3.0-amd64.iso","browser_download_url":"https://example.invalid/iso"}},
 {{"name":"SHA256SUMS","browser_download_url":"https://example.invalid/sums"}},
 {{"name":"SHA256SUMS.minisig","browser_download_url":"https://example.invalid/sig"}},
 {{"name":"pikko_0.3.0_amd64.deb","browser_download_url":"https://example.invalid/deb"}}]}}"#
    )
}

#[test]
fn release_check_sends_only_user_agent() {
    let http = FakeHttp {
        answer: release_json(false),
        seen: RefCell::new(Vec::new()),
    };
    let a = latest_release(&http).unwrap();
    let seen = http.seen.borrow();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].0.ends_with("/releases/latest"));
    assert_eq!(
        seen[0].1,
        vec![(
            "User-Agent".to_string(),
            format!("pikko-usb/{}", env!("CARGO_PKG_VERSION"))
        )]
    );
    assert_eq!(user_agent(), seen[0].1[0].1);
    assert_eq!(a.tag, "v0.3.0");
    assert_eq!(a.iso_name, "pikko-os-0.3.0-amd64.iso");
    assert_eq!(
        (a.iso_url.as_str(), a.sums_url.as_str(), a.sig_url.as_str()),
        (
            "https://example.invalid/iso",
            "https://example.invalid/sums",
            "https://example.invalid/sig"
        )
    );
}

#[test]
fn prerelease_is_ignored_and_missing_assets_are_plain_errors() {
    let http = FakeHttp {
        answer: release_json(true),
        seen: RefCell::new(Vec::new()),
    };
    assert!(latest_release(&http).is_err());
    let http = FakeHttp {
        answer: r#"{"tag_name":"v1","assets":[]}"#.into(),
        seen: RefCell::new(Vec::new()),
    };
    assert!(latest_release(&http).is_err());
    let http = FakeHttp {
        answer: "nope".into(),
        seen: RefCell::new(Vec::new()),
    };
    assert!(latest_release(&http).is_err());
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[test]
fn unbuffered_handles_get_aligned_buffers() {
    // Windows NO_BUFFERING demands the buffer address, not just the length, be sector aligned.
    let bytes = pattern((1 << 20) + 700);
    let s = signed_set(&bytes);
    let dev = stick("Raw Stick", 4 << 20);
    let mut disk = MemDisk::new(4 << 20);
    disk.sector = 512;
    disk.align = 1 << 20; // far stricter than any allocator hands out by chance
    write_with(&s.iso, &dev, &confirm("Raw Stick"), &|_| {}, &disk.opener()).unwrap();
    assert_eq!(&disk.data.borrow()[..bytes.len()], &bytes[..]);
}

// ---------------------------------------------------------------- command line

fn run_cli(args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_pikko-usb"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn cli_help_prints_the_usage_on_stdout_and_exits_0() {
    for flag in ["--help", "-h"] {
        let out = run_cli(&[flag]);
        assert_eq!(out.status.code(), Some(0), "{flag}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(
            stdout.starts_with("usage: pikko-usb --list\n"),
            "{flag}: {stdout}"
        );
        assert!(out.stderr.is_empty(), "{flag}");
    }
}

#[test]
fn cli_unknown_option_prints_the_usage_on_stderr_and_exits_2() {
    for args in [&["--nope"][..], &[][..], &["--help", "extra"][..]] {
        let out = run_cli(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.starts_with("usage: pikko-usb --list\n"),
            "{args:?}: {stderr}"
        );
    }
}
