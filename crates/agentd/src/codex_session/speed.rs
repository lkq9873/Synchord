use serde_json::Value;
use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
};

pub(super) const OPTION_ID: &str = "fast_mode";
const FAST_DESCRIPTION: &str = "1.5x speed, increased usage";

#[derive(Clone, Copy, Default)]
pub(super) enum Speed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

impl Speed {
    pub(super) fn from_value(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Standard),
            "on" => Some(Self::Fast),
            "ultrafast" => Some(Self::Ultrafast),
            _ => None,
        }
    }

    pub(super) fn value(self) -> &'static str {
        match self {
            Self::Standard => "off",
            Self::Fast => "on",
            Self::Ultrafast => "ultrafast",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ModelSpeeds {
    fast_id: Option<&'static str>,
    /// What the catalog itself says the fast tier is, where it says it.
    fast_description: Option<String>,
    ultrafast: Option<SessionConfigChoice>,
}

impl ModelSpeeds {
    pub(super) fn parse(model: &Value) -> Self {
        let tiers = model
            .get("serviceTiers")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let fast = tiers.iter().find(|tier| {
            matches!(
                tier.get("id").and_then(Value::as_str),
                Some("priority" | "fast")
            )
        });
        let fast_id = fast.and_then(|tier| match tier.get("id").and_then(Value::as_str) {
            Some("priority") => Some("priority"),
            Some("fast") => Some("fast"),
            _ => None,
        });
        let fast_description = fast
            .and_then(|tier| tier.get("description"))
            .and_then(Value::as_str)
            .filter(|description| !description.is_empty())
            .map(str::to_owned);
        let fast_id = fast_id.or_else(|| {
            // Older catalogs use this deprecated field for Fast.
            model
                .get("additionalSpeedTiers")
                .and_then(Value::as_array)
                .filter(|tiers| tiers.iter().any(|tier| tier.as_str() == Some("fast")))
                .map(|_| "fast")
        });
        let ultrafast = tiers
            .iter()
            .find(|tier| tier["id"] == "ultrafast")
            .map(|tier| SessionConfigChoice {
                value: Speed::Ultrafast.value().into(),
                name: tier
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Ultrafast")
                    .into(),
                description: tier
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|description| !description.is_empty())
                    .map(str::to_owned),
            });
        Self {
            fast_id,
            fast_description,
            ultrafast,
        }
    }

    /// The fast tier's words: the catalog's own for this model where it
    /// gives them, Synchord's standing words where it does not.
    fn fast_words(&self) -> String {
        self.fast_description
            .clone()
            .unwrap_or_else(|| FAST_DESCRIPTION.into())
    }

    pub(super) fn offered(&self) -> bool {
        self.fast_id.is_some() || self.ultrafast.is_some()
    }

    pub(super) fn request_value(&self, speed: Speed) -> Option<&'static str> {
        match speed {
            Speed::Standard => Some("default"),
            Speed::Fast => self.fast_id,
            Speed::Ultrafast => self.ultrafast.as_ref().map(|_| "ultrafast"),
        }
    }

    pub(super) fn available_speed(&self, speed: Speed) -> Speed {
        if self.request_value(speed).is_some() {
            speed
        } else {
            Speed::Standard
        }
    }

    pub(super) fn option(&self, speed: Speed) -> Option<SessionConfigOption> {
        if !self.offered() {
            return None;
        }
        let mut choices = vec![SessionConfigChoice {
            value: Speed::Standard.value().into(),
            name: "Off".into(),
            description: Some("Default speed, normal usage".into()),
        }];
        if self.fast_id.is_some() {
            choices.push(SessionConfigChoice {
                value: Speed::Fast.value().into(),
                name: if self.ultrafast.is_some() {
                    "Fast"
                } else {
                    "On"
                }
                .into(),
                description: Some(self.fast_words()),
            });
        }
        choices.extend(self.ultrafast.clone());
        Some(SessionConfigOption {
            id: OPTION_ID.into(),
            name: "Fast mode".into(),
            description: self.ultrafast.is_none().then(|| self.fast_words()),
            category: Some("model".into()),
            current_value: SessionConfigValue::String(self.available_speed(speed).value().into()),
            choices,
            change_behavior: SessionConfigChangeBehavior::Live,
        })
    }
}
