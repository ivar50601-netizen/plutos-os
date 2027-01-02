//! What the store shows before anyone searches: Flathub's app of the day and
//! picks of the week, the Snap Store's featured apps, Flathub's categories, and
//! one app's own page.
//!
//! A web service only says *which* apps to show. A Flathub app's name, words
//! and icon come from the catalogue flatpak already keeps on this computer
//! (and has checked the signature of), so looking at a Flathub app asks nobody
//! anything except for its pictures.

use crate::events::{Collection, Event, events};
use crate::ratings::{Rating, Ratings};
use crate::snap::{STORE_FIELDS, STORE_FIND_URL, installable_from_store};
use crate::web::{Answer, Ask, FetchError, LIST, Web};
use pikko_appsrc::details::{POPULAR, is_list, main_category};
use pikko_appsrc::{AppEntry, AppRef, Details, Source, SourceBackend, SourceError};
use serde_json::{Value, json};
use std::collections::HashMap;

const FLATHUB: &str = "https://flathub.org/api/v2";
const DAY: i64 = 86_400;
const PICKS_MAX: usize = 5;
const FEATURED_MAX: usize = 12;
const CATEGORY_PAGE: usize = 60;
/// More than the page shows: it leaves out those it has already shown.
const PICKED_MAX: usize = 12;
/// The lists that open with pictures, how many, and how many apps are tried
/// for them: at most that many requests, however long the list is.
const WITH_CARDS: [&str; 2] = [GAME, POPULAR];
const CARDS_MAX: usize = 3;
const CARD_TRIES: usize = 6;
/// The rows of a chart.
const CHART_MAX: usize = 10;
const GAME: &str = "game";
/// The events, and how many open with a picture: at most that many requests.
const EVENTS_MAX: usize = 24;
const EVENT_CARDS: usize = 6;
const EVENT_TRIES: usize = 8;
/// The new versions on Today, Games and Apps.
const NEWS_MAX: usize = 3;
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

fn event_json(e: &Event, picture: Option<Value>) -> Value {
    json!({
        "entry": e.app.entry,
        "version": e.release.version,
        "date_unix": e.date_unix,
        "week": e.week,
        "line": e.line,
        "notes": e.release.notes,
        "picture": picture,
    })
}

fn is_game(d: &Details) -> bool {
    main_category(&d.entry.categories) == Some(GAME)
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

    /// The first of an app's pictures that can be had, trying `tries`.
    fn picture_of(&self, d: &Details, tries: usize) -> Option<Value> {
        d.pictures.iter().take(tries).find_map(|p| {
            let (file, i) = self.web.picture(&p.best(WIDE)?.url).ok()?;
            Some(picture_json(&file, &p.caption, i.width, i.height))
        })
    }

    /// One app with its first picture that can be had.
    fn card(&self, d: &Details) -> Value {
        json!({"entry": self.entry(d), "picture": self.picture_of(d, 2)})
    }

    /// The first apps of a list that have a picture, for the top of its page.
    fn cards(&self, apps: &[Details]) -> Vec<Value> {
        let cards = apps
            .iter()
            .filter(|d| !d.pictures.is_empty())
            .take(CARD_TRIES)
            .filter_map(|d| {
                let picture = self.picture_of(d, 1)?;
                Some(json!({"entry": self.entry(d), "picture": picture}))
            })
            .take(CARDS_MAX)
            .collect();
        self.web.trim();
        cards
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
                limits: LIST,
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
                limits: LIST,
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
                limits: LIST,
            }),
        );

        let day_id = of_day.as_ref().and_then(flathub_id);
        let mut ids: Vec<String> = day_id.iter().cloned().collect();
        if let Some(v) = week {
            let picks = ids_in(&v["apps"], PICKS_MAX + 1);
            let picks = picks.into_iter().filter(|i| Some(i) != day_id.as_ref());
            ids.extend(picks.take(PICKS_MAX));
        }
        // The new versions are of the popular apps, a list everyone asks for.
        let popular = self.hits(POPULAR).map(|a| a.value).unwrap_or_default();
        let popular = ids_in(&popular["hits"], CATEGORY_PAGE);
        let mut wanted = ids.clone();
        wanted.extend(popular.iter().filter(|i| !ids.contains(i)).cloned());
        let mut found = Vec::new();
        if !wanted.is_empty() {
            match lookup(backends, Source::Flatpak, &wanted) {
                Ok(v) => found = v,
                Err(e) => lists.fail(Source::Flatpak, e),
            }
        }
        let news = self.news(found.iter().filter(|d| popular.contains(&d.entry.app.id)));
        let apps = found.iter().filter(|d| ids.contains(&d.entry.app.id));
        let (first, picks): (Vec<&Details>, Vec<&Details>) =
            apps.partition(|d| Some(&d.entry.app.id) == day_id.as_ref());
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
            && news.is_empty()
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
                "news": news,
                "featured": featured,
            }),
            failed: lists.failed,
        })
    }

    /// The most installed apps of one of Flathub's categories, or its popular
    /// apps of every category, in its order. Games and the popular apps come
    /// with pictures of the first few that have one.
    pub fn category(
        &self,
        backends: &[Box<dyn SourceBackend>],
        word: &str,
    ) -> Result<Value, SourceError> {
        let (old, apps) = self.list(backends, word)?;
        let (cards, news) = if WITH_CARDS.contains(&word) {
            let of_kind = apps.iter().filter(|d| word == GAME || !is_game(d));
            (self.cards(&apps), self.news(of_kind))
        } else {
            (Vec::new(), Vec::new())
        };
        Ok(json!({
            "category": word,
            "old": old,
            "cards": cards,
            "news": news,
            "apps": apps.iter().map(|d| json!(d.entry)).collect::<Vec<_>>(),
        }))
    }

    /// The newest versions among these apps, without pictures.
    fn news<'a>(&self, apps: impl Iterator<Item = &'a Details>) -> Vec<Value> {
        let all = events(apps, self.now);
        let first = all.iter().take(NEWS_MAX);
        first.map(|e| event_json(e, None)).collect()
    }

    /// The new versions of the popular apps and games, the first few with a
    /// picture, and our own collections. Which apps is what everyone gets, so
    /// the pictures asked for are the same for everyone too.
    pub fn events(
        &self,
        backends: &[Box<dyn SourceBackend>],
        collections: &[Collection],
    ) -> Result<Value, SourceError> {
        let mut old = false;
        let mut failed = None;
        let mut ids: Vec<String> = Vec::new();
        for word in [POPULAR, GAME] {
            match self.hits(word) {
                Ok(a) => {
                    old |= a.old;
                    let more = ids_in(&a.value["hits"], CATEGORY_PAGE);
                    ids.extend(
                        more.into_iter()
                            .filter(|i| !ids.contains(i))
                            .collect::<Vec<_>>(),
                    );
                }
                Err(e) => failed = Some(e),
            }
        }
        if ids.is_empty()
            && let Some(e) = failed
        {
            return Err(e);
        }
        let mut wanted = ids.clone();
        for id in collections.iter().flat_map(|c| &c.apps) {
            if !wanted.contains(id) {
                wanted.push(id.clone());
            }
        }
        let apps = lookup(backends, Source::Flatpak, &wanted)?;
        let mut all = events(
            apps.iter().filter(|d| ids.contains(&d.entry.app.id)),
            self.now,
        );
        all.truncate(EVENTS_MAX);
        let (mut cards, mut tries) = (0, 0);
        let shown: Vec<Value> = all
            .iter()
            .map(|e| {
                let mut picture = None;
                if cards < EVENT_CARDS && tries < EVENT_TRIES && !e.app.pictures.is_empty() {
                    tries += 1;
                    picture = self.picture_of(e.app, 1);
                    cards += usize::from(picture.is_some());
                }
                event_json(e, picture)
            })
            .collect();
        self.web.trim();
        let collections: Vec<Value> = collections
            .iter()
            .map(|c| {
                let of = |id: &String| apps.iter().find(|d| d.entry.app.id == *id);
                let apps: Vec<&AppEntry> = c.apps.iter().filter_map(of).map(|d| &d.entry).collect();
                json!({"title": c.title, "line": c.line, "apps": apps})
            })
            .collect();
        Ok(json!({"old": old, "events": shown, "collections": collections}))
    }

    /// The same request for everyone, whatever is installed.
    fn list(
        &self,
        backends: &[Box<dyn SourceBackend>],
        word: &str,
    ) -> Result<(bool, Vec<Details>), SourceError> {
        let a = self.hits(word)?;
        let ids = ids_in(&a.value["hits"], CATEGORY_PAGE);
        Ok((a.old, lookup(backends, Source::Flatpak, &ids)?))
    }

    fn hits(&self, word: &str) -> Result<Answer, SourceError> {
        if !is_list(word) {
            return Err(SourceError::NotFound);
        }
        let place = if word == POPULAR {
            POPULAR.to_owned()
        } else {
            format!("category/{word}")
        };
        self.web.json(&Ask {
            source: Source::Flatpak,
            url: &format!("{FLATHUB}/collection/{place}?page=1&per_page={CATEGORY_PAGE}"),
            key: &format!("category-{word}"),
            fresh: &|_, age| age < DAY,
            good: &|v| v["hits"].is_array(),
            limits: LIST,
        })
    }

    /// The most installed games, or apps that aren't games, over the last
    /// month, and the highest rated among them. The lists are those of the
    /// Games and Apps pages. `rated` is null when there are no ratings to be
    /// had; the installs are shown all the same.
    pub fn charts(
        &self,
        backends: &[Box<dyn SourceBackend>],
        games: bool,
    ) -> Result<Value, SourceError> {
        let a = self.hits(if games { GAME } else { POPULAR })?;
        let mut ids: Vec<String> = Vec::new();
        let mut installs: HashMap<String, u64> = HashMap::new();
        for hit in a.value["hits"].as_array().into_iter().flatten() {
            let (Some(id), Some(n)) = (flathub_id(hit), hit["installs_last_month"].as_u64()) else {
                continue;
            };
            let is_game = hit["main_categories"] == GAME;
            if ids.len() < CATEGORY_PAGE && (games || !is_game) && !installs.contains_key(&id) {
                ids.push(id.clone());
                installs.insert(id, n);
            }
        }
        // The sort is stable: with as many installs Flathub's order stays.
        ids.sort_by_key(|id| std::cmp::Reverse(installs[id]));
        let apps = lookup(backends, Source::Flatpak, &ids)?;
        let ratings = Ratings::load(&self.web).ok();
        let rated = ratings.as_ref().map(|r| {
            let mut rated: Vec<(Rating, &Details)> = apps
                .iter()
                .filter_map(|d| Some((r.of(&d.entry.app.id)?, d)))
                .collect();
            rated.sort_by(|(a, _), (b, _)| {
                let by_stars = b.average.total_cmp(&a.average);
                by_stars.then(b.count.cmp(&a.count))
            });
            let rows = rated.iter().take(CHART_MAX);
            rows.map(|(r, d)| json!({"entry": d.entry, "rating": r.json()}))
                .collect::<Vec<_>>()
        });
        let most = apps.iter().take(CHART_MAX);
        Ok(json!({
            "old": a.old || ratings.is_some_and(|r| r.old()),
            "installed": most
                .map(|d| json!({"entry": d.entry, "installs": installs[&d.entry.app.id]}))
                .collect::<Vec<_>>(),
            "rated": rated,
        }))
    }

    /// An app's stars, or null. Only Flathub's ids are the service's own: an
    /// Ubuntu app's id has lost its ending here, and a snap is filed under a
    /// number. For those nothing is asked.
    pub fn rating(&self, app: &AppRef) -> Result<Value, SourceError> {
        if app.source != Source::Flatpak {
            return Ok(Value::Null);
        }
        Ok(json!(
            Ratings::load(&self.web)?.of(&app.id).map(|r| r.json())
        ))
    }

    /// Popular apps of the kinds the person already has, most shared kind
    /// first. What is installed is only compared here, on this computer: the
    /// one thing asked for is the popular list everyone gets. Snaps are left
    /// out, as their kinds would have to be asked for one by one.
    pub fn picked(&self, backends: &[Box<dyn SourceBackend>]) -> Result<Value, SourceError> {
        let mut have: Vec<AppRef> = Vec::new();
        let mut kinds: HashMap<&'static str, usize> = HashMap::new();
        for b in backends.iter().filter(|b| b.source() != Source::Snap) {
            let Ok(installed) = b.installed() else {
                continue;
            };
            let ids: Vec<String> = installed.iter().map(|i| i.app.id.clone()).collect();
            have.extend(installed.into_iter().map(|i| i.app));
            for d in b.details(&ids).unwrap_or_default() {
                if let Some(k) = main_category(&d.entry.categories) {
                    *kinds.entry(k).or_default() += 1;
                }
            }
        }
        if kinds.is_empty() {
            return Ok(json!([]));
        }
        let (_, popular) = self.list(backends, POPULAR)?;
        let mut picks: Vec<(usize, &Details)> = popular
            .iter()
            .filter(|d| !have.contains(&d.entry.app))
            .filter_map(|d| Some((*kinds.get(main_category(&d.entry.categories)?)?, d)))
            .collect();
        // The sort is stable: within a kind Flathub's order stays.
        picks.sort_by_key(|(shared, _)| std::cmp::Reverse(*shared));
        let picks = picks.iter().take(PICKED_MAX);
        Ok(json!(
            picks.map(|(_, d)| json!(d.entry)).collect::<Vec<_>>()
        ))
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
