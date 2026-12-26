//! What the store shows before anyone searches: Flathub's app of the day and
//! picks of the week, the Snap Store's featured apps, Flathub's categories, and
//! one app's own page.
//!
//! A web service only says *which* apps to show. A Flathub app's name, words
//! and icon come from the catalogue flatpak already keeps on this computer
//! (and has checked the signature of), so looking at a Flathub app asks nobody
//! anything except for its pictures.

use crate::snap::{STORE_FIELDS, STORE_FIND_URL, installable_from_store};
use crate::web::{Answer, Ask, FetchError, Web};
use pikko_appsrc::details::CATEGORIES;
use pikko_appsrc::{AppRef, Details, Source, SourceBackend, SourceError};
use serde_json::{Value, json};

const FLATHUB: &str = "https://flathub.org/api/v2";
const DAY: i64 = 86_400;
const PICKS_MAX: usize = 5;
const FEATURED_MAX: usize = 12;
const CATEGORY_PAGE: usize = 60;
/// How wide the pictures at the top of the page are drawn, on a sharp screen.
const WIDE: u32 = 1248;
/// And the ones on an app's page.
const NARROW: u32 = 752;

/// An answer for the page, and the sources that had none.
pub struct Shown {
    pub value: Value,
    pub failed: Vec<(Source, SourceError)>,
}

pub struct Shelf {
    web: Web,
    now: i64,
}

/// `2026-12-25` for a moment.
pub fn utc_day(unix: i64) -> String {
    let z = unix.div_euclid(DAY) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn flathub_id(v: &Value) -> Option<String> {
    AppRef::parse(Source::Flatpak, v["app_id"].as_str()?)
        .ok()
        .map(|a| a.id)
}

fn ids_in(list: &Value, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in list.as_array().into_iter().flatten().filter_map(flathub_id) {
        if out.len() < max && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// What the three lists on the front page gave, and which sources failed.
#[derive(Default)]
struct Lists {
    old: bool,
    failed: Vec<(Source, SourceError)>,
}

impl Lists {
    fn fail(&mut self, source: Source, e: SourceError) {
        if !self.failed.iter().any(|(s, _)| *s == source) {
            self.failed.push((source, e));
        }
    }

    fn take(&mut self, source: Source, r: Result<Answer, SourceError>) -> Option<Value> {
        match r {
            Ok(a) => {
                self.old |= a.old;
                Some(a.value)
            }
            Err(e) => {
                self.fail(source, e);
                None
            }
        }
    }
}

impl Shelf {
    /// `now` is seconds since 1970. The day asked for is the UTC one: it is
    /// Flathub's, and it doesn't tell which time zone this computer is in.
    pub fn new(web: Web, now: i64) -> Shelf {
        Shelf { web, now }
    }

    /// The listing for the page. An icon that isn't in a local catalogue is
    /// fetched here; without one the page shows its plain icon.
    fn entry(&self, d: &Details) -> Value {
        let mut e = d.entry.clone();
        if e.icon.is_none()
            && let Some(url) = &d.icon_url
        {
            e.icon = self.web.picture(url).ok().map(|(file, _)| file);
        }
        json!(e)
    }

    /// One app with its first picture that can be had.
    fn card(&self, d: &Details) -> Value {
        let picture = d.pictures.iter().take(2).find_map(|p| {
            let (file, i) = self.web.picture(&p.best(WIDE)?.url).ok()?;
            Some(picture_json(&file, &p.caption, i.width, i.height))
        });
        json!({"entry": self.entry(d), "picture": picture})
    }

    pub fn today(&self, backends: &[Box<dyn SourceBackend>]) -> Result<Shown, SourceError> {
        let day = utc_day(self.now);
        let mut lists = Lists::default();
        let of_day = lists.take(
            Source::Flatpak,
            self.web.json(&Ask {
                source: Source::Flatpak,
                url: &format!("{FLATHUB}/app-picks/app-of-the-day/{day}"),
                key: "app-of-the-day",
                fresh: &|v, _| v["day"] == day.as_str(),
                good: &|v| flathub_id(v).is_some() && v["day"].is_string(),
            }),
        );
        let week = lists.take(
            Source::Flatpak,
            self.web.json(&Ask {
                source: Source::Flatpak,
                url: &format!("{FLATHUB}/app-picks/apps-of-the-week/{day}"),
                key: "apps-of-the-week",
                fresh: &|_, age| age < DAY / 2,
                good: &|v| v["apps"].is_array(),
            }),
        );
        let snaps = lists.take(
            Source::Snap,
            self.web.json(&Ask {
                source: Source::Snap,
                url: &format!("{STORE_FIND_URL}?featured=true&fields={STORE_FIELDS}"),
                key: "snap-featured",
                fresh: &|_, age| age < DAY,
                good: &|v| v["results"].is_array(),
            }),
        );

        let day_id = of_day.as_ref().and_then(flathub_id);
        let mut ids: Vec<String> = day_id.iter().cloned().collect();
        if let Some(v) = week {
            let picks = ids_in(&v["apps"], PICKS_MAX + 1);
            let picks = picks.into_iter().filter(|i| Some(i) != day_id.as_ref());
            ids.extend(picks.take(PICKS_MAX));
        }
        let mut apps = Vec::new();
        if !ids.is_empty() {
            match lookup(backends, Source::Flatpak, &ids) {
                Ok(v) => apps = v,
                Err(e) => lists.fail(Source::Flatpak, e),
            }
        }
        let (first, picks): (Vec<&Details>, Vec<&Details>) = apps
            .iter()
            .partition(|d| Some(&d.entry.app.id) == day_id.as_ref());
        let first = first.first().map(|d| self.card(d));
        let picks: Vec<Value> = picks.iter().map(|d| self.card(d)).collect();
        let featured: Vec<Value> = snaps
            .map(|v| installable_from_store(&v))
            .unwrap_or_default()
            .iter()
            .take(FEATURED_MAX)
            .map(|d| self.entry(d))
            .collect();
        self.web.trim();

        if first.is_none()
            && picks.is_empty()
            && featured.is_empty()
            && let Some((_, e)) = lists.failed.first()
        {
            return Err(e.clone());
        }
        Ok(Shown {
            value: json!({
                "day": of_day.map(|v| v["day"].clone()),
                "old": lists.old,
                "app_of_the_day": first,
                "picks": picks,
                "featured": featured,
            }),
            failed: lists.failed,
        })
    }

    /// The most installed apps of one of Flathub's categories, in its order.
    pub fn category(
        &self,
        backends: &[Box<dyn SourceBackend>],
        word: &str,
    ) -> Result<Value, SourceError> {
        if !CATEGORIES.contains(&word) {
            return Err(SourceError::NotFound);
        }
        let a = self.web.json(&Ask {
            source: Source::Flatpak,
            url: &format!("{FLATHUB}/collection/category/{word}?page=1&per_page={CATEGORY_PAGE}"),
            key: &format!("category-{word}"),
            fresh: &|_, age| age < DAY,
            good: &|v| v["hits"].is_array(),
        })?;
        let ids = ids_in(&a.value["hits"], CATEGORY_PAGE);
        let apps = lookup(backends, Source::Flatpak, &ids)?;
        Ok(json!({
            "category": word,
            "old": a.old,
            "apps": apps.iter().map(|d| json!(d.entry)).collect::<Vec<_>>(),
        }))
    }

    /// Everything on an app's page but its pictures, which can be slow; it
    /// says how many there are.
    pub fn details(
        &self,
        backends: &[Box<dyn SourceBackend>],
        app: &AppRef,
    ) -> Result<Value, SourceError> {
        let d = one(backends, app)?;
        let mut v = json!(d);
        v["entry"] = self.entry(&d);
        v["pictures"] = json!(d.pictures.len());
        Ok(v)
    }

    pub fn pictures(
        &self,
        backends: &[Box<dyn SourceBackend>],
        app: &AppRef,
    ) -> Result<Value, SourceError> {
        let d = one(backends, app)?;
        let mut out = Vec::new();
        let mut offline = false;
        for p in &d.pictures {
            let Some(file) = p.best(NARROW) else { continue };
            match self.web.picture(&file.url) {
                Ok((file, i)) => out.push(picture_json(&file, &p.caption, i.width, i.height)),
                Err(FetchError::Offline) => offline = true,
                Err(_) => {}
            }
        }
        self.web.trim();
        if out.is_empty() && offline {
            return Err(SourceError::Offline);
        }
        Ok(json!(out))
    }
}

fn picture_json(file: &std::path::Path, caption: &str, width: u32, height: u32) -> Value {
    json!({"file": file, "caption": caption, "width": width, "height": height})
}

fn lookup(
    backends: &[Box<dyn SourceBackend>],
    source: Source,
    ids: &[String],
) -> Result<Vec<Details>, SourceError> {
    backends
        .iter()
        .find(|b| b.source() == source)
        .ok_or(SourceError::Unavailable(source))?
        .details(ids)
}

fn one(backends: &[Box<dyn SourceBackend>], app: &AppRef) -> Result<Details, SourceError> {
    lookup(backends, app.source, std::slice::from_ref(&app.id))?
        .into_iter()
        .next()
        .ok_or(SourceError::NotFound)
}
