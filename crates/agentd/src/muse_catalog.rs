//! Muse Code's on-disk provider model catalog: which models exist, and which
//! reasoning tiers each one reports.
//!
//! MSP has no per-model capability call. `model/list` answers with
//! `ModelCatalogEntry` rows that carry context/output limits, cost and labels
//! and **no** effort field -- checked against the installed schema
//! (`sha256:7469c9e352e67def4a59df7e439984d7194fa351e1c8b7abb34060fd977ced81`,
//! the fingerprint the host echoes at `initialize`) and against the published
//! `muse-code-sdk` `msp.d.ts`. The wire `ReasoningEffort` enum is
//! protocol-wide: it says which spellings the boundary accepts, never which
//! model accepts them. An earlier change proved that distinction the expensive way, on the
//! exec argument parser.
//!
//! Muse's own picker gets the per-model answer from the catalog it caches
//! under its user data directory, and so does this module: each row carries
//! `reasoning_effort_variants`, which is why the installed 1.3.0 catalog offers
//! `max` on the Spark 1.3 pair and not on 1.2, and offers `ultra` nowhere.
//!
//! Reading a file is also the only discovery that is free of side effects
//! here. The `muse` launcher is a shell script that can download and install a
//! new binary when it is run, so a capability probe that shells out to `muse`
//! would be able to update the user's CLI.

use std::path::PathBuf;

use serde_json::Value;
use synchord_protocol::ModelReasoningEfforts;

/// The tier vocabulary MSP's `ReasoningEffort` declares, in the order the
/// schema declares it.
///
/// This is an **order**, never a support claim: no tier is added to a menu
/// because it appears here, and none is removed because it does not. A tier
/// the catalog reports that this list does not know keeps its reported
/// position, after the ones it knows, so a value Muse starts reporting reaches
/// the user unchanged.
const MSP_TIER_ORDER: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// One row of Muse's cached provider catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MuseCatalogModel {
    pub model_id: String,
    pub provider_id: Option<String>,
    pub is_default: bool,
    /// Offered for choosing. Muse 1.4.6's catalog hides each
    /// model's `-contributor` twin, which its contributor mode runs instead;
    /// a conversation already on a twin's id keeps that twin's tiers.
    pub visible: bool,
    /// Muse's `release_date` (`YYYY-MM-DD`), newest first in every list: a
    /// version number does not order families (Wonder 1.0 is newer than
    /// Spark 1.3).
    pub release_date: Option<String>,
    /// The tiers this row reports, in protocol order.
    ///
    /// `None` when the row carries no `reasoning_effort_variants` at all. That
    /// is unknown, which is not the same as a row that reports none: an
    /// unknown model's value is forwarded to Muse unchanged, and a model that
    /// reports none contradicts every tier.
    pub reasoning_efforts: Option<Vec<String>>,
    /// Muse's own `display_label` and `description` for the row, when given.
    pub display_label: Option<String>,
    pub description: Option<String>,
}

/// Where Muse Code keeps its data: its sessions and cached catalogs.
///
/// The order is the vendor binary's own, measured on its Windows build: `XDG_DATA_HOME`, then `HOME`, then `USERPROFILE` -- with
/// only `USERPROFILE` set, `initialize` answers `museHome` as
/// `<profile>\.local\share\muse`, the same layout as on Linux.
pub(crate) fn data_home() -> Option<PathBuf> {
    data_home_from(|key| std::env::var_os(key))
}

fn data_home_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    // Each only when absolute: a relative `XDG_DATA_HOME` lost to `HOME` when
    // measured, and a relative `HOME` is no home.
    ["XDG_DATA_HOME", "HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|key| {
            get(key)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| match key {
                    "XDG_DATA_HOME" => path,
                    _ => path.join(".local/share"),
                })
        })
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MuseCatalog {
    models: Vec<MuseCatalogModel>,
}

impl MuseCatalog {
    /// Every row of every catalog file Muse has cached.
    pub(crate) fn read() -> Self {
        let Some(catalog_dir) = data_home().map(|home| home.join("muse/model-catalog")) else {
            return Self::default();
        };
        let Ok(entries) = std::fs::read_dir(catalog_dir) else {
            return Self::default();
        };
        let mut models = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = path.metadata() else {
                continue;
            };
            if !metadata.is_file() || metadata.len() > 1_048_576 {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            models.extend(parse_catalog_file(&text));
        }
        Self { models }
    }

    #[cfg(test)]
    pub(crate) fn from_rows(models: Vec<MuseCatalogModel>) -> Self {
        Self { models }
    }

    /// The catalog has no recommended order. Newer generations lead; its
    /// default breaks ties within a generation without choosing a launch value.
    pub(crate) fn model_ids(&self) -> Vec<String> {
        let mut rows: Vec<(Option<&str>, bool, &str)> = self
            .models
            .iter()
            .filter(|model| model.visible)
            .map(|model| {
                (
                    model.release_date.as_deref(),
                    model.is_default,
                    model.model_id.as_str(),
                )
            })
            .collect();
        rows.sort_by(
            |(left_date, left_default, left), (right_date, right_default, right)| {
                right_date
                    .cmp(left_date)
                    .then_with(|| {
                        crate::model_catalog::newest_first(
                            left.strip_suffix("-contributor").unwrap_or(left),
                            right.strip_suffix("-contributor").unwrap_or(right),
                        )
                    })
                    .then_with(|| right_default.cmp(left_default))
                    .then_with(|| left.cmp(right))
            },
        );
        rows.dedup_by(|left, right| left.2 == right.2);
        rows.into_iter()
            .map(|(_, _, model)| model.to_owned())
            .collect()
    }

    /// The models a new conversation can start on: the visible models.
    /// Contributor is a switch chosen beside the Agent for the whole
    /// conversation (`SessionStartChoices.contributor`), not a model of
    /// its own, so a hidden `-contributor` twin is no longer appended
    /// after its model. A twin an older catalog lists as
    /// visible keeps its own place, and every twin's row stays readable
    /// (`efforts_for`) for a conversation already running as one.
    pub(crate) fn launch_model_ids(&self) -> Vec<String> {
        self.model_ids()
    }

    /// Muse's release date for this model, when its catalog gives one.
    pub(crate) fn release_date(&self, model: &str) -> Option<&str> {
        self.models
            .iter()
            .find(|row| row.model_id == model)
            .and_then(|row| row.release_date.as_deref())
    }

    /// What this model reports, or `None` when the catalog does not describe it.
    ///
    /// A provider is matched when the caller knows one: a session's effective
    /// model belongs to the provider that session routes to, and another
    /// provider's row is not an answer about it.
    pub(crate) fn efforts_for(&self, provider: Option<&str>, model: &str) -> Option<&[String]> {
        self.models
            .iter()
            .filter(|row| row.model_id == model)
            .find(|row| match (provider, row.provider_id.as_deref()) {
                (Some(wanted), Some(reported)) => wanted == reported,
                (Some(_), None) => false,
                (None, _) => true,
            })
            .and_then(|row| row.reasoning_efforts.as_deref())
    }

    /// The tiers at least one catalog model reports, in protocol order.
    ///
    /// The union is the launch dialog's fallback for a model nobody described.
    /// It is never the answer for a model that was described.
    pub(crate) fn union_efforts(&self) -> Vec<String> {
        ordered_tiers(
            self.models
                .iter()
                .filter(|row| row.visible)
                .filter_map(|row| row.reasoning_efforts.as_deref())
                .flatten()
                .cloned()
                .collect(),
        )
    }

    /// The per-model answer the launch dialog reads.
    ///
    /// Every catalog model gets an entry, including one that reports nothing:
    /// falling back to the union there would offer a tier this model was never
    /// said to take. The wire type carries a list, so unknown and "reports
    /// none" both arrive as an empty menu -- the live session keeps the two
    /// apart, because only there can a value still be forwarded.
    /// Each launchable model in Muse's own words, in `launch_model_ids`
    /// order.
    pub(crate) fn model_details(&self) -> Vec<synchord_protocol::AgentModel> {
        self.launch_model_ids()
            .into_iter()
            .filter_map(|id| self.detail_for(&id))
            .collect()
    }

    /// One catalog row in Muse's own words, launchable or not: a hidden
    /// contributor twin's name and disclosure, which a conversation
    /// already running as one still shows (`contributor_models`).
    pub(crate) fn detail_for(&self, model: &str) -> Option<synchord_protocol::AgentModel> {
        let row = self.models.iter().find(|row| row.model_id == model)?;
        Some(synchord_protocol::AgentModel {
            aliases: None,
            name: crate::model_catalog::muse_name(model, row.display_label.as_deref()),
            id: model.to_owned(),
            description: row.description.clone(),
        })
    }

    pub(crate) fn launch_efforts(&self) -> Vec<ModelReasoningEfforts> {
        let mut seen: Vec<ModelReasoningEfforts> = Vec::new();
        for model in self.launch_model_ids() {
            let efforts = self
                .efforts_for(None, &model)
                .map(<[String]>::to_vec)
                .unwrap_or_default();
            seen.push(ModelReasoningEfforts { model, efforts });
        }
        seen
    }
}

/// The rows of one catalog file.
///
/// The provider gate is Muse's existing one and is shared with `/usage`'s
/// price lookup; it drops a catalog this build was never audited against
/// rather than describing it.
pub(crate) fn parse_catalog_file(catalog: &str) -> Vec<MuseCatalogModel> {
    let Ok(value) = serde_json::from_str::<Value>(catalog) else {
        return Vec::new();
    };
    if value.get("provider_id").and_then(Value::as_str) != Some("meta") {
        return Vec::new();
    }
    value
        .get("rows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let visibility = row.get("visibility").and_then(Value::as_str);
            // Hidden rows are kept only as a contributor twin, whose tiers a
            // conversation already on it still needs; other hidden rows
            // (an image model, a preview) are not described at all.
            let model_id = row.get("model_id")?.as_str()?.trim();
            if visibility != Some("visible") && !model_id.ends_with("-contributor") {
                return None;
            }
            if model_id.is_empty() {
                return None;
            }
            Some(MuseCatalogModel {
                model_id: model_id.to_owned(),
                visible: visibility == Some("visible"),
                release_date: catalog_text(row, "release_date"),
                provider_id: row
                    .get("provider_id")
                    .and_then(Value::as_str)
                    .or_else(|| value.get("provider_id").and_then(Value::as_str))
                    .map(str::to_owned),
                is_default: row
                    .get("is_default")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                reasoning_efforts: parse_effort_variants(row),
                display_label: catalog_text(row, "display_label"),
                description: catalog_text(row, "description"),
            })
        })
        .collect()
}

fn catalog_text(row: &Value, field: &str) -> Option<String> {
    row.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A row's reported tiers, or `None` when it reports no list at all.
fn parse_effort_variants(row: &Value) -> Option<Vec<String>> {
    let variants = row.get("reasoning_effort_variants")?.as_array()?;
    Some(ordered_tiers(
        variants
            .iter()
            .filter_map(|variant| {
                let tier = variant
                    .get("tier")
                    .and_then(Value::as_str)
                    .or_else(|| variant.as_str())?
                    .trim();
                (!tier.is_empty()).then(|| tier.to_owned())
            })
            .collect(),
    ))
}

/// Protocol order, then anything the protocol list does not name, in the order
/// it was reported. Deduplicated, because a menu shows each tier once.
fn ordered_tiers(tiers: Vec<String>) -> Vec<String> {
    let mut ordered: Vec<String> = Vec::with_capacity(tiers.len());
    for tier in tiers {
        if !ordered.contains(&tier) {
            ordered.push(tier);
        }
    }
    ordered.sort_by_key(|tier| {
        MSP_TIER_ORDER
            .iter()
            .position(|known| known == tier)
            .unwrap_or(MSP_TIER_ORDER.len())
    });
    ordered
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The installed 1.3.0 catalog, reduced to the fields this module reads.
    /// Copied from `~/.local/share/muse/model-catalog/6d657461__p746268.json`:
    /// the 1.3 pair reports `max`, 1.2 does not, and no row reports `ultra` or
    /// `none` although the wire enum spells both.
    pub(crate) const INSTALLED_CATALOG: &str = r#"{
      "schema_version": 1,
      "provider_id": "meta",
      "profile_id": "tbh",
      "source": "provider_catalog",
      "rows": [
        {"model_id":"muse-spark-1.3","provider_id":"meta","visibility":"visible","is_default":false,
         "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"max"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]},
        {"model_id":"muse-spark-1.3-contributor","provider_id":"meta","visibility":"visible","is_default":true,
         "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"max"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh","description":"Use this for deepest analysis and complex fixes."}]},
        {"model_id":"muse-spark-1.2","provider_id":"meta","visibility":"visible","is_default":false,
         "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]},
        {"model_id":"hidden-preview","provider_id":"meta","visibility":"hidden","is_default":false,
         "reasoning_effort_variants":[{"tier":"ultra"}]}
      ]
    }"#;

    pub(crate) fn installed() -> MuseCatalog {
        MuseCatalog::from_rows(parse_catalog_file(INSTALLED_CATALOG))
    }

    /// The installed catalog's `display_label` is the model ID itself; its
    /// description is where Muse says a Contributor model may use your content.
    #[test]
    fn model_details_keep_muse_words_in_launch_order() {
        let catalog = MuseCatalog::from_rows(parse_catalog_file(
            r#"{"provider_id":"meta","rows":[
              {"model_id":"muse-spark-1.3","visibility":"visible","display_label":"muse-spark-1.3","description":null},
              {"model_id":"muse-spark-1.3-contributor","visibility":"visible","is_default":true,
               "display_label":"muse-spark-1.3-contributor",
               "description":"Your content, including inter-session messages, may be used for product improvement."},
              {"model_id":"hidden","visibility":"hidden","display_label":"Hidden"}
            ]}"#,
        ));
        let details = catalog.model_details();
        assert_eq!(
            details
                .iter()
                .map(|detail| detail.id.clone())
                .collect::<Vec<_>>(),
            catalog.model_ids()
        );
        assert_eq!(details[0].id, "muse-spark-1.3-contributor");
        assert!(
            details[0]
                .description
                .as_deref()
                .unwrap()
                .contains("product improvement")
        );
        assert_eq!(details[1].description, None);
    }

    #[test]
    fn the_installed_catalog_answers_max_per_model_and_ultra_for_nobody() {
        let catalog = installed();
        assert_eq!(
            catalog.model_ids(),
            [
                "muse-spark-1.3-contributor",
                "muse-spark-1.3",
                "muse-spark-1.2"
            ]
        );
        for model in ["muse-spark-1.3", "muse-spark-1.3-contributor"] {
            let efforts = catalog.efforts_for(Some("meta"), model).unwrap();
            assert_eq!(
                efforts,
                ["minimal", "low", "medium", "high", "xhigh", "max"],
                "{model}"
            );
        }
        assert_eq!(
            catalog.efforts_for(Some("meta"), "muse-spark-1.2").unwrap(),
            ["minimal", "low", "medium", "high", "xhigh"]
        );
        // `ultra` is a wire spelling of the protocol enum. No installed model
        // reports it, so no menu offers it -- and it is never renamed to `max`,
        // which is a different value that two models do report.
        assert!(!catalog.union_efforts().iter().any(|tier| tier == "ultra"));
        assert!(!catalog.union_efforts().iter().any(|tier| tier == "none"));
        assert_eq!(
            catalog.union_efforts(),
            ["minimal", "low", "medium", "high", "xhigh", "max"]
        );
    }

    /// Muse 1.4.6's catalog of 2026-10-12, reduced: Wonder 1.0 is the newest
    /// release though its number is lower, and each model's `-contributor`
    /// twin is hidden -- contributor mode runs it instead (`muse_settings.rs`).
    const WONDER_CATALOG: &str = r#"{"schema_version":2,"provider_id":"meta","rows":[
      {"model_id":"muse-wonder-1.0","visibility":"visible","release_date":"2026-10-12","is_default":true,
       "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"max"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]},
      {"model_id":"muse-wonder-1.0-contributor","visibility":"hidden","release_date":"2026-10-12",
       "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"max"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]},
      {"model_id":"muse-spark-1.3","visibility":"visible","release_date":"2026-09-02",
       "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"max"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]},
      {"model_id":"muse-image-1.0","visibility":"hidden","release_date":"2026-08-25","reasoning_effort_variants":[]},
      {"model_id":"muse-spark-1.2","visibility":"visible","release_date":"2026-08-05",
       "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]},
      {"model_id":"muse-spark-1.2-contributor","visibility":"hidden","release_date":"2026-08-05",
       "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"medium"},{"tier":"minimal"},{"tier":"xhigh"}]}
    ]}"#;

    #[test]
    fn the_newest_release_leads_and_a_hidden_contributor_twin_keeps_its_tiers() {
        let catalog = MuseCatalog::from_rows(parse_catalog_file(WONDER_CATALOG));
        assert_eq!(
            catalog.model_ids(),
            ["muse-wonder-1.0", "muse-spark-1.3", "muse-spark-1.2"]
        );
        assert_eq!(
            catalog.model_details()[0].name.as_deref(),
            Some("Muse Wonder 1.0")
        );
        // A new conversation starts on the plain models alone: contributor
        // is a switch for the conversation, not a model.
        assert_eq!(
            catalog.launch_model_ids(),
            ["muse-wonder-1.0", "muse-spark-1.3", "muse-spark-1.2"]
        );
        assert_eq!(catalog.launch_efforts().len(), 3);
        // A conversation saved on a twin's id still runs it, with its menu.
        assert_eq!(
            catalog
                .efforts_for(Some("meta"), "muse-wonder-1.0-contributor")
                .unwrap(),
            ["minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(
            catalog
                .efforts_for(None, "muse-spark-1.2-contributor")
                .unwrap(),
            ["minimal", "low", "medium", "high", "xhigh"]
        );
        // Another hidden row is not described.
        assert_eq!(catalog.efforts_for(None, "muse-image-1.0"), None);
    }

    #[test]
    fn data_home_follows_the_vendor_order_xdg_home_then_userprofile() {
        // Absolute on the platform the test runs on: `/xdg` is not on Windows.
        let base = std::env::temp_dir();
        let [xdg, home, profile] = ["xdg", "home", "profile"].map(|name| base.join(name));
        let relative = PathBuf::from("relative");
        let get = |pairs: Vec<(&'static str, PathBuf)>| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.clone().into_os_string())
            }
        };
        // XDG wins, then HOME, then USERPROFILE (the Windows binary's own
        // order: with only USERPROFILE set its
        // `museHome` is `<profile>\.local\share\muse`).
        assert_eq!(
            data_home_from(get(vec![
                ("XDG_DATA_HOME", xdg.clone()),
                ("HOME", home.clone())
            ])),
            Some(xdg)
        );
        assert_eq!(
            data_home_from(get(vec![
                ("HOME", home.clone()),
                ("USERPROFILE", profile.clone())
            ])),
            Some(home.join(".local/share"))
        );
        assert_eq!(
            data_home_from(get(vec![("USERPROFILE", profile.clone())])),
            Some(profile.join(".local/share"))
        );
        // A relative directory is none: the next one is used.
        assert_eq!(
            data_home_from(get(vec![
                ("XDG_DATA_HOME", relative.clone()),
                ("HOME", relative.clone()),
                ("USERPROFILE", profile.clone()),
            ])),
            Some(profile.join(".local/share"))
        );
        assert_eq!(data_home_from(get(vec![("USERPROFILE", relative)])), None);
        assert_eq!(data_home_from(get(vec![])), None);
    }

    #[test]
    fn a_hidden_row_is_not_selectable_and_does_not_lend_its_tiers() {
        let catalog = installed();
        assert!(!catalog.model_ids().iter().any(|id| id == "hidden-preview"));
        assert_eq!(catalog.efforts_for(None, "hidden-preview"), None);
    }

    /// Unknown is not "none", and neither is silently replaced by the union.
    #[test]
    fn a_model_the_catalog_does_not_describe_reports_nothing() {
        let catalog = installed();
        assert_eq!(catalog.efforts_for(Some("meta"), "muse-spark-9"), None);
        // A row that carries no variants list at all is unknown as well.
        let unknown = MuseCatalog::from_rows(parse_catalog_file(
            r#"{"provider_id":"meta","rows":[{"model_id":"bare","visibility":"visible"}]}"#,
        ));
        assert_eq!(unknown.efforts_for(None, "bare"), None);
        assert_eq!(unknown.union_efforts(), Vec::<String>::new());
        // A row that reports an empty list is an answer: this model takes none.
        let empty = MuseCatalog::from_rows(parse_catalog_file(
            r#"{"provider_id":"meta","rows":[{"model_id":"bare","visibility":"visible","reasoning_effort_variants":[]}]}"#,
        ));
        assert_eq!(empty.efforts_for(None, "bare"), Some(&[][..]));
    }

    /// Another provider's row is not an answer about this session's model.
    #[test]
    fn a_row_is_matched_to_the_provider_that_reported_it() {
        let catalog = MuseCatalog::from_rows(parse_catalog_file(
            r#"{"provider_id":"meta","rows":[{"model_id":"shared","provider_id":"meta","visibility":"visible",
                 "reasoning_effort_variants":[{"tier":"high"}]}]}"#,
        ));
        assert_eq!(
            catalog.efforts_for(Some("meta"), "shared"),
            Some(&["high".to_owned()][..])
        );
        assert_eq!(catalog.efforts_for(Some("other"), "shared"), None);
        assert_eq!(
            catalog.efforts_for(None, "shared"),
            Some(&["high".to_owned()][..])
        );
    }

    /// A tier this build has never heard of still reaches the user. The order
    /// list decides where it sits, never whether it is offered.
    #[test]
    fn a_tier_outside_the_protocol_order_is_forwarded_and_placed_last() {
        let catalog = MuseCatalog::from_rows(parse_catalog_file(
            r#"{"provider_id":"meta","rows":[{"model_id":"next","visibility":"visible",
                 "reasoning_effort_variants":[{"tier":"ultra"},{"tier":"beyond"},{"tier":"low"}]}]}"#,
        ));
        assert_eq!(
            catalog.efforts_for(None, "next").unwrap(),
            ["low", "ultra", "beyond"]
        );
    }

    #[test]
    fn every_catalog_model_carries_its_own_launch_answer() {
        let catalog = installed();
        let launch = catalog.launch_efforts();
        assert_eq!(
            launch
                .iter()
                .map(|entry| entry.model.as_str())
                .collect::<Vec<_>>(),
            [
                "muse-spark-1.3-contributor",
                "muse-spark-1.3",
                "muse-spark-1.2"
            ]
        );
        assert!(
            launch
                .iter()
                .find(|entry| entry.model == "muse-spark-1.2")
                .is_some_and(|entry| !entry.efforts.iter().any(|tier| tier == "max"))
        );
        assert!(
            launch
                .iter()
                .find(|entry| entry.model == "muse-spark-1.3")
                .is_some_and(|entry| entry.efforts.iter().any(|tier| tier == "max"))
        );
    }

    #[test]
    fn an_unreadable_or_foreign_catalog_file_describes_nothing() {
        assert!(parse_catalog_file("not json").is_empty());
        assert!(
            parse_catalog_file(r#"{"provider_id":"other","rows":[{"model_id":"x"}]}"#).is_empty()
        );
    }
}
