//! The typed preferences backend. A page names a [`PrefKey`] from the closed
//! list and a value; this module checks the value, writes it through a
//! [`PrefStore`] and tells the page when a setting changes anywhere else.
//! The page never supplies a schema, a key string or a path.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use pikko_app_bridge::{PrefValue as Wire, SettingsEvent};
use pikko_syscore::prefs::{KEYS_OWNED_ELSEWHERE, PrefError, PrefKey, PrefValue, validate};
use pikko_syscore::wallpaper::is_photo_name;

use super::EventSink;

/// How long the page's own write is remembered so its echo can be dropped.
pub const ECHO_WINDOW: Duration = Duration::from_millis(200);

/// Somewhere settings live.
pub trait PrefStore {
    /// The stored value, or `None` when the key's schema is not installed.
    fn get(&self, k: PrefKey) -> Option<PrefValue>;
    /// Writes the value (already checked by the caller). Writing the value
    /// that is already stored changes nothing.
    fn set(&self, k: PrefKey, v: PrefValue) -> Result<(), PrefError>;
    /// Calls `cb` with the key after any change to it, whoever made it.
    fn watch(&self, cb: Box<dyn Fn(PrefKey)>);
}

/// A write this backend just made, kept for [`ECHO_WINDOW`].
struct Recent {
    key: PrefKey,
    value: PrefValue,
    at: Instant,
}

struct Inner {
    store: Rc<dyn PrefStore>,
    recent: RefCell<Vec<Recent>>,
    sink: RefCell<Option<Rc<dyn EventSink>>>,
}

impl Inner {
    /// The store says `k` changed: tell the page, unless this backend made
    /// exactly this change a moment ago (the one echo is dropped).
    fn changed(&self, k: PrefKey) {
        let Some(value) = self.store.get(k) else {
            return;
        };
        {
            let mut recent = self.recent.borrow_mut();
            recent.retain(|r| r.at.elapsed() < ECHO_WINDOW);
            if let Some(i) = recent.iter().position(|r| r.key == k && r.value == value) {
                recent.remove(i);
                return;
            }
        }
        let event = SettingsEvent::Pref {
            key: k,
            value: Wire::from_sys(&value),
        };
        if let (Ok(json), Some(sink)) = (serde_json::to_string(&event), self.sink.borrow().clone())
        {
            sink.emit(k.spec().key, &json);
        }
    }

    /// One key: a no-op when the stored value is already `v`.
    fn write(&self, k: PrefKey, v: PrefValue) -> Result<(), PrefError> {
        if self.store.get(k).as_ref() == Some(&v) {
            return Ok(());
        }
        // Noted before the write: a store may call back before `set` returns.
        self.recent.borrow_mut().push(Recent {
            key: k,
            value: v.clone(),
            at: Instant::now(),
        });
        let r = self.store.set(k, v.clone());
        if r.is_err() {
            let mut recent = self.recent.borrow_mut();
            if let Some(i) = recent.iter().rposition(|x| x.key == k && x.value == v) {
                recent.remove(i);
            }
        }
        r
    }
}

pub struct Prefs {
    inner: Rc<Inner>,
}

impl Prefs {
    pub fn new(store: Rc<dyn PrefStore>) -> Prefs {
        let inner = Rc::new(Inner {
            store: store.clone(),
            recent: RefCell::new(Vec::new()),
            sink: RefCell::new(None),
        });
        let weak = Rc::downgrade(&inner);
        store.watch(Box::new(move |k| {
            if let Some(i) = weak.upgrade() {
                i.changed(k);
            }
        }));
        Prefs { inner }
    }

    /// Where `Pref` events go (the current window's page).
    pub fn set_sink(&self, sink: Rc<dyn EventSink>) {
        *self.inner.sink.borrow_mut() = Some(sink);
    }

    pub fn get(&self, k: PrefKey) -> Result<PrefValue, String> {
        self.inner
            .store
            .get(k)
            .ok_or_else(|| PrefError::NotInstalled.to_string())
    }

    /// Checks `v` against the key's type and range, then writes it. Reduce
    /// motion writes both of its keys (it also turns animations off).
    pub fn set(&self, k: PrefKey, v: PrefValue) -> Result<(), PrefError> {
        validate(k, &v)?;
        // A photo is only ever named by the host-issued name of a kept one.
        if k == PrefKey::WallpaperPhoto && !matches!(&v, PrefValue::Str(s) if is_photo_name(s)) {
            return Err(PrefError::BadName);
        }
        if k != PrefKey::ReduceMotion {
            return self.inner.write(k, v);
        }
        let PrefValue::Bool(on) = v else {
            return Err(PrefError::WrongType);
        };
        let before = self.inner.store.get(k);
        self.inner.write(k, PrefValue::Bool(on))?;
        if let Err(e) = self
            .inner
            .write(PrefKey::EnableAnimations, PrefValue::Bool(!on))
        {
            // Both or neither: put the first one back.
            if let Some(old) = before {
                let _ = self.inner.write(k, old);
            }
            return Err(e);
        }
        Ok(())
    }
}

/// The real store: GSettings. A key whose schema is not installed (for
/// example one that SP2 or SP3 ships later) reads as `None` and refuses
/// writes in plain words.
pub struct GSettingsStore {
    cache: RefCell<HashMap<&'static str, Option<gio::Settings>>>,
    /// Where the values are kept: GSettings' own place, unless a test gives
    /// one (a memory backend).
    backend: Option<gio::SettingsBackend>,
}

impl GSettingsStore {
    pub fn new() -> GSettingsStore {
        GSettingsStore {
            cache: RefCell::new(HashMap::new()),
            backend: None,
        }
    }

    /// The installed schemas, with the values kept in `backend`.
    pub fn with_backend(backend: gio::SettingsBackend) -> GSettingsStore {
        GSettingsStore {
            cache: RefCell::new(HashMap::new()),
            backend: Some(backend),
        }
    }

    /// The `gio::Settings` for the key's schema, only when that schema and
    /// key are installed (`Settings::new` would abort on a missing schema).
    fn settings(&self, k: PrefKey) -> Option<gio::Settings> {
        use gio::prelude::*;
        let spec = k.spec();
        let found = self
            .cache
            .borrow_mut()
            .entry(spec.schema)
            .or_insert_with(|| {
                let source = gio::SettingsSchemaSource::default()?;
                let schema = source.lookup(spec.schema, true)?;
                Some(match &self.backend {
                    Some(b) => gio::Settings::new_full(&schema, Some(b), None),
                    None => gio::Settings::new(spec.schema),
                })
            })
            .clone()?;
        let schema_has_key = found
            .settings_schema()
            .map(|s| s.has_key(spec.key))
            .unwrap_or(false);
        schema_has_key.then_some(found)
    }
}

impl Default for GSettingsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PrefStore for GSettingsStore {
    fn get(&self, k: PrefKey) -> Option<PrefValue> {
        use gio::prelude::*;
        let v = self.settings(k)?.value(k.spec().key);
        match v.type_().as_str() {
            "b" => v.get::<bool>().map(PrefValue::Bool),
            "i" => v.get::<i32>().map(|n| PrefValue::Int(n.into())),
            "u" => v.get::<u32>().map(|n| PrefValue::Int(n.into())),
            "x" => v.get::<i64>().map(PrefValue::Int),
            "d" => v.get::<f64>().map(PrefValue::Double),
            "s" => v.get::<String>().map(|s| match k.stored_words() {
                // GNOME's word for a yes-or-no setting; any word but "on"'s is no.
                Some((on, _)) => PrefValue::Bool(s == on),
                None => PrefValue::Str(s),
            }),
            _ => None,
        }
    }

    fn set(&self, k: PrefKey, v: PrefValue) -> Result<(), PrefError> {
        use gio::glib::prelude::ToVariant;
        use gio::prelude::*;
        let Some(settings) = self.settings(k) else {
            return Err(PrefError::NotInstalled);
        };
        let key = k.spec().key;
        if !settings.is_writable(key) {
            return Err(PrefError::NotWritable);
        }
        // The variant's type follows what the schema stores.
        let ty = settings.value(key).type_().to_string();
        let variant = match (ty.as_str(), &v) {
            ("b", PrefValue::Bool(b)) => b.to_variant(),
            ("i", PrefValue::Int(n)) => i32::try_from(*n)
                .map_err(|_| PrefError::OutOfRange)?
                .to_variant(),
            ("u", PrefValue::Int(n)) => u32::try_from(*n)
                .map_err(|_| PrefError::OutOfRange)?
                .to_variant(),
            ("x", PrefValue::Int(n)) => n.to_variant(),
            ("d", PrefValue::Double(x)) => x.to_variant(),
            ("s", PrefValue::Bool(b)) => match k.stored_words() {
                Some((on, off)) => (if *b { on } else { off }).to_variant(),
                None => return Err(PrefError::WrongType),
            },
            ("s", PrefValue::Str(s)) if k.stored_words().is_none() => s.to_variant(),
            _ => return Err(PrefError::WrongType),
        };
        settings
            .set_value(key, &variant)
            .map_err(|_| PrefError::NotWritable)?;
        gio::Settings::sync();
        Ok(())
    }

    fn watch(&self, cb: Box<dyn Fn(PrefKey)>) {
        use gio::prelude::*;
        let cb: Rc<dyn Fn(PrefKey)> = Rc::from(cb);
        for k in PrefKey::ALL {
            let Some(settings) = self.settings(k) else {
                continue;
            };
            let cb = cb.clone();
            settings.connect_changed(Some(k.spec().key), move |_, _| cb(k));
        }
    }
}

/// Words for the person when a write to a key owned by a later part of Pikko
/// cannot happen yet (used by callers that want more than the generic text).
pub fn owned_elsewhere(k: PrefKey) -> bool {
    KEYS_OWNED_ELSEWHERE.contains(&k)
}

type Watcher = Rc<dyn Fn(PrefKey)>;

/// A store in memory, for unit tests. A change made through `set` calls the
/// watchers at once, like a store that is changed from outside.
#[derive(Default)]
pub struct MemStore {
    values: RefCell<HashMap<PrefKey, PrefValue>>,
    watchers: RefCell<Vec<Watcher>>,
}

impl MemStore {
    pub fn new() -> MemStore {
        MemStore::default()
    }

    /// A store holding every key's default (keys with none stay absent).
    pub fn with_defaults() -> MemStore {
        let s = MemStore::new();
        for k in PrefKey::ALL {
            if let Some(v) = k.default_value() {
                s.values.borrow_mut().insert(k, v);
            }
        }
        s
    }
}

impl PrefStore for MemStore {
    fn get(&self, k: PrefKey) -> Option<PrefValue> {
        self.values.borrow().get(&k).cloned()
    }

    fn set(&self, k: PrefKey, v: PrefValue) -> Result<(), PrefError> {
        let changed = self.values.borrow_mut().insert(k, v.clone()) != Some(v);
        if changed {
            let watchers = self.watchers.borrow().clone();
            for w in watchers {
                w(k);
            }
        }
        Ok(())
    }

    fn watch(&self, cb: Box<dyn Fn(PrefKey)>) {
        self.watchers.borrow_mut().push(Rc::from(cb));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gio::prelude::*;

    /// The installed schema's own settings, kept in `backend`.
    fn raw(backend: &gio::SettingsBackend, schema: &str) -> Option<gio::Settings> {
        let found = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
        Some(gio::Settings::new_full(&found, Some(backend), None))
    }

    /// GNOME 50 keeps `reduced-motion` as a choice of words; the page still
    /// says yes or no, and hears yes or no back.
    #[test]
    fn reduce_motion_is_written_as_gnomes_word() {
        let backend = gio::memory_settings_backend_new();
        let store = GSettingsStore::with_backend(backend.clone());
        let Some(a11y) = raw(&backend, "org.gnome.desktop.a11y.interface") else {
            panic!("org.gnome.desktop.a11y.interface isn't installed here");
        };
        if !a11y
            .settings_schema()
            .is_some_and(|s| s.has_key("reduced-motion"))
        {
            panic!("this GNOME has no reduced-motion key (it came in GNOME 50)");
        }
        assert_eq!(
            store.get(PrefKey::ReduceMotion),
            Some(PrefValue::Bool(false))
        );
        assert_eq!(
            store.set(PrefKey::ReduceMotion, PrefValue::Bool(true)),
            Ok(())
        );
        assert_eq!(a11y.string("reduced-motion"), "reduce");
        assert_eq!(
            store.get(PrefKey::ReduceMotion),
            Some(PrefValue::Bool(true))
        );
        assert_eq!(
            store.set(PrefKey::ReduceMotion, PrefValue::Bool(false)),
            Ok(())
        );
        assert_eq!(a11y.string("reduced-motion"), "no-preference");
        assert_eq!(
            store.get(PrefKey::ReduceMotion),
            Some(PrefValue::Bool(false))
        );
        // A word only for a key that has them.
        assert_eq!(
            store.set(PrefKey::HighContrast, PrefValue::Str("reduce".into())),
            Err(PrefError::WrongType)
        );
    }

    /// Settings' Reduce motion, through the backend the page calls: both of
    /// its keys change, and the animations key stays yes or no.
    #[test]
    fn reduce_motion_turns_animations_off_too() {
        let backend = gio::memory_settings_backend_new();
        let store = Rc::new(GSettingsStore::with_backend(backend.clone()));
        let prefs = Prefs::new(store);
        let (Some(a11y), Some(iface)) = (
            raw(&backend, "org.gnome.desktop.a11y.interface"),
            raw(&backend, "org.gnome.desktop.interface"),
        ) else {
            panic!("GNOME's desktop schemas aren't installed here");
        };
        assert_eq!(
            prefs.set(PrefKey::ReduceMotion, PrefValue::Bool(true)),
            Ok(())
        );
        assert_eq!(a11y.string("reduced-motion"), "reduce");
        assert!(!iface.boolean("enable-animations"));
        assert_eq!(prefs.get(PrefKey::ReduceMotion), Ok(PrefValue::Bool(true)));
        assert_eq!(
            prefs.set(PrefKey::ReduceMotion, PrefValue::Bool(false)),
            Ok(())
        );
        assert_eq!(a11y.string("reduced-motion"), "no-preference");
        assert!(iface.boolean("enable-animations"));
    }
}
