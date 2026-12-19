//! Browse filters provided by extensions.
//!
//! An extension describes its filters (`getFilters()` in JS / Wasm, `filters` in a declarative
//! manifest); the app renders them, remembers the selection per source and hands it back to the
//! extension as `filters` in the arguments of `searchManga`. Extensions that know nothing about
//! filters keep working: they have no filters and their `searchManga` arguments are unchanged.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    /// A section title (no value).
    Header,
    /// Free text → `values[0]`.
    Text,
    /// On / off → `values == ["1"]` when on.
    Checkbox,
    /// Exactly one option → `values[0]`.
    Select,
    /// Any number of options → `values`.
    MultiSelect,
    /// Each option included (`values`), excluded (`excluded`) or ignored.
    TriState,
    /// One option (`values[0]`) plus a direction (`ascending`).
    Sort,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record, Serialize, Deserialize)]
pub struct FilterOption {
    pub value: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record, Serialize, Deserialize)]
pub struct Filter {
    pub id: String,
    pub name: String,
    pub kind: FilterKind,
    #[serde(default)]
    pub options: Vec<FilterOption>,
    /// Initial value (`Text`, `Select`, `Sort`: the text / option; `Checkbox`: `"1"`).
    #[serde(default)]
    pub default_value: Option<String>,
    /// Initial direction of a `Sort` filter.
    #[serde(default)]
    pub default_ascending: bool,
    /// Declarative sources: query parameter that carries the selection.
    #[serde(default)]
    pub param: Option<String>,
    /// Declarative sources: query parameter for excluded options of a `TriState` filter.
    #[serde(default)]
    pub exclude_param: Option<String>,
}

/// The user's choice for one filter.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record, Serialize, Deserialize)]
pub struct FilterSelection {
    pub id: String,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub excluded: Vec<String>,
    #[serde(default)]
    pub ascending: bool,
}

/// Keeps only selections that match the filters the source currently offers, so a selection saved
/// for an older version of an extension can never send unknown ids or option values.
pub fn sanitize(filters: &[Filter], selections: &[FilterSelection]) -> Vec<FilterSelection> {
    let mut out: Vec<FilterSelection> = Vec::new();
    for sel in selections {
        let Some(filter) = filters.iter().find(|f| f.id == sel.id) else {
            continue;
        };
        let allowed = |v: &String| filter.options.is_empty() || filter.options.iter().any(|o| &o.value == v);
        let dedup = |list: &[String]| {
            let mut seen: Vec<String> = Vec::new();
            for v in list.iter().filter(|v| allowed(v)) {
                if !seen.contains(v) {
                    seen.push(v.clone());
                }
            }
            seen
        };
        let cleaned = match filter.kind {
            FilterKind::Header => continue,
            FilterKind::Text => FilterSelection {
                id: sel.id.clone(),
                values: sel
                    .values
                    .iter()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .take(1)
                    .collect(),
                ..Default::default()
            },
            FilterKind::Checkbox => FilterSelection {
                id: sel.id.clone(),
                values: if sel.values.iter().any(|v| v == "1") {
                    vec!["1".into()]
                } else {
                    vec![]
                },
                ..Default::default()
            },
            FilterKind::Select => FilterSelection {
                id: sel.id.clone(),
                values: dedup(&sel.values).into_iter().take(1).collect(),
                ..Default::default()
            },
            FilterKind::Sort => FilterSelection {
                id: sel.id.clone(),
                values: dedup(&sel.values).into_iter().take(1).collect(),
                ascending: sel.ascending,
                ..Default::default()
            },
            FilterKind::MultiSelect => FilterSelection {
                id: sel.id.clone(),
                values: dedup(&sel.values),
                ..Default::default()
            },
            FilterKind::TriState => {
                let values = dedup(&sel.values);
                let excluded: Vec<String> = dedup(&sel.excluded)
                    .into_iter()
                    .filter(|v| !values.contains(v))
                    .collect();
                FilterSelection {
                    id: sel.id.clone(),
                    values,
                    excluded,
                    ..Default::default()
                }
            }
        };
        let empty = cleaned.values.is_empty() && cleaned.excluded.is_empty();
        if empty && filter.kind != FilterKind::Sort {
            continue;
        }
        if empty {
            continue;
        }
        out.retain(|s| s.id != cleaned.id);
        out.push(cleaned);
    }
    out
}

/// Appends the selections of a declarative source to `url` as query parameters (`Filter::param`).
pub fn apply_to_url(url: &str, filters: &[Filter], selections: &[FilterSelection]) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for sel in selections {
        let Some(filter) = filters.iter().find(|f| f.id == sel.id) else {
            continue;
        };
        let Some(param) = filter.param.as_deref().filter(|p| !p.is_empty()) else {
            continue;
        };
        for v in &sel.values {
            pairs.push((param.to_string(), v.clone()));
        }
        if let Some(ex) = filter.exclude_param.as_deref().filter(|p| !p.is_empty()) {
            for v in &sel.excluded {
                pairs.push((ex.to_string(), v.clone()));
            }
        }
        if filter.kind == FilterKind::Sort {
            pairs.push((
                format!("{param}_dir"),
                if sel.ascending { "asc" } else { "desc" }.to_string(),
            ));
        }
    }
    if pairs.is_empty() {
        return url.to_string();
    }
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in &pairs {
        ser.append_pair(k, v);
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{}", ser.finish())
}

impl Database {
    pub fn saved_filters(&self, source_id: &str) -> Result<Vec<FilterSelection>> {
        let json: Option<String> = self
            .lock()
            .query_row(
                "SELECT selections FROM source_filter WHERE source_id = ?1",
                params![source_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())
    }

    pub fn save_filters(&self, source_id: &str, selections: &[FilterSelection], now: i64) -> Result<()> {
        if selections.is_empty() {
            self.lock()
                .execute("DELETE FROM source_filter WHERE source_id = ?1", params![source_id])?;
            return Ok(());
        }
        self.lock().execute(
            "INSERT INTO source_filter (source_id, selections, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (source_id) DO UPDATE SET selections = excluded.selections, updated_at = excluded.updated_at",
            params![source_id, serde_json::to_string(selections)?, now],
        )?;
        Ok(())
    }

    pub fn all_saved_filters(&self) -> Result<Vec<(String, Vec<FilterSelection>)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT source_id, selections FROM source_filter ORDER BY source_id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, json)| serde_json::from_str(&json).ok().map(|s| (id, s)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(v: &str) -> FilterOption {
        FilterOption {
            value: v.into(),
            name: v.to_uppercase(),
        }
    }

    fn filter(id: &str, kind: FilterKind, options: &[&str]) -> Filter {
        Filter {
            id: id.into(),
            name: id.into(),
            kind,
            options: options.iter().map(|o| opt(o)).collect(),
            default_value: None,
            default_ascending: false,
            param: Some(id.into()),
            exclude_param: Some(format!("{id}_not")),
        }
    }

    fn sel(id: &str, values: &[&str], excluded: &[&str]) -> FilterSelection {
        FilterSelection {
            id: id.into(),
            values: values.iter().map(|v| v.to_string()).collect(),
            excluded: excluded.iter().map(|v| v.to_string()).collect(),
            ascending: false,
        }
    }

    #[test]
    fn sanitize_drops_unknown_ids_and_values() {
        let filters = vec![
            filter("genre", FilterKind::TriState, &["action", "drama", "horror"]),
            filter("status", FilterKind::Select, &["ongoing", "done"]),
            filter("q", FilterKind::Text, &[]),
            filter("adult", FilterKind::Checkbox, &[]),
            filter("order", FilterKind::Sort, &["rating", "date"]),
        ];
        let out = sanitize(
            &filters,
            &[
                sel("genre", &["action", "ghost", "action"], &["action", "horror"]),
                sel("status", &["nope"], &[]),
                sel("q", &["  hello  ", "second"], &[]),
                sel("adult", &["1"], &[]),
                sel("unknown", &["x"], &[]),
                FilterSelection {
                    id: "order".into(),
                    values: vec!["rating".into()],
                    excluded: vec![],
                    ascending: true,
                },
            ],
        );
        let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["genre", "q", "adult", "order"]);
        assert_eq!(out[0].values, ["action"]);
        assert_eq!(out[0].excluded, ["horror"], "included options are not also excluded");
        assert_eq!(out[1].values, ["hello"]);
        assert!(out[3].ascending);
    }

    #[test]
    fn declarative_filters_become_query_parameters() {
        let filters = vec![
            filter("genre", FilterKind::TriState, &["a", "b", "c"]),
            filter("order", FilterKind::Sort, &["rating"]),
        ];
        let url = apply_to_url(
            "https://s.test/search?q=x",
            &filters,
            &[
                sel("genre", &["a", "b"], &["c"]),
                FilterSelection {
                    id: "order".into(),
                    values: vec!["rating".into()],
                    excluded: vec![],
                    ascending: true,
                },
            ],
        );
        assert_eq!(
            url,
            "https://s.test/search?q=x&genre=a&genre=b&genre_not=c&order=rating&order_dir=asc"
        );
        assert_eq!(apply_to_url("https://s.test/", &filters, &[]), "https://s.test/");
    }

    #[test]
    fn selections_are_saved_per_source_and_reset() {
        let db = Database::open_in_memory().unwrap();
        db.save_filters("a", &[sel("genre", &["x"], &[])], 1).unwrap();
        db.save_filters("b", &[sel("status", &["y"], &[])], 1).unwrap();
        assert_eq!(db.saved_filters("a").unwrap()[0].values, ["x"]);
        assert_eq!(db.saved_filters("b").unwrap()[0].id, "status");
        assert!(db.saved_filters("c").unwrap().is_empty());
        db.save_filters("a", &[], 2).unwrap();
        assert!(db.saved_filters("a").unwrap().is_empty());
        assert_eq!(db.all_saved_filters().unwrap().len(), 1);
    }
}
