use std::path::PathBuf;

use anyhow::{Result, bail};
use serde_json::{Map, Value};

use crate::region::Region;

pub const DEFAULT_ENVIRONMENT_NAME: &str = "sandbox";
pub const DEFAULT_ENVIRONMENT_TYPE: &str = "Sandbox";
const FALLBACK_LEGACY_BASE_URL: &str = "https://api.agentpaid.io/api/v2";
const FALLBACK_BASE_URL: &str = "https://api.paid.ai";

#[derive(Default, Debug, Clone)]
pub struct Globals {
    pub api_key: Option<String>,
    pub api_version: Option<String>,
    pub legacy_base_url: Option<String>,
    pub base_url: Option<String>,
    pub beta: Vec<String>,
    pub env: Option<String>,
    pub json: bool,
    pub org: Option<String>,
    pub pretty: bool,
    pub region: Option<String>,
    pub timeout_ms: Option<u64>,
}

pub struct ResolvedAuth {
    pub api_key: String,
    pub legacy_base_url: String,
    pub base_url: String,
    pub organization_id: Option<String>,
}

pub fn trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn env_var(name: &str) -> Option<String> {
    trimmed(std::env::var(name).ok().as_deref())
}

pub fn config_path() -> PathBuf {
    match env_var("PAID_CONFIG") {
        Some(path) => std::path::absolute(&path).unwrap_or_else(|_| PathBuf::from(path)),
        None => home_dir().join(".paid.json"),
    }
}

pub fn home_dir() -> PathBuf {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = if cfg!(windows) {
        set("USERPROFILE").or_else(|| set("HOME"))
    } else {
        set("HOME")
    };
    home.map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub struct Config(pub Map<String, Value>);

impl Config {
    pub fn load() -> Result<Config> {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Value>(&text)? {
                Value::Object(map) => Ok(Config(map)),
                _ => Ok(Config(Map::new())),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Config(Map::new())),
            Err(error) => Err(error.into()),
        }
    }

    pub fn active_environment(&self) -> Option<&str> {
        self.0.get("active_environment").and_then(Value::as_str)
    }

    pub fn environments(&self) -> Vec<(&String, &Map<String, Value>)> {
        self.0
            .get("environments")
            .and_then(Value::as_object)
            .map(|envs| {
                crate::json::js_entries(envs)
                    .into_iter()
                    .map(|(name, env)| (name, env.as_object().unwrap_or(empty())))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn environment(&self, name: &str) -> Option<&Map<String, Value>> {
        self.0
            .get("environments")?
            .as_object()?
            .get(name)?
            .as_object()
    }

    pub fn selected_environment_name(&self, env: Option<&str>) -> Option<String> {
        trimmed(env)
            .or_else(|| env_var("PAID_ENV"))
            .or_else(|| env_var("PAID_ACTIVE_ENVIRONMENT"))
            .or_else(|| self.active_environment().map(str::to_string))
    }
}

fn empty() -> &'static Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Map::new)
}

pub fn string_field<'a>(environment: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    environment?.get(key)?.as_str()
}

#[derive(Debug, Default, Clone)]
pub struct Regions {
    pub requested: Option<Region>,
    pub profile: Option<Region>,
}

impl Regions {
    pub fn active(&self) -> Option<&Region> {
        self.requested.as_ref().or(self.profile.as_ref())
    }
}

pub fn regions(globals: &Globals, environment: Option<&Environment>) -> Result<Regions> {
    Ok(Regions {
        requested: crate::region::requested(globals.region.as_deref())?,
        profile: profile_region_key(environment).and_then(|key| crate::region::find(&key)),
    })
}

fn profile_region_key(environment: Option<&Environment>) -> Option<String> {
    if trimmed(string_field(environment, "api_key")).is_some() {
        return trimmed(string_field(environment, "region"));
    }
    environment
        .and_then(|env| env.get("login"))
        .and_then(Value::as_object)
        .map(sign_in_key)
}

pub fn selected_legacy_base_url(
    flag: Option<&str>,
    default: Option<&str>,
    environment: Option<&Map<String, Value>>,
    regions: &Regions,
) -> String {
    trimmed(flag)
        .or_else(|| env_var("PAID_LEGACY_BASE_URL"))
        .or_else(|| {
            regions
                .requested
                .as_ref()
                .map(|r| r.legacy_base_url.clone())
        })
        .or_else(|| trimmed(string_field(environment, "endpoint")))
        .or_else(|| regions.profile.as_ref().map(|r| r.legacy_base_url.clone()))
        .or_else(|| trimmed(default))
        .unwrap_or_else(|| FALLBACK_LEGACY_BASE_URL.to_string())
}

pub fn resolve_base_url(
    flag: Option<&str>,
    default: Option<&str>,
    environment: Option<&Map<String, Value>>,
    regions: &Regions,
) -> String {
    trimmed(flag)
        .or_else(|| env_var("PAID_BASE_URL"))
        .or_else(|| regions.requested.as_ref().map(|r| r.base_url.clone()))
        .or_else(|| trimmed(string_field(environment, "datedEndpoint")))
        .or_else(|| regions.profile.as_ref().map(|r| r.base_url.clone()))
        .or_else(|| trimmed(default))
        .unwrap_or_else(|| FALLBACK_BASE_URL.to_string())
}

pub fn sign_in_key(login: &Environment) -> String {
    crate::region::key_for_issuer(login.get("issuer").and_then(Value::as_str).unwrap_or(""))
}

pub fn sign_ins(environment: Option<&Environment>) -> Vec<(String, Environment)> {
    let Some(environment) = environment else {
        return Vec::new();
    };
    let mut found = Vec::new();
    if let Some(login) = environment
        .get("login")
        .filter(|login| truthy(Some(login)))
        .and_then(Value::as_object)
    {
        found.push((sign_in_key(login), login.clone()));
    }
    if let Some(others) = environment.get("logins").and_then(Value::as_object) {
        for (key, login) in others {
            if let Some(login) = login.as_object()
                && !found.iter().any(|(k, _)| k == key)
            {
                found.push((key.clone(), login.clone()));
            }
        }
    }
    found
}

fn put_sign_in(env: &mut Environment, key: &str, login: Environment) {
    let in_use = env
        .get("login")
        .and_then(Value::as_object)
        .is_some_and(|current| sign_in_key(current) == key);
    if in_use {
        env.insert("login".into(), Value::Object(login));
    } else {
        let mut others = match env.get("logins") {
            Some(Value::Object(others)) => others.clone(),
            _ => Map::new(),
        };
        others.insert(key.into(), Value::Object(login));
        env.insert("logins".into(), Value::Object(others));
    }
}

fn use_sign_in(env: &mut Environment, key: &str, login: Environment) {
    let mut others = match env.get("logins") {
        Some(Value::Object(others)) => others.clone(),
        _ => Map::new(),
    };
    if let Some(Value::Object(current)) = env.get("login") {
        let current_key = sign_in_key(current);
        if current_key != key {
            others.insert(current_key, Value::Object(current.clone()));
        }
    }
    others.shift_remove(key);
    env.insert("login".into(), Value::Object(login));
    if others.is_empty() {
        env.shift_remove("logins");
    } else {
        env.insert("logins".into(), Value::Object(others));
    }
}

fn region_label(key: &str) -> String {
    crate::region::find(key)
        .map(|region| format!(" {}", region.label))
        .unwrap_or_default()
}

pub fn is_expiring(login: &Map<String, Value>) -> bool {
    let expires_at = login
        .get("expires_at")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as f64)
        .unwrap_or(0.0);
    expires_at - 60.0 <= now
}

pub fn resolve_auth(
    globals: &Globals,
    default_legacy: &str,
    default_base: &str,
) -> Result<ResolvedAuth> {
    let config = Config::load()?;
    let selected = config.selected_environment_name(globals.env.as_deref());
    let environment = selected
        .as_deref()
        .and_then(|name| config.environment(name));
    let regions = regions(globals, environment)?;
    let legacy_base_url = selected_legacy_base_url(
        globals.legacy_base_url.as_deref(),
        Some(default_legacy),
        environment,
        &regions,
    );
    let base_url = resolve_base_url(
        globals.base_url.as_deref(),
        Some(default_base),
        environment,
        &regions,
    );
    let api_key = trimmed(globals.api_key.as_deref())
        .or_else(|| env_var("PAID_API_KEY"))
        .or_else(|| trimmed(string_field(environment, "api_key")));
    if let Some(api_key) = api_key {
        return Ok(ResolvedAuth {
            api_key,
            legacy_base_url,
            base_url,
            organization_id: None,
        });
    }

    if selected.is_some() && !sign_ins(environment).is_empty() {
        let resolved = resolve_login(globals)?;
        return Ok(ResolvedAuth {
            api_key: resolved
                .login
                .get("access_token")
                .map(crate::json::js_string)
                .unwrap_or_default(),
            legacy_base_url,
            base_url,
            organization_id: resolved.organization_id,
        });
    }

    bail!(
        "Not signed in to Paid. Run 'paid login', or use an API key: 'paid login -i', --api-key, or PAID_API_KEY."
    )
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(_) => true,
    }
}

pub type Environment = Map<String, Value>;

pub struct ResolvedLogin {
    pub env_name: String,
    pub key: String,
    pub login: Environment,
    pub organization_id: Option<String>,
}

pub fn resolve_login(globals: &Globals) -> Result<ResolvedLogin> {
    let selected = select_login(globals)?;
    let login = fresh_login(&selected.env_name, &selected.key)?;
    Ok(ResolvedLogin { login, ..selected })
}

pub fn select_login(globals: &Globals) -> Result<ResolvedLogin> {
    let config = Config::load()?;
    let env_name = config.selected_environment_name(globals.env.as_deref());
    let environment = env_name
        .as_deref()
        .and_then(|name| config.environment(name));
    let signed_in = sign_ins(environment);
    let (Some(env_name), Some((in_use, _))) = (env_name.clone(), signed_in.first()) else {
        bail!("Not signed in. Run 'paid login'.");
    };
    let key = match crate::region::requested(globals.region.as_deref())? {
        Some(region) if signed_in.iter().any(|(k, _)| *k == region.key) => region.key,
        Some(region) => bail!(
            "Not signed in to Paid {}. Run 'paid login --region {}'.",
            region.label,
            region.key
        ),
        None => in_use.clone(),
    };
    let login = signed_in
        .into_iter()
        .find(|(k, _)| *k == key)
        .map(|(_, login)| login)
        .unwrap_or_default();
    let organization_id = trimmed(globals.org.as_deref())
        .or_else(|| env_var("PAID_ORG"))
        .or_else(|| {
            login
                .get("organization_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        });
    Ok(ResolvedLogin {
        env_name,
        key,
        login,
        organization_id,
    })
}

fn saved_login(env_name: &str, key: &str) -> Result<Environment> {
    let config = Config::load()?;
    sign_ins(config.environment(env_name))
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, login)| login)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Environment profile \"{env_name}\" has no{} sign-in.",
                region_label(key)
            )
        })
}

pub fn fresh_login(env_name: &str, key: &str) -> Result<Environment> {
    let current = saved_login(env_name, key)?;
    if !is_expiring(&current) {
        return Ok(current);
    }
    with_config_lock(|| {
        let latest = saved_login(env_name, key)?;
        if !is_expiring(&latest) {
            return Ok(latest);
        }
        let renewed = crate::oauth::refresh_login(&latest)?;
        update_environment_holding_lock(
            env_name,
            |env| {
                put_sign_in(env, key, renewed.clone());
                Ok(())
            },
            false,
        )?;
        Ok(renewed)
    })
}

fn set_or_keep(env: &mut Environment, key: &str, value: Option<String>) {
    if let Some(value) = value {
        env.insert(key.into(), Value::String(value));
    }
}

fn set_type(env: &mut Environment, env_type: Option<String>) {
    match env_type {
        Some(env_type) => {
            env.insert("type".into(), Value::String(env_type));
        }
        None if env.get("type").is_some_and(|t| !t.is_null()) => {}
        None => {
            env.insert(
                "type".into(),
                Value::String(DEFAULT_ENVIRONMENT_TYPE.into()),
            );
        }
    }
}

pub struct ProfileUrls<'a> {
    pub legacy_base_url: Option<&'a str>,
    pub base_url: Option<&'a str>,
    pub env: Option<&'a str>,
    pub env_type: Option<&'a str>,
    pub region: Option<&'a Region>,
}

fn forget_region_urls(env: &mut Environment, urls: &ProfileUrls) {
    if urls.region.is_none() {
        return;
    }
    for (key, given) in [
        ("endpoint", urls.legacy_base_url),
        ("datedEndpoint", urls.base_url),
    ] {
        if trimmed(given).is_none() {
            env.shift_remove(key);
        }
    }
}

pub fn write_api_key_config(api_key: &str, urls: &ProfileUrls) -> Result<()> {
    let env_name = trimmed(urls.env).unwrap_or_else(|| DEFAULT_ENVIRONMENT_NAME.into());
    update_environment(
        &env_name.clone(),
        |env| {
            env.insert("api_key".into(), Value::String(api_key.into()));
            if let Some(region) = urls.region {
                env.insert("region".into(), Value::String(region.key.clone()));
            }
            forget_region_urls(env, urls);
            set_or_keep(env, "endpoint", trimmed(urls.legacy_base_url));
            set_or_keep(env, "datedEndpoint", trimmed(urls.base_url));
            env.insert("name".into(), Value::String(env_name));
            set_type(env, trimmed(urls.env_type));
            Ok(())
        },
        true,
    )
}

pub fn write_login_config(login: Environment, urls: &ProfileUrls) -> Result<()> {
    let env_name = trimmed(urls.env).unwrap_or_else(|| DEFAULT_ENVIRONMENT_NAME.into());
    update_environment(
        &env_name.clone(),
        |env| {
            let key = sign_in_key(&login);
            use_sign_in(env, &key, login);
            forget_region_urls(env, urls);
            set_or_keep(env, "endpoint", trimmed(urls.legacy_base_url));
            set_or_keep(env, "datedEndpoint", trimmed(urls.base_url));
            env.insert("name".into(), Value::String(env_name));
            set_type(env, trimmed(urls.env_type));
            Ok(())
        },
        true,
    )
}

pub fn switch_active_environment(name: &str) -> Result<Environment> {
    let Some(selected) = trimmed(Some(name)) else {
        bail!("Environment profile name is required.");
    };
    with_config_lock(|| {
        let mut config = Config::load()?;
        let Some(environment) = config.environment(&selected).cloned() else {
            bail!(
                "Unknown Paid environment profile \"{selected}\". Run \"paid profile\" to see saved profiles."
            );
        };
        config
            .0
            .insert("active_environment".into(), Value::String(selected));
        write_config(&config.0)?;
        Ok(environment)
    })
}

pub fn clear_login(env_name: &str, key: Option<&str>) -> Result<Vec<(String, Environment)>> {
    with_config_lock(|| {
        let config = Config::load()?;
        let signed_in = sign_ins(config.environment(env_name));
        let (removed, kept): (Vec<_>, Vec<_>) = signed_in
            .into_iter()
            .partition(|(k, _)| key.is_none_or(|key| key == k));
        if removed.is_empty() {
            return Ok(removed);
        }
        update_environment_holding_lock(
            env_name,
            |env| {
                env.shift_remove("login");
                env.shift_remove("logins");
                let mut kept = kept.into_iter();
                if let Some((first_key, first)) = kept.next() {
                    use_sign_in(env, &first_key, first);
                    for (other_key, other) in kept {
                        put_sign_in(env, &other_key, other);
                    }
                }
                Ok(())
            },
            false,
        )?;
        Ok(removed)
    })
}

pub fn set_login_organization(env_name: &str, key: &str, id: &str, name: &str) -> Result<()> {
    update_environment(
        env_name,
        |env| {
            let Some((_, mut login)) = sign_ins(Some(env)).into_iter().find(|(k, _)| k == key)
            else {
                bail!(
                    "Not signed in{} on \"{env_name}\". Run 'paid login' first.",
                    region_label(key)
                );
            };
            login.insert("organization_id".into(), Value::String(id.into()));
            login.insert("organization_name".into(), Value::String(name.into()));
            use_sign_in(env, key, login);
            Ok(())
        },
        false,
    )
}

fn update_environment(
    env_name: &str,
    update: impl FnOnce(&mut Environment) -> Result<()>,
    activate: bool,
) -> Result<()> {
    with_config_lock(|| update_environment_holding_lock(env_name, update, activate))
}

fn update_environment_holding_lock(
    env_name: &str,
    update: impl FnOnce(&mut Environment) -> Result<()>,
    activate: bool,
) -> Result<()> {
    let mut config = Config::load()?.0;
    let mut environments = match config.get("environments") {
        Some(Value::Object(envs)) => envs.clone(),
        _ => Map::new(),
    };
    let mut environment = match environments.get(env_name) {
        Some(Value::Object(env)) => env.clone(),
        _ => Map::new(),
    };
    update(&mut environment)?;
    environments.insert(env_name.into(), Value::Object(environment));
    if activate {
        config.insert("active_environment".into(), Value::String(env_name.into()));
    }
    config.insert("environments".into(), Value::Object(environments));
    write_config(&config)
}

fn write_config(config: &Map<String, Value>) -> Result<()> {
    let path = config_path();
    let directory = path.parent().map(PathBuf::from).unwrap_or_default();
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(".paid.json");
    let temp = directory.join(format!(
        ".{base}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let contents = format!(
        "{}\n",
        crate::json::pretty(&Value::Object(config.clone()), None)
    );
    let result = (|| -> Result<()> {
        std::fs::create_dir_all(&directory)?;
        let mut file = owner_only_new_file(&temp)?;
        std::io::Write::write_all(&mut file, contents.as_bytes())?;
        drop(file);
        set_owner_only(&temp)?;
        std::fs::rename(&temp, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn owner_only_new_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn set_owner_only(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

const LOCK_STALE: std::time::Duration = std::time::Duration::from_secs(30);
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
const LOCK_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(5);

pub fn with_config_lock<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock_path = PathBuf::from(format!("{}.lock", config_path().display()));
    let token = uuid::Uuid::new_v4().to_string();
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        if let Some(parent) = lock_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match owner_only_new_file(&lock_path) {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, token.as_bytes())?;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let age = std::fs::metadata(&lock_path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|modified| modified.elapsed().ok())
                    .unwrap_or_default();
                if age > LOCK_STALE {
                    let _ = std::fs::remove_file(&lock_path);
                    continue;
                }
                if std::time::Instant::now() > deadline {
                    bail!(
                        "Another Paid CLI command is saving its settings. If none is, delete {}.",
                        lock_path.display()
                    );
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }

    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let heartbeat_path = lock_path.clone();
    let heartbeat = std::thread::spawn(move || {
        while stopped.recv_timeout(LOCK_HEARTBEAT)
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            if let Ok(file) = std::fs::File::options().write(true).open(&heartbeat_path) {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
        }
    });
    let result = run();
    let _ = stop.send(());
    let _ = heartbeat.join();
    if std::fs::read_to_string(&lock_path).is_ok_and(|holder| holder == token) {
        let _ = std::fs::remove_file(&lock_path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: Value) -> Environment {
        value.as_object().unwrap().clone()
    }

    fn login(issuer: &str, token: &str) -> Value {
        json!({ "issuer": issuer, "access_token": token })
    }

    const US: &str = "https://api.agentpaid.io";
    const EU: &str = "https://api.eu.agentpaid.io";

    #[test]
    fn urls_follow_flag_region_profile_then_default() {
        let us = crate::region::find("us");
        let eu = crate::region::find("eu");
        let saved =
            object(json!({ "endpoint": "http://saved/api/v2", "datedEndpoint": "http://saved" }));
        let legacy = |flag, env: Option<&Environment>, regions: &Regions| {
            selected_legacy_base_url(flag, Some("http://default/api/v2"), env, regions)
        };
        let base = |env: Option<&Environment>, regions: &Regions| {
            resolve_base_url(None, Some("http://default"), env, regions)
        };
        let none = Regions::default();
        let profile_eu = Regions {
            requested: None,
            profile: eu.clone(),
        };
        let asked_eu = Regions {
            requested: eu.clone(),
            profile: us.clone(),
        };

        assert_eq!(
            legacy(Some("http://flag/api/v2"), Some(&saved), &asked_eu),
            "http://flag/api/v2"
        );
        assert_eq!(
            legacy(None, Some(&saved), &asked_eu),
            "https://api.eu.agentpaid.io/api/v2"
        );
        assert_eq!(
            legacy(None, Some(&saved), &profile_eu),
            "http://saved/api/v2"
        );
        assert_eq!(
            legacy(None, None, &profile_eu),
            "https://api.eu.agentpaid.io/api/v2"
        );
        assert_eq!(legacy(None, None, &none), "http://default/api/v2");
        assert_eq!(base(None, &profile_eu), "https://api.eu.paid.ai");
        assert_eq!(base(Some(&saved), &profile_eu), "http://saved");
        assert_eq!(base(None, &none), "http://default");
    }

    #[test]
    fn an_old_profile_is_one_sign_in_keyed_by_its_issuer() {
        let us = object(json!({ "login": login(US, "a") }));
        assert_eq!(sign_ins(Some(&us))[0].0, "us");
        let local = object(json!({ "login": login("http://localhost:20001", "a") }));
        assert_eq!(sign_ins(Some(&local))[0].0, "http://localhost:20001");
        assert!(sign_ins(Some(&object(json!({ "login": false })))).is_empty());
        let key_only = object(json!({ "api_key": "k", "region": "eu" }));
        assert_eq!(profile_region_key(Some(&key_only)).as_deref(), Some("eu"));
        let key_and_us = object(json!({ "api_key": "k", "region": "eu", "login": login(US, "a") }));
        assert_eq!(profile_region_key(Some(&key_and_us)).as_deref(), Some("eu"));
        let old_key_and_eu = object(json!({ "api_key": "k", "login": login(EU, "a") }));
        assert_eq!(profile_region_key(Some(&old_key_and_eu)), None);
    }

    #[test]
    fn a_region_sign_in_forgets_the_old_servers_urls() {
        let eu = crate::region::find("eu");
        let saved = json!({ "endpoint": "http://localhost:20001/api/v2", "datedEndpoint": "http://localhost:20001" });
        let urls = |legacy, base| ProfileUrls {
            legacy_base_url: legacy,
            base_url: base,
            env: None,
            env_type: None,
            region: eu.as_ref(),
        };

        let mut env = object(saved.clone());
        forget_region_urls(&mut env, &urls(None, None));
        assert!(env.get("endpoint").is_none());
        assert!(env.get("datedEndpoint").is_none());

        let mut env = object(saved.clone());
        forget_region_urls(&mut env, &urls(None, Some("http://given")));
        assert!(env.get("endpoint").is_none());
        assert_eq!(env["datedEndpoint"], "http://localhost:20001");

        let mut env = object(saved);
        forget_region_urls(
            &mut env,
            &ProfileUrls {
                region: None,
                ..urls(None, None)
            },
        );
        assert_eq!(env["endpoint"], "http://localhost:20001/api/v2");
    }

    #[test]
    fn signing_in_to_another_region_keeps_the_first() {
        let mut env = object(json!({ "api_key": "k", "login": login(US, "us1") }));
        use_sign_in(&mut env, "eu", object(login(EU, "eu1")));
        assert_eq!(env["login"]["access_token"], "eu1");
        assert_eq!(env["logins"]["us"]["access_token"], "us1");
        let keys: Vec<String> = sign_ins(Some(&env)).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["eu", "us"]);

        put_sign_in(&mut env, "us", object(login(US, "us2")));
        put_sign_in(&mut env, "eu", object(login(EU, "eu2")));
        assert_eq!(env["login"]["access_token"], "eu2");
        assert_eq!(env["logins"]["us"]["access_token"], "us2");

        use_sign_in(&mut env, "us", object(login(US, "us2")));
        assert_eq!(env["login"]["access_token"], "us2");
        assert_eq!(env["logins"]["eu"]["access_token"], "eu2");
        assert_eq!(env["logins"].as_object().unwrap().len(), 1);
        assert_eq!(env["api_key"], "k");
    }

    #[test]
    fn one_region_keeps_the_old_layout() {
        let mut env = object(json!({ "name": "sandbox", "login": login(US, "a") }));
        use_sign_in(&mut env, "us", object(login(US, "b")));
        assert_eq!(
            Value::Object(env),
            json!({ "name": "sandbox", "login": login(US, "b") })
        );
    }
}
