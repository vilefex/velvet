//! User settings shared with extensions.
//!
//! The app stores a few key/value pairs (for example `adult` = `"1"` for "show 18+ content").
//! They are persisted in SQLite and handed to every running script as `velvet.settings`.

use std::collections::HashMap;
use std::sync::RwLock;

/// Key of the "show 18+ content" switch (`"1"` = on).
pub const ADULT_KEY: &str = "adult";

#[derive(Default)]
pub struct Settings {
    map: RwLock<HashMap<String, String>>,
}

impl Settings {
    pub fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        Self {
            map: RwLock::new(pairs.into_iter().collect()),
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.map.read().unwrap_or_else(|p| p.into_inner()).get(key).cloned()
    }

    pub fn set(&self, key: &str, value: Option<&str>) {
        let mut map = self.map.write().unwrap_or_else(|p| p.into_inner());
        match value {
            Some(v) => {
                map.insert(key.to_string(), v.to_string());
            }
            None => {
                map.remove(key);
            }
        }
    }

    /// All settings as a JSON object (`{"adult":"1"}`).
    pub fn to_json(&self) -> String {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        serde_json::to_string(&*map).unwrap_or_else(|_| "{}".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_and_json() {
        let s = Settings::default();
        assert_eq!(s.get(ADULT_KEY), None);
        s.set(ADULT_KEY, Some("1"));
        assert_eq!(s.get(ADULT_KEY).as_deref(), Some("1"));
        assert_eq!(s.to_json(), r#"{"adult":"1"}"#);
        s.set(ADULT_KEY, None);
        assert_eq!(s.to_json(), "{}");
    }
}
