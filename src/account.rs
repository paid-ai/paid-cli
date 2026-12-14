use anyhow::{Result, bail};
use serde_json::Value;

use crate::config::{self, Config, Globals, ProfileUrls};
use crate::oauth::{self, Account, LoginIo, Organization};
use crate::ops::OperationManifest;
use crate::prompt;
use crate::ui::{Rail, Spinner, Stream, Theme, color_enabled, with_spinner};

#[derive(Debug)]
pub struct QuietFailure;

impl std::fmt::Display for QuietFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("")
    }
}

impl std::error::Error for QuietFailure {}

fn theme() -> Theme {
    Theme::new(color_enabled(Stream::Stdout))
}

pub fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if key.encode_utf16().count() <= 12 {
        return "…".to_string();
    }
    let prefix = key_prefix(key).unwrap_or_else(|| chars[..4].iter().collect());
    format!(
        "{prefix}…{}",
        chars[chars.len() - 4..].iter().collect::<String>()
    )
}

fn key_prefix(key: &str) -> Option<String> {
    let mut parts = key.splitn(3, '_');
    let first = parts.next()?;
    let second = parts.next()?;
    parts.next()?;
    let letters = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic());
    (letters(first) && letters(second)).then(|| format!("{first}_{second}_"))
}

fn is_sandbox(organization: &Organization) -> bool {
    organization.mode.as_deref() == Some("test")
}

fn mode_label(organization: &Organization) -> Option<&'static str> {
    match organization.mode.as_deref() {
        Some("test") => Some("sandbox"),
        Some("live") => Some("live"),
        _ => None,
    }
}

fn organization_label(organization: &Organization) -> String {
    if is_sandbox(organization) {
        format!("{} (sandbox)", organization.name)
    } else {
        organization.name.clone()
    }
}

fn format_organization_list(
    organizations: &[Organization],
    tags: &[String],
    active_id: Option<&str>,
    paint: &Theme,
) -> String {
    let tag_width = tags.iter().map(|t| t.chars().count()).max().unwrap_or(0);
    let name_width = organizations
        .iter()
        .map(|o| o.name.chars().count())
        .max()
        .unwrap_or(0);
    let role_width = organizations
        .iter()
        .map(|o| o.role.encode_utf16().count())
        .max()
        .unwrap_or(0);
    let show_mode = organizations.iter().any(|o| mode_label(o).is_some());
    organizations
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let region = tags
                .get(index)
                .map(|tag| format!("{}  ", paint.muted(&crate::ui::pad_end(tag, tag_width))))
                .unwrap_or_default();
            let active = Some(item.id.as_str()) == active_id;
            let marker = if active {
                paint.lime("●")
            } else {
                " ".to_string()
            };
            let name = crate::ui::pad_end(&item.name, name_width);
            let mode = if show_mode {
                let label = crate::ui::pad_end(mode_label(item).unwrap_or(""), "sandbox".len());
                let painted = if is_sandbox(item) {
                    paint.amber(&label)
                } else {
                    paint.muted(&label)
                };
                format!("{painted}  ")
            } else {
                String::new()
            };
            format!(
                "{marker} {region}{}  {}  {mode}{}",
                if active { paint.bold(&name) } else { name },
                paint.muted(&crate::ui::pad_end(&item.role.to_lowercase(), role_width)),
                paint.muted(&item.id)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_organizations(organizations: &[Organization]) -> String {
    organizations
        .iter()
        .map(|o| {
            format!(
                "  {}  {}  ({})",
                organization_label(o),
                o.id,
                o.role.to_lowercase()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sandbox_hint(same_name: &[&Organization]) -> String {
    let sandboxes: Vec<&&Organization> = same_name.iter().filter(|o| is_sandbox(o)).collect();
    match sandboxes.as_slice() {
        [sandbox] => format!(", or \"{}\" for the sandbox", organization_label(sandbox)),
        _ => String::new(),
    }
}

fn match_organization<'a>(
    organizations: &'a [Organization],
    query: &str,
) -> Result<&'a Organization> {
    let wanted = query.trim();
    if let Some(found) = organizations.iter().find(|o| o.id == wanted) {
        return Ok(found);
    }
    let by_label: Vec<&Organization> = organizations
        .iter()
        .filter(|o| is_sandbox(o) && organization_label(o).to_lowercase() == wanted.to_lowercase())
        .collect();
    if by_label.len() == 1 {
        return Ok(by_label[0]);
    }
    let by_name: Vec<&Organization> = organizations
        .iter()
        .filter(|o| o.name.to_lowercase() == wanted.to_lowercase())
        .collect();
    if by_name.len() == 1 {
        return Ok(by_name[0]);
    }
    let list = format_organizations(organizations);
    if by_name.len() > 1 {
        bail!(
            "Several organizations are named \"{wanted}\". Use the id{}:\n{list}",
            sandbox_hint(&by_name)
        );
    }
    bail!("You aren't in an organization \"{wanted}\". Yours:\n{list}")
}

fn default_organization<'a>(
    organizations: &'a [Organization],
    requested: Option<&str>,
    previous_id: Option<&str>,
) -> Result<Option<&'a Organization>> {
    if let Some(requested) = requested.filter(|r| !r.is_empty()) {
        return match_organization(organizations, requested).map(Some);
    }
    if organizations.len() == 1 {
        return Ok(organizations.first());
    }
    Ok(organizations
        .iter()
        .find(|o| Some(o.id.as_str()) == previous_id))
}

fn pick_organization<'a>(
    organizations: &'a [Organization],
    tags: &[String],
    current_id: Option<&str>,
) -> Result<Option<&'a Organization>> {
    if organizations.is_empty() {
        println!("{}", theme().muted("You aren't in any organization yet."));
        return Ok(None);
    }
    if !prompt::is_interactive() {
        bail!("Name the organization: paid switch <name|id>. paid login list shows them.");
    }
    let ordered: Vec<&Organization> = organizations
        .iter()
        .filter(|o| Some(o.id.as_str()) == current_id)
        .chain(
            organizations
                .iter()
                .filter(|o| Some(o.id.as_str()) != current_id),
        )
        .collect();
    let tag_of = |o: &Organization| {
        organizations
            .iter()
            .position(|item| std::ptr::eq(item, o))
            .and_then(|i| tags.get(i))
            .map(|tag| format!("{tag}  "))
            .unwrap_or_default()
    };
    let labels: Vec<String> = ordered
        .iter()
        .map(|o| {
            format!(
                "{}{}{}",
                tag_of(o),
                organization_label(o),
                if Some(o.id.as_str()) == current_id {
                    "  (current)"
                } else {
                    ""
                }
            )
        })
        .collect();
    let chosen = prompt::select_option("Choose an organization", &labels)?;
    Ok(labels.iter().position(|l| *l == chosen).map(|i| ordered[i]))
}

fn load_account(login: &oauth::Login) -> Result<Account> {
    with_spinner("Loading your organizations", || oauth::fetch_account(login))
}

fn region_tag(key: &str) -> String {
    crate::region::find(key)
        .map(|region| region.label)
        .unwrap_or_else(|| oauth::host_of(key).to_string())
}

struct Organizations {
    resolved: config::ResolvedLogin,
    organizations: Vec<Organization>,
    keys: Vec<String>,
    tags: Vec<String>,
}

impl Organizations {
    fn key_of(&self, organization: &Organization) -> &str {
        self.organizations
            .iter()
            .position(|item| std::ptr::eq(item, organization))
            .map_or(self.resolved.key.as_str(), |i| self.keys[i].as_str())
    }
}

fn region_account(env_name: &str, key: &str) -> Result<Account> {
    config::fresh_login(env_name, key).and_then(|login| oauth::fetch_account(&login))
}

fn load_organizations(globals: &Globals) -> Result<Organizations> {
    let resolved = config::select_login(globals)?;
    let requested = crate::region::requested(globals.region.as_deref())?;
    let keys: Vec<String> = if requested.is_some() {
        vec![resolved.key.clone()]
    } else {
        let config = Config::load()?;
        config::sign_ins(config.environment(&resolved.env_name))
            .into_iter()
            .map(|(key, _)| key)
            .collect()
    };
    if keys.len() <= 1 {
        let account = with_spinner("Loading your organizations", || {
            region_account(&resolved.env_name, &resolved.key)
        })?;
        let keys = vec![resolved.key.clone(); account.organizations.len()];
        return Ok(Organizations {
            resolved,
            organizations: account.organizations,
            keys,
            tags: Vec::new(),
        });
    }
    let results: Vec<Result<Account>> = with_spinner("Loading your organizations", || {
        keys.iter()
            .map(|key| {
                let (env_name, key) = (resolved.env_name.clone(), key.clone());
                std::thread::spawn(move || region_account(&env_name, &key))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("it stopped unexpectedly")))
            })
            .collect()
    });
    let paint = theme();
    let (mut organizations, mut org_keys, mut tags) = (Vec::new(), Vec::new(), Vec::new());
    let mut first_error = None;
    let mut loaded = 0;
    for (key, result) in keys.iter().zip(results) {
        match result {
            Ok(account) => {
                loaded += 1;
                for organization in account.organizations {
                    org_keys.push(key.clone());
                    tags.push(region_tag(key));
                    organizations.push(organization);
                }
            }
            Err(error) => {
                println!(
                    "{}",
                    paint.muted(&format!(
                        "Couldn't load your {} organizations: {error}",
                        region_tag(key)
                    ))
                );
                first_error.get_or_insert(error);
            }
        }
    }
    if loaded == 0
        && let Some(error) = first_error
    {
        return Err(error);
    }
    Ok(Organizations {
        resolved,
        organizations,
        keys: org_keys,
        tags,
    })
}

pub fn login_list(globals: &Globals) -> Result<()> {
    let paint = theme();
    let loaded = load_organizations(globals)?;
    let resolved = &loaded.resolved;
    if loaded.organizations.is_empty() {
        println!("{}", paint.muted("You aren't in any organization yet."));
        return Ok(());
    }
    println!(
        "{}",
        format_organization_list(
            &loaded.organizations,
            &loaded.tags,
            resolved.organization_id.as_deref(),
            &paint
        )
    );
    if resolved.organization_id.is_none() && loaded.organizations.len() > 1 {
        println!(
            "{}",
            paint.muted(&format!(
                "\nPick one with {}, or pass --org <id>.",
                paint.lime("paid switch")
            ))
        );
    }
    Ok(())
}

pub fn switch(globals: &Globals, query: Option<&str>) -> Result<()> {
    let paint = theme();
    let loaded = load_organizations(globals)?;
    let organization = match query.filter(|q| !q.is_empty()) {
        Some(query) => Some(match_organization(&loaded.organizations, query)?),
        None => pick_organization(
            &loaded.organizations,
            &loaded.tags,
            loaded.resolved.organization_id.as_deref(),
        )?,
    };
    let Some(organization) = organization else {
        return Ok(());
    };
    let key = loaded.key_of(organization);
    config::set_login_organization(
        &loaded.resolved.env_name,
        key,
        &organization.id,
        &organization.name,
    )?;
    let region = if loaded.tags.is_empty() {
        String::new()
    } else {
        format!(" in {}", region_tag(key))
    };
    println!(
        "{} Switched to {}{region}  {}",
        paint.green("✓"),
        paint.bold(&organization_label(organization)),
        paint.muted(&organization.id)
    );
    Ok(())
}

pub fn logout(globals: &Globals) -> Result<()> {
    let paint = theme();
    let config = Config::load()?;
    let env_name = config.selected_environment_name(globals.env.as_deref());
    let requested = crate::region::requested(globals.region.as_deref())?;
    let removed = match &env_name {
        Some(name) => config::clear_login(name, requested.as_ref().map(|r| r.key.as_str()))?,
        None => Vec::new(),
    };
    if removed.is_empty() {
        let region = requested
            .map(|r| format!(" to Paid {}", r.label))
            .unwrap_or_default();
        println!("{}", paint.muted(&format!("Not signed in{region}.")));
        return Ok(());
    }
    let several = removed.len() > 1;
    let mut revoked = true;
    for (key, login) in &removed {
        revoked &= oauth::revoke_login(login).unwrap_or(false);
        let email = login
            .get("email")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty());
        let region = if several || requested.is_some() {
            format!(" of {}", region_tag(key))
        } else {
            String::new()
        };
        println!(
            "{} Signed out{}{region}",
            paint.green("✓"),
            email
                .map(|e| format!(" {}", paint.bold(e)))
                .unwrap_or_default()
        );
    }
    if !revoked {
        println!(
            "{}",
            paint.muted("  Couldn't reach Paid to end the sign-in there; it expires on its own.")
        );
    }
    Ok(())
}

pub fn whoami(globals: &Globals, manifest: &OperationManifest) -> Result<()> {
    let paint = theme();
    let config = Config::load()?;
    let env_name = config.selected_environment_name(globals.env.as_deref());
    let environment = env_name
        .as_deref()
        .and_then(|name| config.environment(name));
    let regions = config::regions(globals, environment)?;
    let legacy_base_url = config::selected_legacy_base_url(
        globals.legacy_base_url.as_deref(),
        Some(&manifest.legacy.default_base_url),
        environment,
        &regions,
    );
    let api_key = [
        globals.api_key.clone(),
        std::env::var("PAID_API_KEY").ok(),
        config::string_field(environment, "api_key").map(str::to_string),
    ]
    .into_iter()
    .flatten()
    .map(|v| v.trim().to_string())
    .find(|v| !v.is_empty());
    let signed_in = config::sign_ins(environment);
    let login = signed_in.first().map(|(_, login)| login);
    let row = |label: &str, value: &str| {
        format!("{}{value}", paint.muted(&crate::ui::pad_end(label, 14)))
    };
    let mut lines = Vec::new();

    if let Some(api_key) = api_key {
        lines.push(row(
            "Credential",
            &format!(
                "API key {}  {}",
                mask_key(&api_key),
                paint.muted("(one organization)")
            ),
        ));
        if let Some(login) = login {
            let email = login
                .get("email")
                .and_then(Value::as_str)
                .unwrap_or("a user");
            lines.push(row(
                "",
                &paint.muted(&format!(
                    "Also signed in as {email}; the API key is used first."
                )),
            ));
        }
    } else if login.is_some() {
        let resolved = config::resolve_login(globals)?;
        let account = with_spinner("Checking your sign-in", || {
            oauth::fetch_account(&resolved.login)
        })?;
        let active = account
            .organizations
            .iter()
            .find(|o| Some(o.id.as_str()) == resolved.organization_id.as_deref());
        lines.push(row(
            "Account",
            &paint.bold(account.email.as_deref().unwrap_or(&account.user_id)),
        ));
        lines.push(row(
            "Organization",
            &match active {
                Some(active) => format!(
                    "{}  {}",
                    active.name,
                    paint.muted(
                        &[
                            Some(active.role.to_lowercase().as_str()),
                            mode_label(active),
                            Some(active.id.as_str())
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · ")
                    )
                ),
                None => paint.amber("none chosen: paid switch"),
            },
        ));
    } else {
        println!("{} Not signed in", paint.red("✗"));
        println!(
            "{}",
            paint.muted("→ paid login, or paid login -i to use an API key")
        );
        return Err(QuietFailure.into());
    }
    let env_type = config::string_field(environment, "type").filter(|t| !t.is_empty());
    lines.push(row(
        "Profile",
        &format!(
            "{}{}",
            env_name
                .as_deref()
                .unwrap_or(config::DEFAULT_ENVIRONMENT_NAME),
            env_type
                .map(|t| paint.muted(&format!("  {t}")))
                .unwrap_or_default()
        ),
    ));
    if let Some(region) = regions.active() {
        lines.push(row("Region", &region.label));
    }
    let base_url = config::resolve_base_url(
        globals.base_url.as_deref(),
        Some(&manifest.v1.default_base_url),
        environment,
        &regions,
    );
    lines.push(row(
        "API",
        &paint.muted(&format!("{base_url}{}", manifest.v1.path_prefix)),
    ));
    lines.push(row("Legacy API", &paint.muted(&legacy_base_url)));
    println!("{}", lines.join("\n"));
    Ok(())
}

struct TerminalIo<'a> {
    paint: &'a Theme,
}

impl LoginIo for TerminalIo<'_> {
    fn open_browser(&self, url: &str) -> bool {
        prompt::open_browser_if_allowed(url)
    }

    fn show_authorize_url(&self, url: &str, opened: bool, pairing_code: &str) {
        let rail = Rail(self.paint);
        println!(
            "{}",
            rail.field(
                "Pairing code",
                &self.paint.lime(&self.paint.bold(pairing_code))
            )
        );
        println!(
            "{}",
            rail.line(
                &self
                    .paint
                    .muted("Allow it in the browser only if it shows this same code.")
            )
        );
        println!("{}", rail.line(""));
        println!(
            "{}",
            rail.line(if opened {
                "Opened your browser. If it didn't open, use this link:"
            } else {
                "Open this link to sign in:"
            })
        );
        println!("{}", rail.line(&self.paint.muted(url)));
        println!("{}", rail.line(""));
    }

    fn show_device_code(&self, user_code: &str, verification_uri: &str, opened: bool) {
        let rail = Rail(self.paint);
        let code = oauth::group_user_code(user_code);
        println!(
            "{}",
            rail.field("Your code", &self.paint.lime(&self.paint.bold(&code)))
        );
        println!("{}", rail.field("Approve at", verification_uri));
        let copied = prompt::is_interactive() && prompt::copy_to_clipboard(&code).is_ok();
        let notes: Vec<&str> = [
            if opened {
                "Opened in your browser with the code filled in."
            } else {
                ""
            },
            if copied {
                "Copied to your clipboard."
            } else {
                ""
            },
        ]
        .into_iter()
        .filter(|n| !n.is_empty())
        .collect();
        if !notes.is_empty() {
            println!("{}", rail.line(&self.paint.muted(&notes.join(" "))));
        }
        println!("{}", rail.line(""));
    }

    fn waiting(&self, label: &str) -> Spinner {
        Spinner::start_after(label, 0)
    }
}

fn login_region(
    globals: &Globals,
    environment: Option<&config::Environment>,
) -> Result<Option<crate::region::Region>> {
    if let Some(region) = crate::region::requested(globals.region.as_deref())? {
        return Ok(Some(region));
    }
    let regions = crate::region::all();
    let saved = config::string_field(environment, "endpoint")
        .filter(|url| !regions.iter().any(|r| r.legacy_base_url == *url));
    let custom = config::trimmed(globals.legacy_base_url.as_deref())
        .or_else(|| config::trimmed(std::env::var("PAID_LEGACY_BASE_URL").ok().as_deref()))
        .or_else(|| config::trimmed(saved));
    if custom.is_some() {
        return Ok(None);
    }
    if !prompt::is_interactive() {
        return Ok(regions.into_iter().next());
    }
    let labels: Vec<String> = regions
        .iter()
        .map(|r| format!("{}  {}", r.label, oauth::host_of(&r.dashboard_url)))
        .collect();
    let chosen = prompt::select_option("Which Paid region is your organization in?", &labels)?;
    Ok(labels
        .iter()
        .position(|label| *label == chosen)
        .and_then(|i| regions.into_iter().nth(i)))
}

pub fn login(globals: &Globals, manifest: &OperationManifest, force_device: bool) -> Result<()> {
    let paint = theme();
    let rail = Rail(&paint);
    let config = Config::load()?;
    let env_name = config
        .selected_environment_name(globals.env.as_deref())
        .unwrap_or_else(|| config::DEFAULT_ENVIRONMENT_NAME.to_string());
    let environment = config.environment(&env_name);
    let region = login_region(globals, environment)?;
    let legacy_base_url = config::selected_legacy_base_url(
        globals.legacy_base_url.as_deref(),
        Some(&manifest.legacy.default_base_url),
        environment,
        &config::Regions {
            requested: region.clone(),
            profile: None,
        },
    );
    let issuer = oauth::issuer_from_base_url(&legacy_base_url)?;
    let host = oauth::host_of(&issuer).to_string();
    let heading = match crate::region::region_for_issuer(&issuer) {
        Some(region) => format!("{env_name} · {} · {host}", region.label),
        None => format!("{env_name} · {host}"),
    };
    let (endpoints, cli_config) = with_spinner(&format!("Connecting to {host}"), || {
        let endpoints = oauth::discover(&issuer);
        let cli_config = oauth::fetch_cli_config(&issuer);
        endpoints.map(|endpoints| (endpoints, cli_config))
    })?;
    let resource = config::trimmed(std::env::var("PAID_OAUTH_RESOURCE").ok().as_deref())
        .or(cli_config.resource)
        .unwrap_or_else(|| oauth::default_resource(&issuer));
    let use_device = force_device || !prompt::can_open_browser();

    println!("{}", rail.step("Sign in to Paid", Some(&heading)));
    println!("{}", rail.line(""));
    let io = TerminalIo { paint: &paint };
    let tokens = if use_device {
        oauth::device_login(&issuer, &resource, &endpoints, &io)?
    } else {
        oauth::loopback_login(
            &issuer,
            &resource,
            &endpoints,
            &io,
            cli_config.signed_in_url.as_deref(),
        )?
    };
    let account = load_account(&tokens)?;

    let key = config::sign_in_key(&tokens);
    let earlier = config::sign_ins(environment);
    let previous_id = earlier
        .iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, login)| login.get("organization_id"))
        .and_then(Value::as_str);
    let others: Vec<String> = earlier
        .iter()
        .filter(|(k, _)| *k != key)
        .map(|(k, _)| region_tag(k))
        .collect();
    let mut organization =
        default_organization(&account.organizations, globals.org.as_deref(), previous_id)?;
    if organization.is_none() && account.organizations.len() > 1 && prompt::is_interactive() {
        organization = pick_organization(&account.organizations, &[], None)?;
    }

    let mut saved = tokens;
    if let Some(email) = &account.email {
        saved.insert("email".into(), Value::String(email.clone()));
    }
    if let Some(organization) = organization {
        saved.insert(
            "organization_id".into(),
            Value::String(organization.id.clone()),
        );
        saved.insert(
            "organization_name".into(),
            Value::String(organization.name.clone()),
        );
    }
    config::write_login_config(
        saved,
        &ProfileUrls {
            legacy_base_url: globals.legacy_base_url.as_deref(),
            base_url: globals.base_url.as_deref(),
            env: Some(&env_name),
            env_type: None,
            region: region.as_ref(),
        },
    )?;

    println!(
        "{}",
        rail.done(&format!(
            "Signed in as {}",
            account.email.as_deref().unwrap_or(&account.user_id)
        ))
    );
    if let Some(organization) = organization {
        println!(
            "{}",
            rail.field(
                "Organization",
                &format!(
                    "{}  {}",
                    organization_label(organization),
                    paint.muted(&organization.id)
                )
            )
        );
    }
    if account.organizations.len() > 1 {
        println!(
            "{}",
            rail.field(
                "",
                &paint.muted(&format!(
                    "{} organizations: paid login list, paid switch",
                    account.organizations.len()
                ))
            )
        );
    }
    if !others.is_empty() {
        println!(
            "{}",
            rail.field(
                "",
                &paint.muted(&format!(
                    "Still signed in to {} too: paid switch moves between them",
                    others.join(" and ")
                ))
            )
        );
    }
    println!("{}", rail.line(""));
    if account.organizations.is_empty() {
        println!(
            "{}",
            rail.end(
                &paint.amber("You aren't in any organization yet. Ask an admin to invite you.")
            )
        );
    } else if organization.is_none() {
        println!(
            "{}",
            rail.end(&format!(
                "Pick an organization: {}",
                paint.lime("paid switch")
            ))
        );
    } else {
        println!(
            "{}",
            rail.end(&format!(
                "See what you can do: {}",
                paint.lime("paid --help")
            ))
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_keys() {
        assert_eq!(mask_key("short"), "…");
        assert_eq!(mask_key("paid_sk_abcdefghijkl1234"), "paid_sk_…1234");
        assert_eq!(mask_key("abcdefghijklmnop"), "abcd…mnop");
    }
}
