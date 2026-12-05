//! Declared account windows, independent of a conversation's model allowance.
use serde_json::Value;
use synchord_protocol::{AgentModel, AgentQuotaWindow};

pub(super) fn windows(summary: &Value, status: Option<&Value>) -> Vec<AgentQuotaWindow> {
    let menu = status.map(super::account::model_variants);
    groups(summary)
        .flat_map(|group| group_windows(group, coverage(summary, group, menu.as_deref())))
        .collect()
}

fn coverage(summary: &Value, group: &Value, menu: Option<&[AgentModel]>) -> Option<Vec<String>> {
    menu.map(|menu| {
        menu.iter()
            .filter(|model| matches!(naming(summary, &model.id), Naming::One(found) if std::ptr::eq(found, group)))
            .map(|model| model.id.clone())
            .collect()
    })
}

fn groups(summary: &Value) -> impl Iterator<Item = &Value> {
    summary
        .pointer("/response/groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The windows of the group whose own words name `model`: a conversation's
/// meter is its model's group, with the windows the group declares. A group
/// names its models in its description ("Models within this group: Gemini
/// Flash, Gemini Pro"); a listed name names the model when each of its words
/// is one of the model's, the effort in brackets left out ("Gemini 3.8 Flash
/// (High)" is a Gemini Flash). The most specific listing wins; two groups
/// naming it alike name neither. A model no group names -- Gemini 4 Argon,
/// whose allowance is a week of its own -- has none
/// here, and is metered by its own reading.
pub(super) fn model_windows(
    summary: &Value,
    model: &str,
    status: Option<&Value>,
) -> Vec<AgentQuotaWindow> {
    match naming(summary, model) {
        Naming::One(group) => {
            let menu = status.map(super::account::model_variants);
            group_windows(group, coverage(summary, group, menu.as_deref()))
        }
        Naming::Tied | Naming::None => Vec::new(),
    }
}

/// Whether the summary declares any group: one with none is an absent
/// reading, not a list every model is outside of.
pub(super) fn has_groups(summary: &Value) -> bool {
    groups(summary).next().is_some()
}

/// Whether some group of the summary names `model`, even two alike.
pub(super) fn names_model(summary: &Value, model: &str) -> bool {
    !matches!(naming(summary, model), Naming::None)
}

enum Naming<'a> {
    One(&'a Value),
    Tied,
    None,
}

fn naming<'a>(summary: &'a Value, model: &str) -> Naming<'a> {
    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| c.is_whitespace() || c == ',')
            .map(|word| {
                word.trim_matches(|c: char| c == '.' || c == ';')
                    .to_lowercase()
            })
            .filter(|word| !word.is_empty())
            .collect()
    }
    // Strip only a known effort bracket such as "(High)" so identity suffixes
    // like "Orchestrator (Neon)" or "(Thinking)" stay matched by group listings.
    let base = super::model_menu::variant(model).map_or(model, |(name, _)| name);
    let own = words(base);
    let mut best: Option<(usize, &Value)> = None;
    let mut tied = false;
    for group in groups(summary) {
        // The models its description lists, and its own name: a pool of one
        // model is named for it ("Gemini 4 Argon", its description listing
        // nothing), and its name's words
        // all being the model's names the model as a listing would.
        let listed = group["description"]
            .as_str()
            .and_then(|d| d.split_once(':'))
            .map(|(_, listed)| listed.split(',').map(words).collect::<Vec<_>>())
            .unwrap_or_default();
        let named = group["displayName"].as_str().map(words).into_iter();
        let Some(score) = listed
            .into_iter()
            .chain(named)
            .filter(|name| !name.is_empty() && name.iter().all(|word| own.contains(word)))
            .map(|name| name.len())
            .max()
        else {
            continue;
        };
        match best {
            Some((top, _)) if score < top => {}
            Some((top, _)) if score == top => tied = true,
            _ => {
                best = Some((score, group));
                tied = false;
            }
        }
    }
    match best {
        Some((_, group)) if !tied => Naming::One(group),
        Some(_) => Naming::Tied,
        None => Naming::None,
    }
}

fn group_windows(group: &Value, models: Option<Vec<String>>) -> Vec<AgentQuotaWindow> {
    group
        .get("buckets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(move |bucket| {
            let group = group["displayName"].as_str()?.trim();
            if group.is_empty() {
                return None;
            }
            // Use the same window identifiers as the other Agents.
            // Neither the reset distance nor equal percentages name a
            // window or merge two declared groups.
            let window = match bucket["window"].as_str() {
                Some("weekly") => crate::agent_health::window_label(10_080),
                Some("5h") => crate::agent_health::window_label(300),
                _ => bucket["displayName"].as_str()?.trim().to_owned(),
            };
            if window.is_empty() {
                return None;
            }
            let remaining_percent = bucket["remainingFraction"]
                .as_f64()
                .filter(|f| f.is_finite() && (0.0..=1.0).contains(f))
                .map(|f| (f * 100.0).round() as u8);
            Some(AgentQuotaWindow {
                label: format!("{window} · {group}"),
                models: models.clone(),
                remaining_percent,
                used_percent: remaining_percent.map(|p| 100 - p),
                resets_at: bucket["resetTime"]
                    .as_str()
                    .filter(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
                    .map(str::to_owned),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recorded_groups_keep_both_declared_windows_even_when_readings_match() {
        let summary: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-quota-summary-recorded.json"
        ))
        .unwrap();
        let rows = windows(&summary, None);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].label, "Seven day · Gemini Models");
        assert_eq!(rows[0].remaining_percent, Some(91));
        assert_eq!(rows[0].used_percent, Some(9));
        assert_eq!(rows[1].label, "Five hour · Gemini Models");
        assert_eq!(rows[1].remaining_percent, Some(95));
        assert_eq!(rows[2].label, "Seven day · Claude and GPT models");
        assert_eq!(rows[3].label, "Five hour · Claude and GPT models");
        assert_eq!(rows[2].remaining_percent, Some(100));
        assert_eq!(rows[3].remaining_percent, Some(100));
        assert_eq!(rows[0].resets_at.as_deref(), Some("2026-10-19T07:34:31Z"));
    }

    #[test]
    fn account_coverage_uses_offered_ids_specific_listings_and_no_tied_guesses() {
        let status = json!({"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[
            {"label":"Gemini 3.8 Flash (Low)","modelId":"flash-low"},
            {"label":"Gemini 3.8 Flash (High)","modelId":"flash-high"},
            {"label":"Gemini 4 Argon (High)","modelId":"argon"},
            {"label":"Claude Opus 4.6 (Thinking)","modelId":"opus"},
            {"label":"Gemini 3.8 Pro (Low)","modelId":"disabled","disabled":true},
            {"label":"Unknown Model","modelId":"unknown"}
        ]}}});
        let mut summary = json!({"response":{"groups":[
            {"displayName":"Gemini Models","description":"Models within this group: Gemini",
             "buckets":[{"window":"weekly"},{"window":"5h"}]},
            {"displayName":"Gemini 4 Models","description":"Models within this group: Gemini 4 Argon",
             "buckets":[{"window":"weekly"}]},
            {"displayName":"Claude and GPT models","description":"Models within this group: Claude Opus",
             "buckets":[{"window":"weekly"}]}
        ]}});
        let rows = windows(&summary, Some(&status));
        let flash = rows[0].models.as_ref().unwrap();
        assert_eq!(flash.len(), 2);
        assert!(flash.contains(&"Gemini 3.8 Flash (Low)".into()));
        assert!(flash.contains(&"Gemini 3.8 Flash (High)".into()));
        assert_eq!(rows[0].models, rows[1].models);
        assert_eq!(rows[2].models, Some(vec!["Gemini 4 Argon (High)".into()]));
        assert_eq!(
            rows[3].models,
            Some(vec!["Claude Opus 4.6 (Thinking)".into()])
        );
        // The actual menu (including its effort aliases) uses these IDs.
        for model in super::super::model_menu::models(&status, None) {
            for id in std::iter::once(model.id).chain(model.aliases.into_iter().flatten()) {
                if id != "Unknown Model" {
                    assert!(
                        rows.iter()
                            .any(|row| row.models.as_ref().unwrap().contains(&id))
                    );
                }
            }
        }
        summary["response"]["groups"][2]["description"] =
            json!("Models within this group: Gemini 4 Argon");
        let tied = windows(&summary, Some(&status));
        assert_eq!(tied[2].models, Some(vec![]));
        assert_eq!(tied[3].models, Some(vec![]));
        assert_eq!(windows(&summary, None)[0].models, None);
    }

    #[test]
    fn a_conversations_model_is_metered_by_the_group_that_names_it() {
        let recorded: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-quota-summary-recorded.json"
        ))
        .unwrap();
        let labels = |summary: &Value, model: &str| {
            model_windows(summary, model, None)
                .into_iter()
                .map(|window| window.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&recorded, "Gemini 3.8 Flash (High)"),
            ["Seven day · Gemini Models", "Five hour · Gemini Models"]
        );
        assert_eq!(
            labels(&recorded, "Claude Opus 4.6 (Thinking)"),
            [
                "Seven day · Claude and GPT models",
                "Five hour · Claude and GPT models"
            ]
        );
        assert_eq!(
            labels(&recorded, "GPT-OSS 120B (Medium)")[0],
            "Seven day · Claude and GPT models"
        );
        // A pool apart, as Gemini 4 Argon has: no Gemini Flash or Pro.
        let mut apart = recorded.clone();
        apart["response"]["groups"].as_array_mut().unwrap().push(json!({
            "displayName": "Gemini 4 Models",
            "description": "Models within this group: Gemini 4 Argon",
            "buckets": [
                {"window": "weekly", "remainingFraction": 0.5, "resetTime": "2026-10-20T00:00:00Z"},
                {"window": "5h", "remainingFraction": 0.25, "resetTime": "2026-10-16T08:00:00Z"}
            ]
        }));
        let argon = model_windows(&apart, "Gemini 4 Argon (High)", None);
        assert_eq!(
            argon
                .iter()
                .map(|window| (window.label.as_str(), window.remaining_percent))
                .collect::<Vec<_>>(),
            [
                ("Seven day · Gemini 4 Models", Some(50)),
                ("Five hour · Gemini 4 Models", Some(25))
            ]
        );
        assert_eq!(
            labels(&apart, "Gemini 3.8 Flash (High)")[0],
            "Seven day · Gemini Models"
        );
        // Named by no group, or by two alike: no meter rather than a wrong one.
        assert!(model_windows(&recorded, "Some New Model", None).is_empty());
        let mut twice = recorded.clone();
        twice["response"]["groups"][1]["description"] =
            json!("Models within this group: Gemini Flash");
        assert!(model_windows(&twice, "Gemini 3.8 Flash (High)", None).is_empty());
    }

    #[test]
    fn a_pool_named_for_its_one_model_names_it_without_a_listing() {
        // As the user's account served it: a weekly pool named
        // "Gemini 4 Argon" whose description lists no models. Its own
        // reading must not be added again beside it.
        let summary = json!({"response":{"groups":[
            {"displayName":"Gemini Models","description":"Models within this group: Gemini Flash, Gemini Pro",
             "buckets":[{"window":"weekly","displayName":"Weekly","remainingFraction":0.99}]},
            {"displayName":"Gemini 4 Argon","description":"Usage for Gemini 4 Argon is tracked separately.",
             "buckets":[{"window":"weekly","displayName":"Weekly","remainingFraction":0.94}]}
        ]}});
        assert!(names_model(&summary, "Gemini 4 Argon (High)"));
        let argon = model_windows(&summary, "Gemini 4 Argon (High)", None);
        assert_eq!(argon.len(), 1);
        assert_eq!(argon[0].remaining_percent, Some(94));
        // A group's name that is not all the model's words names nothing:
        // "Gemini Models" is no Gemini 3.8 Flash by its name, only by its list.
        assert!(!names_model(
            &json!({"response":{"groups":[{"displayName":"Gemini Models","buckets":[]}]}}),
            "Gemini 3.8 Flash (High)"
        ));
    }

    #[test]
    fn bad_readings_stay_unknown_and_reset_distance_never_names_a_window() {
        let rows = windows(
            &json!({"response":{"groups":[{"displayName":"Native group","buckets":[
                {"window":"weekly","remainingFraction":0.0,"resetTime":"2026-10-15T10:15:00Z"},
                {"window":"5h","remainingFraction":1.2,"resetTime":"invalid"},
                {"window":"future","displayName":"Native future limit","remainingFraction":null},
                {"window":"5h","remainingFraction":-0.1}
            ]}]}}),
            None,
        );
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].label, "Seven day · Native group");
        assert_eq!(rows[0].remaining_percent, Some(0));
        assert_eq!(rows[0].used_percent, Some(100));
        assert_eq!(rows[1].remaining_percent, None);
        assert_eq!(rows[1].used_percent, None);
        assert_eq!(rows[1].resets_at, None);
        assert_eq!(rows[2].label, "Native future limit · Native group");
        assert_eq!(rows[2].remaining_percent, None);
        assert_eq!(rows[3].remaining_percent, None);
    }

    #[test]
    fn parenthesized_model_identities_like_orchestrator_match_their_declared_group() {
        let status = json!({"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[
            {"label":"Gemini 4 Neon (High)","modelId":"gemini-4-neon-high"},
            {"label":"Gemini 4 Neon (XHigh)","modelId":"gemini-4-neon-xhigh"},
            {"label":"Orchestrator (Neon)","modelId":"orchestrator-neon"},
            {"label":"Orchestrator (Carbon)","modelId":"orchestrator-carbon"},
            {"label":"Orchestrator (Argon)","modelId":"orchestrator-argon"},
            {"label":"Gemini 3.8 Flash (Low)","modelId":"gemini-3.8-flash-low"},
            {"label":"Claude Opus 4.6 (Thinking)","modelId":"claude-opus-4-6-thinking"},
            {"label":"Claude Sonnet 5.5 (Low)","modelId":"claude-sonnet-5-5-low"}
        ]}}});
        let summary = json!({"response":{"groups":[
            {"displayName":"Gemini Models",
             "description":"Models within this group: Gemini 4 Neon, Orchestrator (Neon), Orchestrator (Carbon), Orchestrator (Argon), Gemini 3.8 Flash",
             "buckets":[
                 {"window":"weekly","remainingFraction":0.97,"resetTime":"2026-11-28T10:12:50Z"},
                 {"window":"5h","remainingFraction":0.91,"resetTime":"2026-11-21T15:12:50Z"}
             ]},
            {"displayName":"Claude and GPT models",
             "description":"Models within this group: Claude Opus 4.6, Claude Sonnet 5.5",
             "buckets":[
                 {"window":"weekly","remainingFraction":1.0}
             ]}
        ]}});
        for id in [
            "Orchestrator (Neon)",
            "Orchestrator (Carbon)",
            "Orchestrator (Argon)",
            "Gemini 4 Neon (XHigh)",
        ] {
            assert!(names_model(&summary, id), "{id} should be named");
            let mw = model_windows(&summary, id, Some(&status));
            assert_eq!(mw.len(), 2, "{id} should get both weekly and 5h windows");
            assert_eq!(mw[0].label, "Seven day · Gemini Models");
            assert_eq!(mw[1].label, "Five hour · Gemini Models");
        }
        assert!(
            !names_model(&summary, "Orchestrator (Hydrogen)"),
            "unlisted orchestrator must not match another orchestrator"
        );
        let rows = windows(&summary, Some(&status));
        let gemini_models = rows[0].models.as_ref().unwrap();
        assert!(gemini_models.contains(&"Orchestrator (Neon)".into()));
        assert!(gemini_models.contains(&"Orchestrator (Carbon)".into()));
        assert!(gemini_models.contains(&"Orchestrator (Argon)".into()));
        assert!(gemini_models.contains(&"Gemini 4 Neon (XHigh)".into()));
        let claude_models = rows[2].models.as_ref().unwrap();
        assert!(claude_models.contains(&"Claude Opus 4.6 (Thinking)".into()));
        assert!(claude_models.contains(&"Claude Sonnet 5.5 (Low)".into()));
    }

    #[test]
    fn served_empty_or_malformed_summaries_invent_no_windows() {
        for value in [
            json!({"response":{"groups":[]}}),
            json!({}),
            json!({"response":{"groups":[{"buckets":[{"window":"weekly","remainingFraction":1.0}]}]}}),
        ] {
            assert!(windows(&value, None).is_empty());
        }
    }
}
