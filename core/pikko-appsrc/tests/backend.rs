use pikko_appsrc::{
    AppEntry, AppRef, InstallPlan, InstalledApp, Progress, Source, SourceBackend, SourceError,
};

fn every_variant() -> Vec<SourceError> {
    vec![
        SourceError::Unavailable(Source::Apt),
        SourceError::Unavailable(Source::Snap),
        SourceError::Unavailable(Source::Flatpak),
        SourceError::Offline,
        SourceError::DiskFull,
        SourceError::Interrupted,
        SourceError::NotFound,
        SourceError::Denied,
        SourceError::Busy,
        SourceError::SnapdReadyAppFailed,
        SourceError::UpToDate,
        SourceError::Changed,
        SourceError::Other("Something went wrong.".to_string()),
    ]
}

#[test]
fn error_display_is_plain_words() {
    for e in every_variant() {
        let s = e.to_string();
        assert!(!s.is_empty());
        for bad in [
            "/", "\\", "--", "sudo", "apt-get", "flatpak ", "snapd", "polkit", "dbus", "~", "$",
            "Error(", "{",
        ] {
            assert!(!s.contains(bad), "{e:?} says {s:?}, which contains {bad:?}");
        }
        assert!(s.ends_with('.'), "{s:?} should read as a sentence");
    }
    assert_eq!(SourceError::Offline.to_string(), "You're offline.");
    assert_eq!(
        SourceError::DiskFull.to_string(),
        "There isn't enough space."
    );
    assert_eq!(
        SourceError::Interrupted.to_string(),
        "The download stopped, so nothing was installed."
    );
}

#[test]
fn error_kinds_are_stable_words() {
    assert_eq!(SourceError::Offline.kind(), "offline");
    assert_eq!(SourceError::DiskFull.kind(), "disk_full");
    assert_eq!(
        SourceError::SnapdReadyAppFailed.kind(),
        "snapd_ready_app_failed"
    );
    assert_eq!(SourceError::Unavailable(Source::Snap).kind(), "unavailable");
}

struct Fake;
impl SourceBackend for Fake {
    fn source(&self) -> Source {
        Source::Flatpak
    }
    fn refresh(&self) -> Result<(), SourceError> {
        Ok(())
    }
    fn search(&self, _q: &str, _l: usize) -> Result<Vec<AppEntry>, SourceError> {
        Ok(vec![])
    }
    fn plan(&self, app: &AppRef) -> Result<InstallPlan, SourceError> {
        Ok(InstallPlan {
            app: app.clone(),
            name: "Fake".into(),
            download_size: 1,
            installed_size: 2,
            permissions: vec![],
            answers: vec![],
            needs_snapd: false,
            steps: vec![],
        })
    }
    fn install(&self, _a: &AppRef, p: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        p(Progress {
            step: "x".into(),
            percent: Some(50),
        });
        Ok(())
    }
    fn uninstall(&self, _a: &AppRef) -> Result<(), SourceError> {
        Ok(())
    }
    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        Ok(vec![])
    }
}

#[test]
fn the_trait_can_be_used_as_an_object_and_a_fake_works() {
    let b: Box<dyn SourceBackend> = Box::new(Fake);
    let app = AppRef::parse(Source::Flatpak, "org.example.App").unwrap();
    assert_eq!(b.plan(&app).unwrap().installed_size, 2);
    let mut seen = 0;
    b.install(&app, &mut |p| seen += p.percent.unwrap_or(0) as u32)
        .unwrap();
    assert_eq!(seen, 50);
}

#[test]
fn a_pin_is_three_exact_hashes() {
    use pikko_appsrc::Pin;
    let (a, b, c) = ("a".repeat(64), "0".repeat(64), "f".repeat(64));
    let pin = Pin::parse(&format!("{a}-{b}-{c}")).unwrap();
    assert_eq!((&pin.from, &pin.to, &pin.grants), (&a, &b, &c));
    assert_eq!(Pin::parse(&pin.to_string()), Some(pin));
    for bad in [
        String::new(),
        "latest".into(),
        format!("{a}-{b}"),
        format!("{a}-{b}-{c}-{c}"),
        format!("{a}-{b}-{}", "F".repeat(64)),
        format!("{a}-{b}-{}", "f".repeat(63)),
        format!("--{b}-{c}"),
    ] {
        assert_eq!(Pin::parse(&bad), None, "{bad}");
    }
}
