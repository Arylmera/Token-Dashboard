//! Pricing table + plan-aware cost computation.
//!
//! Direct port of `token_dashboard/pricing.py`. The pricing JSON lives at
//! `token_dashboard/pricing.json` and is shared with the 3.x runtime —
//! see plan §"Pricing data". To avoid a runtime FS dependency on that
//! exact path (it shifts under `crates/` builds), we `include_str!` the
//! file at compile time and expose an `embedded()` constructor; callers
//! that want to A/B a pricing tweak can layer overrides via
//! `apply_overrides`.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

const EMBEDDED_PRICING_JSON: &str = include_str!("../pricing.json");

pub const PRICING_FIELDS: &[&str] = &[
    "input",
    "output",
    "cache_read",
    "cache_create_5m",
    "cache_create_1h",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRates {
    #[serde(default)]
    pub tier: Option<String>,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_create_5m: f64,
    pub cache_create_1h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierRates {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_create_5m: f64,
    pub cache_create_1h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub monthly: f64,
    pub label: String,
}

/// Per-plan sonnet-equivalent token caps for the 5h session and the
/// rolling weekly window. `None` means "no cap" (api/pay-per-token).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PlanLimits {
    #[serde(default)]
    pub five_hour: Option<i64>,
    #[serde(default)]
    pub weekly: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LimitsMeta {
    #[serde(default)]
    pub last_verified: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub source_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Pricing {
    #[serde(default)]
    pub models: HashMap<String, ModelRates>,
    #[serde(default)]
    pub tier_fallback: HashMap<String, TierRates>,
    #[serde(default)]
    pub tier_weight: HashMap<String, f64>,
    #[serde(default)]
    pub plans: HashMap<String, Plan>,
    #[serde(default)]
    pub limits: HashMap<String, PlanLimits>,
    #[serde(default)]
    pub limits_meta: LimitsMeta,
}

impl Pricing {
    /// Pricing data baked into the binary at build time. This is the
    /// default the cli and any downstream caller should reach for.
    pub fn embedded() -> Self {
        serde_json::from_str(EMBEDDED_PRICING_JSON).expect("embedded pricing.json must parse")
    }

    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self, std::io::Error> {
        let s = std::fs::read_to_string(path.as_ref())?;
        serde_json::from_str(&s)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

/// The newest listed model of a tier, by the numbers in its name. It stands for
/// the tier in estimates that compare against no model in particular, so an
/// edited price reaches them. A table without one gives the tier name itself.
pub fn newest_model<'a>(tier: &'a str, pricing: &'a Pricing) -> &'a str {
    let version = |name: &str| -> Vec<u32> {
        strip_date_suffix(name)
            .split('-')
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    pricing
        .models
        .keys()
        .filter(|name| tier_from_name(name) == Some(tier))
        .max_by_key(|name| (version(name), name.as_str()))
        .map_or(tier, String::as_str)
}

/// Token usage for a single message or aggregation row.
#[derive(Debug, Clone, Copy, Default)]
pub struct Usage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

/// Query rows that carry the five usage columns convert straight to `Usage`,
/// so a caller prices a row with `cost_for(model, &Usage::from(&row), …)`.
macro_rules! usage_from_rows {
    ($($row:ty),+ $(,)?) => {$(
        impl From<&$row> for Usage {
            fn from(r: &$row) -> Self {
                Self {
                    input_tokens: r.input_tokens,
                    output_tokens: r.output_tokens,
                    cache_read_tokens: r.cache_read_tokens,
                    cache_create_5m_tokens: r.cache_create_5m_tokens,
                    cache_create_1h_tokens: r.cache_create_1h_tokens,
                }
            }
        }
    )+};
}

usage_from_rows!(
    crate::queries::ProjectModelUsage,
    crate::day::DayHourRow,
    crate::day::DayModelRow,
    crate::day::DayProjectRow,
    crate::day::DaySessionRow,
    crate::queries::DailyModelRow,
    crate::queries::ExpensivePromptRow,
    crate::queries::HourlyRow,
    crate::queries::ModelRow,
    crate::queries::PhaseSplitRow,
    crate::queries::SessionModelUsage,
    crate::queries::TagAggregateRow,
);

#[derive(Debug, Clone, Serialize)]
pub struct CostBreakdown {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_create_5m: f64,
    pub cache_create_1h: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CostResult {
    /// `None` when no rates match. Matches python `cost_for` returning
    /// `{"usd": None, ...}`.
    pub usd: Option<f64>,
    pub estimated: bool,
    pub breakdown: Option<CostBreakdown>,
}

fn strip_date_suffix(model: &str) -> &str {
    // Python uses regex `-\d{8}$`. Equivalent: 9 trailing chars are `-` +
    // 8 digits.
    if model.len() <= 9 {
        return model;
    }
    let (head, tail) = model.split_at(model.len() - 9);
    let bytes = tail.as_bytes();
    if bytes[0] == b'-' && bytes[1..].iter().all(|b| b.is_ascii_digit()) {
        head
    } else {
        model
    }
}

pub(crate) fn tier_from_name(model: &str) -> Option<&'static str> {
    let lower = model.to_lowercase();
    ["fable", "opus", "sonnet", "haiku"]
        .into_iter()
        .find(|tier| lower.contains(tier))
}

/// Compute per-model usage cost. Mirrors `pricing.cost_for` line-for-line.
pub fn cost_for(model: &str, usage: &Usage, pricing: &Pricing) -> CostResult {
    let mut estimated = false;
    let rates: Option<TierRates> = if let Some(r) = pricing.models.get(model) {
        Some(model_to_tier_rates(r))
    } else {
        let stripped = strip_date_suffix(model);
        if stripped != model {
            pricing.models.get(stripped).map(model_to_tier_rates)
        } else {
            None
        }
    }
    .or_else(|| {
        let tier = tier_from_name(model)?;
        let r = pricing.tier_fallback.get(tier)?.clone();
        estimated = true;
        Some(r)
    });

    let Some(rates) = rates else {
        return CostResult {
            usd: None,
            estimated: true,
            breakdown: None,
        };
    };

    let bd = CostBreakdown {
        input: usage.input_tokens as f64 * rates.input / 1_000_000.0,
        output: usage.output_tokens as f64 * rates.output / 1_000_000.0,
        cache_read: usage.cache_read_tokens as f64 * rates.cache_read / 1_000_000.0,
        cache_create_5m: usage.cache_create_5m_tokens as f64 * rates.cache_create_5m / 1_000_000.0,
        cache_create_1h: usage.cache_create_1h_tokens as f64 * rates.cache_create_1h / 1_000_000.0,
    };
    let total = bd.input + bd.output + bd.cache_read + bd.cache_create_5m + bd.cache_create_1h;
    CostResult {
        usd: Some(round6(total)),
        estimated,
        breakdown: Some(bd),
    }
}

fn model_to_tier_rates(m: &ModelRates) -> TierRates {
    TierRates {
        input: m.input,
        output: m.output,
        cache_read: m.cache_read,
        cache_create_5m: m.cache_create_5m,
        cache_create_1h: m.cache_create_1h,
    }
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

const OVERRIDES_KEY: &str = "pricing_overrides_json";

/// Per-model pricing overrides keyed by model id. Each inner map has
/// keys from `PRICING_FIELDS`. Mirrors python `get_pricing_overrides`.
pub type Overrides = HashMap<String, HashMap<String, f64>>;

fn open_db<P: AsRef<Path>>(db: P) -> rusqlite::Result<rusqlite::Connection> {
    let c = rusqlite::Connection::open(db.as_ref())?;
    c.busy_timeout(std::time::Duration::from_secs(30))?;
    Ok(c)
}

pub fn get_pricing_overrides<P: AsRef<Path>>(db: P) -> rusqlite::Result<Overrides> {
    let c = open_db(db)?;
    let raw: Option<String> = c
        .query_row("SELECT v FROM plan WHERE k=?", [OVERRIDES_KEY], |r| {
            r.get(0)
        })
        .ok();
    let Some(s) = raw else {
        return Ok(HashMap::new());
    };
    let parsed: Result<Overrides, _> = serde_json::from_str(&s);
    Ok(parsed.unwrap_or_default())
}

fn write_overrides<P: AsRef<Path>>(db: P, overrides: &Overrides) -> rusqlite::Result<()> {
    let c = open_db(db)?;
    if overrides.is_empty() {
        c.execute("DELETE FROM plan WHERE k=?", [OVERRIDES_KEY])?;
    } else {
        let s = serde_json::to_string(overrides).unwrap_or_else(|_| "{}".into());
        c.execute(
            "INSERT OR REPLACE INTO plan (k, v) VALUES (?, ?)",
            rusqlite::params![OVERRIDES_KEY, s],
        )?;
    }
    Ok(())
}

/// `base` with the user's overrides: the prices every report must use.
pub fn effective<P: AsRef<Path>>(db: P, base: &Pricing) -> rusqlite::Result<Pricing> {
    Ok(apply_overrides(base, &get_pricing_overrides(db)?))
}

/// Merge `partial` into the override row for `model`. Returns the
/// resulting per-model override (empty map signals fully cleared).
pub fn set_pricing_override<P: AsRef<Path>>(
    db: P,
    model: &str,
    partial: &HashMap<String, f64>,
) -> rusqlite::Result<HashMap<String, f64>> {
    let mut overrides = get_pricing_overrides(db.as_ref())?;
    let entry = overrides.entry(model.to_string()).or_default();
    for k in PRICING_FIELDS {
        if let Some(v) = partial.get(*k) {
            entry.insert((*k).into(), *v);
        }
    }
    if entry.is_empty() {
        overrides.remove(model);
    }
    let resulting = overrides.get(model).cloned().unwrap_or_default();
    write_overrides(db, &overrides)?;
    Ok(resulting)
}

pub fn clear_pricing_override<P: AsRef<Path>>(db: P, model: &str) -> rusqlite::Result<()> {
    let mut overrides = get_pricing_overrides(db.as_ref())?;
    if overrides.remove(model).is_some() {
        write_overrides(db, &overrides)?;
    }
    Ok(())
}

pub fn clear_all_pricing_overrides<P: AsRef<Path>>(db: P) -> rusqlite::Result<()> {
    write_overrides(db, &HashMap::new())
}

/// Return a `Pricing` deep-copy with per-model override fields merged in.
/// Mirrors python `apply_pricing_overrides`.
pub fn apply_overrides(pricing: &Pricing, overrides: &Overrides) -> Pricing {
    if overrides.is_empty() {
        return pricing.clone();
    }
    let mut merged = pricing.clone();
    for (model, fields) in overrides {
        let Some(rates) = merged.models.get_mut(model) else {
            continue;
        };
        for (k, v) in fields {
            match k.as_str() {
                "input" => rates.input = *v,
                "output" => rates.output = *v,
                "cache_read" => rates.cache_read = *v,
                "cache_create_5m" => rates.cache_create_5m = *v,
                "cache_create_1h" => rates.cache_create_1h = *v,
                _ => {}
            }
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_model_goes_by_the_version() {
        let mut p = Pricing::embedded();
        assert_eq!(newest_model("sonnet", &p), "claude-sonnet-5-6");
        let rates = p.models["claude-sonnet-5"].clone();
        for name in ["claude-sonnet-5-10", "claude-3-7-sonnet-20250219"] {
            p.models.insert(name.into(), rates.clone());
        }
        assert_eq!(newest_model("sonnet", &p), "claude-sonnet-5-10");
        p.models.clear();
        assert_eq!(newest_model("sonnet", &p), "sonnet");
    }

    #[test]
    fn embedded_loads() {
        let p = Pricing::embedded();
        assert!(p.models.contains_key("claude-fable-5"));
        assert!(p.models.contains_key("claude-opus-5"));
        assert!(p.models.contains_key("claude-opus-4-8"));
        assert!(p.models.contains_key("claude-opus-4-7"));
        assert!(p.models.contains_key("claude-sonnet-5"));
        assert!(p.tier_fallback.contains_key("fable"));
        assert!(p.tier_fallback.contains_key("sonnet"));
        assert!(p.tier_weight.contains_key("fable"));
    }

    #[test]
    fn cost_for_sonnet_5_uses_table() {
        let p = Pricing::embedded();
        let r = cost_for(
            "claude-sonnet-5",
            &Usage {
                input_tokens: 1_000_000,
                output_tokens: 1_000_000,
                ..Default::default()
            },
            &p,
        );
        assert!(!r.estimated);
        assert_eq!(r.usd, Some(12.0)); // $2/M input + $10/M output
    }

    #[test]
    fn cost_for_new_models_use_table() {
        let p = Pricing::embedded();
        let usage = Usage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            ..Default::default()
        };
        for (model, usd) in [
            ("claude-opus-5-6", 24.0),   // $4 + $20
            ("claude-opus-5-5", 24.0),   // $4 + $20
            ("claude-fable-5-2", 48.0),  // $8 + $40
            ("claude-mythos-5-2", 48.0), // no tier in name: must hit the row
            ("claude-fable-5-1", 60.0),  // $10 + $50
            ("claude-mythos-5-1", 60.0), // no tier in name: must hit the row
            ("claude-mythos-5", 60.0),
            ("claude-sonnet-5-6", 12.0), // $2 + $10
            ("claude-sonnet-5-5", 12.0), // $2 + $10
            ("claude-haiku-5-5", 0.6),   // $0.10 + $0.50
        ] {
            let r = cost_for(model, &usage, &p);
            assert!(!r.estimated, "{model}");
            assert_eq!(r.usd, Some(usd), "{model}");
        }
    }

    #[test]
    fn cost_for_fable_uses_table() {
        let p = Pricing::embedded();
        let r = cost_for(
            "claude-fable-5",
            &Usage {
                input_tokens: 1_000_000,
                output_tokens: 1_000_000,
                ..Default::default()
            },
            &p,
        );
        assert!(!r.estimated);
        assert_eq!(r.usd, Some(60.0)); // $10/M input + $50/M output
    }

    #[test]
    fn cost_for_opus_5_uses_table() {
        let p = Pricing::embedded();
        // Bare id and the dated-snapshot form transcripts may carry.
        for model in ["claude-opus-5", "claude-opus-5-20260601"] {
            let r = cost_for(
                model,
                &Usage {
                    input_tokens: 1_000_000,
                    output_tokens: 1_000_000,
                    cache_read_tokens: 1_000_000,
                    cache_create_5m_tokens: 1_000_000,
                    cache_create_1h_tokens: 1_000_000,
                },
                &p,
            );
            // Not estimated: proves the exact row matched, not the opus
            // tier fallback (which carries identical rates).
            assert!(!r.estimated, "{model}: should resolve to exact rates");
            // $5 in + $25 out + $0.50 cache read + $6.25 5m + $10 1h
            assert_eq!(r.usd, Some(46.75), "{model}");
        }
    }

    #[test]
    fn cost_for_opus_uses_table() {
        let p = Pricing::embedded();
        let r = cost_for(
            "claude-opus-4-7",
            &Usage {
                input_tokens: 1_000_000,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_create_5m_tokens: 0,
                cache_create_1h_tokens: 0,
            },
            &p,
        );
        assert!(!r.estimated);
        assert_eq!(r.usd, Some(5.0)); // $5/M input on opus-4-7
    }

    #[test]
    fn cost_for_unknown_model_with_tier_in_name_falls_back() {
        let p = Pricing::embedded();
        let r = cost_for(
            "claude-sonnet-9000-pre-release",
            &Usage {
                input_tokens: 1_000_000,
                ..Default::default()
            },
            &p,
        );
        assert!(r.estimated);
        assert!(r.usd.unwrap() > 0.0);
    }

    #[test]
    fn cost_for_completely_unknown_model_returns_none() {
        let p = Pricing::embedded();
        let r = cost_for(
            "gpt-9001",
            &Usage {
                input_tokens: 1_000_000,
                ..Default::default()
            },
            &p,
        );
        assert!(r.estimated);
        assert!(r.usd.is_none());
    }

    #[test]
    fn cost_for_codex_models_uses_table() {
        let p = Pricing::embedded();
        for model in ["gpt-5", "gpt-5-codex", "gpt-5.2-codex", "gpt-5.4"] {
            let r = cost_for(
                model,
                &Usage {
                    input_tokens: 1_000_000,
                    output_tokens: 1_000_000,
                    cache_read_tokens: 0,
                    cache_create_5m_tokens: 0,
                    cache_create_1h_tokens: 0,
                },
                &p,
            );
            assert!(!r.estimated, "{model}: should resolve to exact rates");
            assert_eq!(r.usd, Some(11.25), "{model}: $1.25 input + $10 output");
        }
    }

    #[test]
    fn date_suffix_stripped() {
        assert_eq!(
            strip_date_suffix("claude-opus-4-7-20260214"),
            "claude-opus-4-7"
        );
        assert_eq!(strip_date_suffix("claude-opus-4-7"), "claude-opus-4-7");
        assert_eq!(strip_date_suffix("short"), "short");
    }
}
