//! What Weather keeps between two starts: the chosen places and the units.

use std::collections::HashSet;

use pikko_apps_core::clock::cities::{self, City};
use serde::{Deserialize, Serialize};

use crate::units::Units;

pub const MAX_PLACES: usize = 12;
pub const TOO_MANY_PLACES: &str = "That's 12 places, the most Weather can keep. Remove one first.";
pub const NO_SUCH_PLACE: &str = "Weather doesn't know that place.";

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    version: u32,
    /// Cities by their numbers, in the order they were added.
    places: Vec<u32>,
    /// One of them, as long as there is one.
    shown: Option<u32>,
    /// None until the first place is added, whose country says them.
    units: Option<Units>,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept {
            version: VERSION,
            places: Vec::new(),
            shown: None,
            units: None,
        }
    }
}

impl Kept {
    /// The error is for the log.
    pub fn read(json: &[u8]) -> Result<Kept, String> {
        let mut kept: Kept = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        let once = kept.places.iter().collect::<HashSet<_>>().len() == kept.places.len();
        if kept.version != VERSION || kept.places.len() > MAX_PLACES || !once {
            return Err("it isn't one of ours".to_owned());
        }
        // An older Plutos may not have a city that a newer one had.
        kept.places.retain(|id| cities::city(*id).is_some());
        kept.shown = kept.shown.filter(|id| kept.places.contains(id));
        kept.shown = kept.shown.or(kept.places.first().copied());
        Ok(kept)
    }

    pub fn places(&self) -> &[u32] {
        &self.places
    }

    pub fn shown(&self) -> Option<u32> {
        self.shown
    }

    pub fn units(&self) -> Units {
        self.units.unwrap_or_default()
    }

    pub fn set_units(&mut self, units: Units) {
        self.units = Some(units);
    }

    /// Adds a place at the end, or where Undo says it was, and shows it.
    pub fn add(&mut self, id: u32, at: Option<usize>) -> Result<(), &'static str> {
        let city = cities::city(id).ok_or(NO_SUCH_PLACE)?;
        if !self.places.contains(&id) {
            if self.places.len() >= MAX_PLACES {
                return Err(TOO_MANY_PLACES);
            }
            let end = self.places.len();
            self.places.insert(at.map_or(end, |at| at.min(end)), id);
        }
        self.units.get_or_insert(Units::of(country(&city)));
        self.shown = Some(id);
        Ok(())
    }

    /// When it was the one that is shown, the one that takes its place is.
    pub fn remove(&mut self, id: u32) {
        let Some(at) = self.places.iter().position(|p| *p == id) else {
            return;
        };
        self.places.remove(at);
        if self.shown == Some(id) {
            let after = self.places.get(at).or(self.places.last());
            self.shown = after.copied();
        }
    }

    pub fn show(&mut self, id: u32) -> Result<(), &'static str> {
        if !self.places.contains(&id) {
            return Err(NO_SUCH_PLACE);
        }
        self.shown = Some(id);
        Ok(())
    }
}

/// "United States", without the region that may stand before it.
fn country(city: &City) -> &'static str {
    city.country.rsplit(", ").next().unwrap_or(city.country)
}
