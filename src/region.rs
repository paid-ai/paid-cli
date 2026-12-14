use anyhow::{Result, bail};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub key: String,
    pub label: String,
    pub legacy_base_url: String,
    pub base_url: String,
    pub dashboard_url: String,
}

const BUILT_IN: [(&str, &str, &str, &str); 2] = [
    (
        "us",
        "https://api.agentpaid.io/api/v2",
        "https://api.paid.ai",
        "https://app.paid.ai",
    ),
    (
        "eu",
        "https://api.eu.agentpaid.io/api/v2",
        "https://api.eu.paid.ai",
        "https://app.eu.paid.ai",
    ),
];

pub fn all() -> Vec<Region> {
    if let Some(regions) = std::env::var("PAID_CLI_REGIONS")
        .ok()
        .and_then(|text| from_json(&text))
    {
        return regions;
    }
    BUILT_IN
        .iter()
        .map(|(key, legacy, base, dashboard)| Region {
            key: key.to_string(),
            label: key.to_uppercase(),
            legacy_base_url: legacy.to_string(),
            base_url: base.to_string(),
            dashboard_url: dashboard.to_string(),
        })
        .collect()
}

fn from_json(text: &str) -> Option<Vec<Region>> {
    let Value::Object(map) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    map.iter()
        .map(|(key, value)| {
            let field = |name: &str| value.get(name)?.as_str().map(str::to_string);
            Some(Region {
                key: key.clone(),
                label: key.to_uppercase(),
                legacy_base_url: field("legacyBaseUrl")?,
                base_url: field("baseUrl")?,
                dashboard_url: field("dashboardUrl").unwrap_or_default(),
            })
        })
        .collect()
}

pub fn find(key: &str) -> Option<Region> {
    all().into_iter().find(|region| region.key == key)
}

pub fn parse(value: &str) -> Result<Region> {
    let wanted = value.trim().to_lowercase();
    let regions = all();
    if let Some(region) = regions.iter().find(|region| region.key == wanted) {
        return Ok(region.clone());
    }
    let keys: Vec<&str> = regions.iter().map(|region| region.key.as_str()).collect();
    bail!(
        "Unknown region \"{}\". Use {}.",
        value.trim(),
        keys.join(" or ")
    )
}

pub fn requested(flag: Option<&str>) -> Result<Option<Region>> {
    let value = crate::config::trimmed(flag)
        .or_else(|| crate::config::trimmed(std::env::var("PAID_REGION").ok().as_deref()));
    value.as_deref().map(parse).transpose()
}

pub fn key_for_issuer(issuer: &str) -> String {
    region_for_issuer(issuer)
        .map(|region| region.key)
        .unwrap_or_else(|| issuer.to_string())
}

pub fn region_for_issuer(issuer: &str) -> Option<Region> {
    let issuer = issuer.trim_end_matches('/');
    all().into_iter().find(|region| {
        crate::oauth::issuer_from_base_url(&region.legacy_base_url)
            .is_ok_and(|origin| origin == issuer)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_us_then_eu() {
        let regions = all();
        assert_eq!(regions[0].key, "us");
        assert_eq!(
            regions[0].legacy_base_url,
            "https://api.agentpaid.io/api/v2"
        );
        assert_eq!(regions[0].base_url, "https://api.paid.ai");
        assert_eq!(regions[1].key, "eu");
        assert_eq!(regions[1].label, "EU");
        assert_eq!(
            regions[1].legacy_base_url,
            "https://api.eu.agentpaid.io/api/v2"
        );
        assert_eq!(regions[1].base_url, "https://api.eu.paid.ai");
        assert_eq!(regions[1].dashboard_url, "https://app.eu.paid.ai");
    }

    #[test]
    fn parses_any_case_and_names_the_choices() {
        assert_eq!(parse(" EU ").unwrap().key, "eu");
        assert_eq!(
            parse("asia").unwrap_err().to_string(),
            "Unknown region \"asia\". Use us or eu."
        );
    }

    #[test]
    fn keys_sign_ins_by_region_or_issuer() {
        assert_eq!(key_for_issuer("https://api.agentpaid.io"), "us");
        assert_eq!(key_for_issuer("https://api.eu.agentpaid.io/"), "eu");
        assert_eq!(
            key_for_issuer("http://localhost:20001"),
            "http://localhost:20001"
        );
    }

    #[test]
    fn reads_a_test_table() {
        let regions = from_json(
            r#"{"us":{"legacyBaseUrl":"http://127.0.0.1:1/api/v2","baseUrl":"http://127.0.0.1:1"},
                "eu":{"legacyBaseUrl":"http://127.0.0.1:2/api/v2","baseUrl":"http://127.0.0.1:2"}}"#,
        )
        .unwrap();
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[1].label, "EU");
        assert_eq!(regions[1].base_url, "http://127.0.0.1:2");
        assert!(from_json("[]").is_none());
    }
}
