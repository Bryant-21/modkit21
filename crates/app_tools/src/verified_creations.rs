//! Reads the public bethesda.net Creations listing and writes Reddit / Discord / Wiki post drafts.
//! Read-only GETs; never posts or logs in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use chrono::{DateTime, Datelike, Days, FixedOffset, NaiveDate, Utc};
use fancy_regex::Regex;
use mk_core::py_json::py_str;
use serde_json::{Map, Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::{Direction, TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, Ui};
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::{begin_form, combo_field, form_row_label, path_row, scaled};

use crate::common::{Batch, Outcome, run_pool, write_text_py};

/// The only network operation the tool needs: an HTTP GET returning the body.
pub trait Transport: Send + Sync {
    fn get(&self, url: &str, query: &[(&str, String)], headers: &[(&str, String)]) -> Result<Vec<u8>, String>;
}

pub struct HttpTransport(reqwest::blocking::Client);

impl Default for HttpTransport {
    fn default() -> Self {
        Self(reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(30)).build().expect("reqwest client"))
    }
}

impl Transport for HttpTransport {
    fn get(&self, url: &str, query: &[(&str, String)], headers: &[(&str, String)]) -> Result<Vec<u8>, String> {
        let mut request = self.0.get(url).query(query);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let response = request.send().and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
        response.bytes().map(|b| b.to_vec()).map_err(|e| e.to_string())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mod {
    pub mod_id: String,
    pub title: String,
    pub overview: Option<String>,
    pub description: Option<String>,
    pub product: String,
    pub product_title: Option<String>,
    pub hardware_platforms: Vec<String>,
    pub categories: Vec<String>,
    pub author_displayname: Option<String>,
    pub created_at: Option<String>,
    pub published_at: Option<String>,
    pub first_published_at: Option<String>,
    pub updated_at: Option<String>,
    pub release_notes: Vec<Value>,
    pub prices: Vec<Value>,
    pub preview_image_url: Option<String>,
    pub cover_image_url: Option<String>,
    pub cover_image: Map<String, Value>,
    pub screenshot_images: Vec<Value>,
    pub details_url: Option<String>,
}

fn truthy(v: Option<&Value>) -> bool {
    crate::nif_validator::report::truthy(v)
}

/// The value as text, `None` when falsy.
fn opt_text(item: &Map<String, Value>, key: &str) -> Option<String> {
    truthy(item.get(key)).then(|| py_str(&item[key]))
}

fn list(item: &Map<String, Value>, key: &str) -> Vec<Value> {
    item.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

// shortcut: a fixed named-entity table, not HTML5's full list; upgrade if drafts show raw `&name;`.
pub fn html_unescape(text: &str) -> String {
    const NAMED: [(&str, &str); 16] = [
        ("amp", "&"), ("lt", "<"), ("gt", ">"), ("quot", "\""), ("apos", "'"), ("nbsp", "\u{a0}"), ("rsquo", "\u{2019}"), ("lsquo", "\u{2018}"),
        ("rdquo", "\u{201d}"), ("ldquo", "\u{201c}"), ("mdash", "\u{2014}"), ("ndash", "\u{2013}"), ("hellip", "\u{2026}"), ("copy", "\u{a9}"),
        ("reg", "\u{ae}"), ("trade", "\u{2122}"),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest[1..].find(';').filter(|end| *end <= 10).and_then(|end| {
            let name = &rest[1..1 + end];
            let ch = if let Some(num) = name.strip_prefix('#') {
                let code = match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => num.parse().ok(),
                };
                code.and_then(char::from_u32).map(String::from)
            } else {
                NAMED.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
            };
            ch.map(|c| (c, end + 2))
        });
        match decoded {
            Some((c, len)) => {
                out.push_str(&c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn iso_from_epoch(value: Option<&Value>) -> Option<String> {
    let secs = match value? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64))?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    DateTime::<Utc>::from_timestamp(secs, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%S+00:00").to_string())
}

pub fn parse_iso(value: Option<&str>) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value.filter(|v| !v.is_empty())?).ok()
}

pub fn bethesda_image_url(bucket: &str, key: &str) -> Option<String> {
    if bucket.is_empty() || key.is_empty() {
        return None;
    }
    let payload = json!({"bucket": bucket, "key": key, "edits": {"resize": {}}, "outputFormat": "webp"});
    let raw = mk_core::py_json::dumps(&payload, &mk_core::py_json::COMPACT);
    Some(format!("https://ugcmods.bethesda.net/image/{}", base64::engine::general_purpose::STANDARD.encode(raw)))
}

fn s3_url(image: &Map<String, Value>) -> Option<String> {
    let bucket = image.get("s3bucket").and_then(Value::as_str)?;
    let key = image.get("s3key").and_then(Value::as_str)?;
    bethesda_image_url(bucket, key)
}

fn extract_image_url(image: Option<&Value>) -> Option<String> {
    let image = image.and_then(Value::as_object).filter(|o| !o.is_empty())?;
    ["url", "uri", "path", "link"]
        .iter()
        .find_map(|k| image.get(*k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_owned))
        .or_else(|| s3_url(image))
        .or_else(|| image.values().filter_map(Value::as_str).find(|v| v.starts_with("http")).map(str::to_owned))
}

pub fn parse_mod(item: &Map<String, Value>) -> Mod {
    let mod_id = opt_text(item, "content_id").unwrap_or_default();
    let product = opt_text(item, "product").unwrap_or_default();
    let details_url = (!mod_id.is_empty() && !product.is_empty()).then(|| format!("https://creations.bethesda.net/en/{}/details/{mod_id}", product.to_lowercase()));
    let mut description = opt_text(item, "description");
    let mut overview = opt_text(item, "overview");
    if description.is_none() && overview.is_some() {
        description = overview.clone();
    }
    if overview.is_none() && description.is_some() {
        overview = description.clone();
    }
    let strings = |key: &str| list(item, key).iter().map(py_str).collect();
    let prices = list(item, "catalog_info")
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|c| c.get("prices").and_then(Value::as_array).cloned().unwrap_or_default())
        .filter(Value::is_object)
        .collect();
    Mod {
        title: html_unescape(&opt_text(item, "title").unwrap_or_default()),
        overview: overview.map(|t| html_unescape(&t)),
        description: description.map(|t| html_unescape(&t)),
        product_title: opt_text(item, "product_title").map(|t| html_unescape(&t)),
        hardware_platforms: strings("hardware_platforms"),
        categories: strings("categories"),
        author_displayname: opt_text(item, "author_displayname").map(|t| html_unescape(&t)),
        created_at: iso_from_epoch(item.get("ctime").filter(|v| !v.is_null())),
        published_at: iso_from_epoch(item.get("ptime").filter(|v| !v.is_null())),
        first_published_at: iso_from_epoch(item.get("first_ptime").filter(|v| !v.is_null())),
        updated_at: iso_from_epoch(item.get("utime").filter(|v| !v.is_null())),
        release_notes: list(item, "release_notes"),
        prices,
        preview_image_url: extract_image_url(item.get("preview_image")),
        cover_image_url: extract_image_url(item.get("cover_image")),
        cover_image: item.get("cover_image").and_then(Value::as_object).cloned().unwrap_or_default(),
        screenshot_images: list(item, "screenshot_images"),
        details_url,
        mod_id,
        product,
    }
}

pub const CORE_URL: &str = "https://cdn.bethesda.net/data/core";
pub const CONTENT_URL: &str = "https://api.bethesda.net/ugcmods/v2/content";

/// Reads the public Creations listing; the bnet key is the public one from the core payload.
pub struct BethesdaClient<'a> {
    transport: &'a dyn Transport,
    bnet_key: Mutex<Option<String>>,
}

impl<'a> BethesdaClient<'a> {
    pub fn new(transport: &'a dyn Transport) -> Self {
        Self { transport, bnet_key: Mutex::new(None) }
    }

    fn get_json(&self, url: &str, query: &[(&str, String)], headers: &[(&str, String)]) -> Result<Value, String> {
        let body = self.transport.get(url, query, headers)?;
        serde_json::from_slice(&body).map_err(|e| e.to_string())
    }

    pub fn bnet_key(&self) -> Result<String, String> {
        if let Some(key) = self.bnet_key.lock().unwrap().clone() {
            return Ok(key);
        }
        let payload = self.get_json(CORE_URL, &[], &[])?;
        let key = payload["ugc"]["bnetKey"].as_str().filter(|k| !k.is_empty()).ok_or("Unable to resolve ugc.bnetKey from core payload")?.to_owned();
        *self.bnet_key.lock().unwrap() = Some(key.clone());
        Ok(key)
    }

    pub fn fetch_mods(&self, product: &str, page: usize, size: usize) -> Result<Vec<Mod>, String> {
        // `sort` is required but ignored: the listing is always newest-created first.
        // `marketplace` narrows it to the paid Creations catalog (BGS Creations included).
        let query = [
            ("product", product.to_owned()),
            ("sort", "-ctime".into()),
            ("marketplace", "true".into()),
            ("time_period", "all_time".into()),
            ("size", size.to_string()),
            ("page", page.to_string()),
            ("counts_platform", "ALL".into()),
        ];
        let headers = [("accept", "application/json".to_owned()), ("x-bnet-product", product.to_owned()), ("x-bnet-key", self.bnet_key()?)];
        let payload = self.get_json(CONTENT_URL, &query, &headers)?;
        let items = payload["platform"]["response"]["data"].as_array().cloned().unwrap_or_default();
        Ok(items
            .iter()
            .filter_map(Value::as_object)
            .map(|item| parse_mod(item.get("data").and_then(Value::as_object).unwrap_or(item)))
            .collect())
    }
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

fn sub(text: &str, pattern: &str, replacement: &str) -> String {
    re(pattern).replace_all(text, replacement).into_owned()
}

fn platform_emoji(p: &str) -> Option<&'static str> {
    Some(match p {
        "XBOXONE" | "XBOXSERIESX" => ":xbox:",
        "PLAYSTATION4" | "PLAYSTATION5" => ":playstation:",
        "WINDOWS" => ":pc:",
        "ALL" => ":globe_with_meridians:",
        _ => return None,
    })
}

fn platform_wiki_label(p: &str) -> &str {
    match p {
        "WINDOWS" => "PC",
        "XBOXONE" | "XBOXSERIESX" => "Xbox",
        "PLAYSTATION4" | "PLAYSTATION5" => "PlayStation",
        other => other,
    }
}

fn product_wiki(product: &str, fallback: &str, footer: bool) -> String {
    match (product, footer) {
        ("FALLOUT4", false) => "Fallout 4",
        ("FALLOUT4", true) => "FO4",
        ("STARFIELD", _) => "Starfield",
        ("SKYRIM", _) => "Skyrim",
        _ => fallback,
    }
    .to_owned()
}

fn unique<'a>(items: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    items.for_each(|i| {
        if !out.contains(&i) {
            out.push(i);
        }
    });
    out
}

fn platform_emojis(platforms: &[String]) -> String {
    unique(platforms.iter().filter_map(|p| platform_emoji(p))).into_iter().take(10).collect::<Vec<_>>().join(" ")
}

fn join_list(items: &[String]) -> String {
    if items.is_empty() { "N/A".into() } else { items.join(", ") }
}

fn strip_markdown(text: &str) -> String {
    let cleaned = text.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned();
    let cleaned = sub(&cleaned, r"(?s)```.*?```", "");
    let cleaned = sub(&cleaned, r"`([^`]*)`", "${1}");
    let cleaned = sub(&cleaned, r"!\[([^\]]*)\]\([^)]+\)", "${1}");
    sub(&cleaned, r"\[([^\]]+)\]\([^)]+\)", "${1}")
}

fn summary_text(m: &Mod) -> String {
    if let Some(overview) = &m.overview {
        return strip_markdown(overview.trim());
    }
    match &m.description {
        Some(d) => strip_markdown(d.trim().lines().next().unwrap_or("")),
        None => "No summary provided.".into(),
    }
}

fn clean_description(text: Option<&str>) -> String {
    let cleaned = text.map(strip_markdown).unwrap_or_default();
    if cleaned.is_empty() { "N/A".into() } else { sub(&cleaned, r"([\\`*_{}\[\]()#+\-.!|>])", r"\${1}") }
}

fn markdown_description(text: Option<&str>) -> String {
    text.map_or("N/A".into(), |t| t.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned())
}

fn wiki_description(text: Option<&str>) -> String {
    let Some(text) = text else { return "N/A".into() };
    let mut r = text.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned();
    for (pattern, replacement) in [
        (r"(?m)^######\s*(.+)$", "====== ${1} ======"),
        (r"(?m)^#####\s*(.+)$", "===== ${1} ====="),
        (r"(?m)^####\s*(.+)$", "==== ${1} ===="),
        (r"(?m)^###\s*(.+)$", "=== ${1} ==="),
        (r"(?m)^##\s*(.+)$", "== ${1} =="),
        (r"(?m)^#\s*(.+)$", "= ${1} ="),
        (r"(?m)^[\-\*]\s+", "* "),
        (r"\*\*(.+?)\*\*", "'''${1}'''"),
        (r"__(.+?)__", "'''${1}'''"),
        (r"(?<!['\w])\*([^*\n]+)\*(?!['\w])", "''${1}''"),
        (r"(?<!['\w])_([^_\n]+)_(?!['\w])", "''${1}''"),
        (r"\[([^\]]+)\]\(([^)]+)\)", "[${2} ${1}]"),
        (r"!\[([^\]]*)\]\(([^)]+)\)", "[[File:${2}|${1}]]"),
        (r"`([^`]+)`", "<code>${1}</code>"),
        (r"(?s)```\w*\n?(.*?)```", "<pre>${1}</pre>"),
        (r"(?m)^\d+\.\s+", "# "),
        (r"(?m)^[\-\*]{3,}\s*$", "----"),
    ] {
        r = sub(&r, pattern, replacement);
    }
    r
}

fn amounts(m: &Mod) -> impl Iterator<Item = String> + '_ {
    m.prices.iter().filter_map(|p| p.get("amount").filter(|a| !a.is_null()).map(py_str))
}

fn latest_version(m: &Mod) -> String {
    let utime = |n: &Map<String, Value>| n.get("utime").and_then(Value::as_f64).unwrap_or(0.0);
    let mut latest: Option<&Map<String, Value>> = None;
    for note in m.release_notes.iter().filter_map(|e| e.get("release_notes")?.as_array()).flatten().filter_map(Value::as_object) {
        if note.get("published").is_some_and(|p| !truthy(Some(p))) {
            continue;
        }
        if latest.is_none_or(|l| utime(note) > utime(l)) {
            latest = Some(note);
        }
    }
    latest.filter(|l| truthy(l.get("version_name"))).map_or("N/A".into(), |l| py_str(&l["version_name"]))
}

fn is_banner(image: &Map<String, Value>) -> bool {
    let field = |k: &str| image.get(k).filter(|v| truthy(Some(v))).map(py_str).unwrap_or_default().to_lowercase();
    !image.is_empty() && (field("classification").contains("banner") || field("filename").contains("banner") || field("s3key").contains("/banner"))
}

pub fn image_urls(m: &Mod) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let cover = if is_banner(&m.cover_image) { None } else { m.cover_image_url.clone() };
    urls.extend(cover);
    for image in m.screenshot_images.iter().filter_map(Value::as_object).filter(|i| !is_banner(i)) {
        let url = ["url", "uri", "path", "link"].iter().find_map(|k| image.get(*k).filter(|v| truthy(Some(v))).map(py_str)).or_else(|| s3_url(image));
        if let Some(url) = url.filter(|u| !urls.contains(u)) {
            urls.push(url);
        }
    }
    urls
}

pub fn build_post_title(m: &Mod, post_type: &str, include_emojis: bool) -> String {
    if post_type == "update" {
        let hint = m.updated_at.as_deref().map_or("Update".into(), |u| u[..10.min(u.len())].to_owned());
        let label = m.product_title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| if m.product.is_empty() { "MOD".into() } else { m.product.clone() });
        return format!("[{label}] Update: {} ({hint})", m.title);
    }
    let creator = m.author_displayname.as_deref().unwrap_or("Unknown Creator");
    let emojis = if include_emojis { platform_emojis(&m.hardware_platforms) } else { String::new() };
    let suffix = if emojis.is_empty() { String::new() } else { format!(" {emojis}") };
    format!("{creator} presents: {}{suffix}", m.title)
}

/// Fills plain `{name}` fields, defaulting to `N/A`; `{{`/`}}` escape braces.
fn format_map(template: &str, data: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let name: String = chars.by_ref().take_while(|c| *c != '}').collect();
                out.push_str(data.get(name.as_str()).map_or("N/A", String::as_str));
            }
            other => out.push(other),
        }
    }
    out
}

pub const KINDS: [&str; 3] = ["reddit", "discord", "wiki"];

pub fn template(kind: &str) -> &'static str {
    match kind {
        "reddit" => include_str!("../templates/verified_creations/post.md"),
        "discord" => include_str!("../templates/verified_creations/discord_post.md"),
        _ => include_str!("../templates/verified_creations/wiki_post.txt"),
    }
}

pub fn render_post_body(m: &Mod, post_type: &str, template: &str) -> String {
    let na = |v: &Option<String>| v.clone().unwrap_or_else(|| "N/A".into());
    let author = m.author_displayname.clone().unwrap_or_else(|| "Unknown".into());
    let author_url = if !m.product.is_empty() && author != "Unknown" {
        format!("https://creations.bethesda.net/en/{}/all?author_displayname={author}", m.product.to_lowercase())
    } else {
        "N/A".into()
    };
    let product_title = m.product_title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| m.product.clone());
    let first_amount = amounts(m).next();
    let urls = image_urls(m);
    let banner = if is_banner(&m.cover_image) { s3_url(&m.cover_image).unwrap_or_else(|| "N/A".into()) } else { "N/A".into() };
    // Only the `Mod` fields the templates can reference as plain text; others fall back to N/A.
    let data: HashMap<&str, String> = HashMap::from([
        ("mod_id", m.mod_id.clone()),
        ("title", m.title.clone()),
        ("overview", na(&m.overview)),
        ("product", m.product.clone()),
        ("author_displayname", na(&m.author_displayname)),
        ("created_at", na(&m.created_at)),
        ("published_at", na(&m.published_at)),
        ("first_published_at", na(&m.first_published_at)),
        ("updated_at", na(&m.updated_at)),
        ("preview_image_url", na(&m.preview_image_url)),
        ("cover_image_url", na(&m.cover_image_url)),
        ("details_url", na(&m.details_url)),
        ("post_type", post_type.to_owned()),
        ("title_plain", build_post_title(m, post_type, false)),
        ("summary", summary_text(m)),
        ("description", clean_description(m.description.as_deref())),
        ("description_markdown", markdown_description(m.description.as_deref())),
        ("description_wiki", wiki_description(m.description.as_deref())),
        ("author", author),
        ("author_url", author_url),
        ("product_wiki", product_wiki(&m.product, &product_title, false)),
        ("product_wiki_footer", product_wiki(&m.product, &product_title, true)),
        ("product_title", product_title),
        ("platforms", join_list(&m.hardware_platforms)),
        ("platform_full_names", platform_full_names(&m.hardware_platforms)),
        (
            "platform_wiki",
            if m.hardware_platforms.is_empty() { "N/A".into() } else { unique(m.hardware_platforms.iter().map(|p| platform_wiki_label(p))).join(", ") },
        ),
        ("platform_emojis", platform_emojis(&m.hardware_platforms)),
        ("categories", join_list(&m.categories)),
        ("prices", first_amount.as_ref().map_or("N/A".into(), |a| format!(":credits: {a}"))),
        ("prices_plain", first_amount.as_ref().map_or("N/A".into(), |a| format!("{a} Credits"))),
        ("price_credits", first_amount.as_ref().map_or("N/A".into(), |a| format!("{{{{credits|{a}}}}}"))),
        ("release_date", m.first_published_at.as_deref().map_or("N/A".into(), |d| d[..10.min(d.len())].to_owned())),
        ("size", "N/A".into()),
        ("version", latest_version(m)),
        ("xbox_link", "Link".into()),
        ("cover_image_filename", m.cover_image.get("filename").and_then(Value::as_str).filter(|f| !f.is_empty()).unwrap_or("N/A").to_owned()),
        ("banner_image_url", banner),
        ("image_urls", if urls.is_empty() { "N/A".into() } else { urls.iter().map(|u| format!("- {u}")).collect::<Vec<_>>().join("\n") }),
        ("ptime", na(&m.published_at)),
        ("first_ptime", na(&m.first_published_at)),
        ("ctime", na(&m.created_at)),
        ("utime", na(&m.updated_at)),
    ]);
    format_map(&template.replace("\r\n", "\n"), &data)
}

fn platform_full_names(platforms: &[String]) -> String {
    if platforms.is_empty() {
        return "N/A".into();
    }
    platforms
        .iter()
        .map(|p| match p.as_str() {
            "XBOXONE" => "Xbox One",
            "XBOXSERIESX" => "Xbox Series X|S",
            "PLAYSTATION4" => "PlayStation 4",
            "PLAYSTATION5" => "PlayStation 5",
            "WINDOWS" => "Windows",
            "ALL" => "All Platforms",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(", ")
}

const PAGE_SIZE: usize = 100;
const BGS_AUTHOR: &str = "bethesdagamestudios";
/// The marketplace listing re-includes BGS's older Creation Club content (222 Skyrim items).
const BGS_IGNORE_BEFORE: &str = "2025-01-01T00:00:00+00:00";

fn mod_date(m: &Mod) -> Option<DateTime<FixedOffset>> {
    parse_iso(m.first_published_at.as_deref()).or_else(|| parse_iso(m.published_at.as_deref()))
}

fn has_paid_price(prices: &[Value]) -> bool {
    prices.iter().any(|p| match p.get("amount") {
        Some(Value::Number(n)) => n.as_f64().is_some_and(|a| a > 0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().is_ok_and(|a| a > 0.0),
        _ => false,
    })
}

/// Marketplace items are always verified; this drops free ones and old BGS content.
pub fn is_new_creation(m: &Mod) -> bool {
    let author = m.author_displayname.as_deref().unwrap_or("Unknown");
    let is_bgs = author.to_lowercase() == BGS_AUTHOR;
    if is_bgs && mod_date(m).is_some_and(|d| Some(d) < parse_iso(Some(BGS_IGNORE_BEFORE))) {
        log::info!("Skip {} ({author}): BGS ignore cutoff", m.mod_id);
        return false;
    }
    if !has_paid_price(&m.prices) && !is_bgs {
        log::info!("Skip {} ({author}): no paid price", m.mod_id);
        return false;
    }
    true
}

pub fn safe_filename(value: &str) -> String {
    value.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>().trim_matches('_').to_owned()
}

fn download_image(transport: &dyn Transport, url: &str, output: &Path) -> bool {
    let result = transport.get(url, &[], &[]).and_then(|bytes| {
        let rgb = image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgb8();
        let file = std::fs::File::create(output).map_err(|e| e.to_string())?;
        image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 90).encode_image(&rgb).map_err(|e| e.to_string())
    });
    if let Err(e) = &result {
        log::error!("Failed to download or convert image {url} to {}: {e}", output.display());
    }
    result.is_ok()
}

fn download_images(transport: &dyn Transport, m: &Mod, post_dir: &Path, reuse_dir: Option<&Path>) {
    let mut targets: Vec<(String, String)> = m.preview_image_url.iter().map(|u| ("image_00_preview.jpg".to_owned(), u.clone())).collect();
    targets.extend(image_urls(m).into_iter().enumerate().map(|(i, u)| (format!("image_{:02}.jpg", i + 1), u)));
    for (name, url) in targets {
        match reuse_dir.map(|d| d.join(&name)).filter(|p| p.exists()) {
            Some(existing) => drop(std::fs::copy(existing, post_dir.join(&name))),
            None => drop(download_image(transport, &url, &post_dir.join(&name))),
        }
    }
}

fn write_post(transport: &dyn Transport, m: &Mod, kind: &str, out_dir: &Path) -> Result<(), String> {
    let title = build_post_title(m, "new", false);
    let body = render_post_body(m, "new", template(kind));
    let pub_date = m.first_published_at.as_deref().or(m.published_at.as_deref()).unwrap_or("unknown");
    let base = safe_filename(&format!("{}_{}_{}", &pub_date[..10.min(pub_date.len())], m.author_displayname.as_deref().unwrap_or("Unknown"), m.title));
    let io = |e: std::io::Error| e.to_string();
    if kind == "discord" {
        return write_text_py(&out_dir.join(format!("{base}.md")), &format!("# {title}\n\n{body}\n")).map_err(io);
    }
    let post_dir = out_dir.join(&base);
    std::fs::create_dir_all(&post_dir).map_err(io)?;
    if kind == "reddit" {
        write_text_py(&post_dir.join(format!("{base}.md")), &format!("# {title}\n\n{body}\n")).map_err(io)?;
        download_images(transport, m, &post_dir, None);
    } else {
        write_text_py(&post_dir.join(format!("{}.wiki", safe_filename(&m.title))), &format!("{body}\n")).map_err(io)?;
        let reuse = out_dir.parent().unwrap_or(Path::new("")).join("reddit").join(&base);
        download_images(transport, m, &post_dir, Some(&reuse));
    }
    Ok(())
}

/// Writes one post per verified Creation published after `cutoff`; returns the count.
pub fn generate_posts(
    transport: &dyn Transport,
    product: &str,
    kind: &str,
    cutoff: DateTime<Utc>,
    output_dir: &Path,
    cancelled: &(dyn Fn() -> bool + Sync),
    on_page: &mut dyn FnMut(usize, usize),
) -> Result<usize, String> {
    let client = BethesdaClient::new(transport);
    let out_dir = output_dir.join(kind);
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    // Paid Creations are often created months before release and the listing is ordered by creation time, so
    // there is no safe early stop.
    let (mut page, mut written) = (1, 0);
    while !cancelled() {
        let mods = client.fetch_mods(product, page, PAGE_SIZE)?;
        log::info!("Fetched {} mods (page {page})", mods.len());
        if mods.is_empty() {
            break;
        }
        let fresh: Vec<&Mod> = mods.iter().filter(|m| mod_date(m).is_none_or(|d| d > cutoff)).filter(|m| is_new_creation(m)).collect();
        run_pool(&fresh, 8, &|| false, &|m: &&Mod| write_post(transport, m, kind, &out_dir), &mut |result| match result {
            Ok(()) => written += 1,
            Err(e) => log::error!("Failed to write {kind} post: {e}"),
        });
        on_page(page, written);
        if mods.len() < PAGE_SIZE {
            break;
        }
        page += 1;
    }
    log::info!("Wrote {written} {kind} posts to {}", out_dir.display());
    Ok(written)
}

pub const GAMES: [&str; 3] = ["FALLOUT4", "SKYRIM", "STARFIELD"];
const WEEKDAYS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).expect("day 1 exists")
}

pub struct VerifiedCreationsTool {
    pub cutoff: NaiveDate,
    view_month: NaiveDate,
    pub game_idx: usize,
    pub kinds: [bool; 3],
    pub output_dir: String,
    pub batch: Batch,
    pub transport: Arc<dyn Transport>,
}

impl Default for VerifiedCreationsTool {
    fn default() -> Self {
        let cutoff = today();
        Self {
            cutoff,
            view_month: first_of_month(cutoff),
            game_idx: 0,
            kinds: [true; 3],
            output_dir: String::new(),
            batch: Batch::default(),
            transport: Arc::new(HttpTransport::default()),
        }
    }
}

impl VerifiedCreationsTool {
    pub fn resolved_output_dir(&self) -> PathBuf {
        if self.output_dir.is_empty() { mk_core::paths::AppPaths::exe_dir().join("output").join("verified_creations") } else { PathBuf::from(&self.output_dir) }
    }

    pub fn start(&mut self) {
        let kinds: Vec<&'static str> = KINDS.iter().zip(self.kinds).filter(|(_, on)| *on).map(|(k, _)| *k).collect();
        if kinds.is_empty() {
            self.batch.error = "Select at least one template.".into();
            return;
        }
        if !self.output_dir.is_empty() && !Path::new(&self.output_dir).is_dir() {
            self.batch.error = format!("Output folder not found: {}", self.output_dir);
            return;
        }
        let cutoff = self.cutoff.and_hms_opt(0, 0, 0).expect("midnight").and_utc();
        let (output, product, transport) = (self.resolved_output_dir(), GAMES[self.game_idx.min(2)], self.transport.clone());
        self.batch.start("Verified Creations", move |ctx| {
            let mut counts = Vec::new();
            // Reddit runs before Wiki so the Wiki pass reuses its downloaded images.
            for (step, kind) in kinds.iter().enumerate() {
                let total = kinds.len() as u64;
                let count = generate_posts(&*transport, product, kind, cutoff, &output, &|| ctx.is_cancelled(), &mut |page, written| {
                    ctx.report(step as u64, total, &format!("{kind}: page {page}, {written} posts"))
                })?;
                counts.push(format!("{kind}: {count}"));
                ctx.report(step as u64 + 1, total, &format!("{kind}: {count} posts"));
                if ctx.is_cancelled() {
                    break;
                }
            }
            Ok(Outcome::result(format!("Posts written to {} ({})", output.display(), counts.join(", "))))
        });
    }

    fn draw_date_picker(&mut self, ui: &Ui) {
        if ui.button(format!("{}##cutoff", self.cutoff.format("%Y-%m-%d"))) {
            self.view_month = first_of_month(self.cutoff);
            ui.open_popup("##cutoff_calendar");
        }
        let Some(_popup) = ui.begin_popup("##cutoff_calendar") else { return };
        let (today, view) = (today(), self.view_month);
        if ui.arrow_button("##prev_month", Direction::Left) {
            self.view_month = first_of_month(view - Days::new(1));
        }
        ui.same_line();
        ui.text(view.format("%B %Y").to_string());
        ui.same_line();
        let next = first_of_month(view.with_day(28).expect("day 28") + Days::new(4));
        {
            let _disabled = ui.begin_disabled_with_cond(next > today);
            if ui.arrow_button("##next_month", Direction::Right) {
                self.view_month = next;
            }
        }
        let flags = TableOptions::new().flags(TableFlags::NONE).sizing_policy(TableSizingPolicy::FixedFit);
        if let Some(_table) = ui.begin_table_with_flags("##cutoff_days", 7, flags) {
            let width = ui.calc_text_size("Mo ")[0];
            WEEKDAYS.iter().for_each(|d| ui.table_setup_column_fixed_width(*d, TableColumnFlags::NONE, width));
            for d in WEEKDAYS {
                ui.table_next_column();
                ui.text_disabled(d);
            }
            let mut day = view - Days::new(view.weekday().num_days_from_sunday().into());
            while day < next {
                ui.table_next_column();
                if day.month() == view.month() {
                    let _disabled = ui.begin_disabled_with_cond(day > today);
                    if ui.selectable_config(format!("{:>2}##{day}", day.day())).selected(day == self.cutoff).build() {
                        self.cutoff = day;
                    }
                }
                day = day + Days::new(1);
            }
        }
        if ui.button("Today##cutoff") {
            self.cutoff = today;
            ui.close_current_popup();
        }
    }
}

impl ToolWindow for VerifiedCreationsTool {
    fn id(&self) -> &'static str {
        "verified_creations"
    }
    fn title(&self) -> &str {
        "Verified Creations"
    }
    fn description(&self) -> &str {
        "Checks the Bethesda Creations listing for verified, paid Creations published after the cutoff date and writes post drafts (Reddit and Wiki with images, Discord as a single markdown file) into a subfolder per template.\n\nThe API works in UTC: the cutoff is midnight UTC, so pick a day earlier if your timezone would otherwise miss recent releases."
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let mut resolved = self.resolved_output_dir().display().to_string();
        let shown = resolved.clone();
        let mut pick = false;
        begin_form(ui, "##verified_creations", 160.0, || {
            form_row_label(ui, "Cutoff date (UTC)");
            self.draw_date_picker(ui);
            combo_field(ui, "Game", &GAMES, &mut self.game_idx);
            form_row_label(ui, "Templates");
            for (i, kind) in KINDS.iter().enumerate() {
                if i > 0 {
                    ui.same_line();
                }
                let label = format!("{}{}", kind[..1].to_uppercase(), &kind[1..]);
                ui.checkbox(label, &mut self.kinds[i]);
            }
            pick = path_row(ui, "Output folder", &mut resolved);
        });
        if resolved != shown {
            self.output_dir = resolved;
        }
        if pick && let Some(p) = pick_folder("Select output folder", &self.output_dir) {
            self.output_dir = p.display().to_string();
        }
        ui.text_wrapped("Creations published after midnight UTC on the cutoff date are included.");
        ui.spacing();
        ui.separator();
        ui.spacing();
        if !self.batch.running() && ui.button_with_size("Generate", [scaled(ui, 160.0), 0.0]) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({
            "cutoff_date": self.cutoff.format("%Y-%m-%d").to_string(),
            "game": GAMES[self.game_idx.min(2)],
            "kinds": KINDS.iter().zip(self.kinds).filter(|(_, on)| *on).map(|(k, _)| *k).collect::<Vec<_>>(),
            "output_dir": self.output_dir,
        })
    }
    fn default_settings(&self) -> Value {
        json!({"cutoff_date": today().format("%Y-%m-%d").to_string(), "game": GAMES[0], "kinds": KINDS, "output_dir": ""})
    }
    fn apply_settings(&mut self, saved: &Value) {
        if let Some(date) = saved.get("cutoff_date").and_then(Value::as_str).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) {
            self.cutoff = date.min(today());
            self.view_month = first_of_month(self.cutoff);
        }
        if let Some(i) = saved.get("game").and_then(Value::as_str).and_then(|g| GAMES.iter().position(|x| *x == g)) {
            self.game_idx = i;
        }
        if let Some(Value::Array(kinds)) = saved.get("kinds") {
            self.kinds = KINDS.map(|k| kinds.iter().any(|v| v.as_str() == Some(k)));
        }
        if let Some(dir) = saved.get("output_dir").and_then(Value::as_str) {
            self.output_dir = dir.to_owned();
        }
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Canned GET bodies by URL; records every request. There is no way to POST through it.
    type Pairs = Vec<(String, String)>;

    #[derive(Default)]
    struct FakeTransport {
        bodies: HashMap<String, Vec<u8>>,
        requests: Mutex<Vec<(String, Pairs, Pairs)>>,
    }

    impl Transport for FakeTransport {
        fn get(&self, url: &str, query: &[(&str, String)], headers: &[(&str, String)]) -> Result<Vec<u8>, String> {
            let own = |v: &[(&str, String)]| v.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
            self.requests.lock().unwrap().push((url.to_owned(), own(query), own(headers)));
            self.bodies.get(url).cloned().ok_or_else(|| format!("404 {url}"))
        }
    }

    fn png_bytes() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn renders_match_baseline_goldens() {
        // MK_PARITY_DIR = data/parity; a1/tools/verified_creations/render_cases.json holds the recorded cases.
        let Some(dir) = std::env::var_os("MK_PARITY_DIR") else { return };
        let path = Path::new(&dir).join("a1/tools/verified_creations/render_cases.json");
        let golden: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(bethesda_image_url("b", "k/x.png").unwrap(), golden["bethesda_image_url"]);
        for case in golden["cases"].as_array().unwrap() {
            let m = parse_mod(case["item"].as_object().unwrap());
            let opt = |v: &Option<String>| v.clone().map_or(Value::Null, Value::String);
            assert_eq!(build_post_title(&m, "new", true), case["title_new"]);
            assert_eq!(build_post_title(&m, "new", false), case["title_new_plain"]);
            assert_eq!(build_post_title(&m, "update", true), case["title_update"]);
            assert_eq!(json!(is_new_creation(&m)), case["is_new_creation"]);
            assert_eq!(json!(image_urls(&m)), case["image_urls"]);
            assert_eq!(opt(&m.preview_image_url), case["preview_image_url"]);
            assert_eq!(opt(&m.details_url), case["details_url"]);
            assert_eq!(opt(&m.first_published_at), case["first_published_at"]);
            assert_eq!(opt(&m.updated_at), case["updated_at"]);
            let date = m.first_published_at.as_deref().or(m.published_at.as_deref()).unwrap_or("unknown");
            assert_eq!(safe_filename(&format!("{}_{}_{}", &date[..10], m.author_displayname.as_deref().unwrap_or("Unknown"), m.title)), case["safe_filename"]);
            for kind in KINDS {
                assert_eq!(render_post_body(&m, "new", template(kind)), case["bodies"][kind].as_str().unwrap(), "{kind} body for {}", m.mod_id);
            }
        }
    }

    #[test]
    fn generate_posts_reads_listing_through_the_transport_only() {
        let item = |id: &str, ptime: i64, amount: i64| {
            json!({"content_id": id, "product": "FALLOUT4", "title": format!("Mod {id}"), "author_displayname": "Author",
                "ptime": ptime, "catalog_info": [{"prices": [{"amount": amount}]}],
                "preview_image": {"url": "https://img/preview.png"}, "screenshot_images": [{"url": "https://img/shot.png"}]})
        };
        let listing = json!({"platform": {"response": {"data": [
            {"data": item("new-paid", 1_800_000_000, 300)}, item("new-free", 1_800_000_000, 0), item("old", 1_000_000_000, 300)
        ]}}});
        let mut fake = FakeTransport::default();
        fake.bodies.insert(CORE_URL.into(), json!({"ugc": {"bnetKey": "public-key"}}).to_string().into_bytes());
        fake.bodies.insert(CONTENT_URL.into(), listing.to_string().into_bytes());
        fake.bodies.insert("https://img/preview.png".into(), png_bytes());
        fake.bodies.insert("https://img/shot.png".into(), png_bytes());
        let tmp = tempfile::tempdir().unwrap();
        let cutoff = DateTime::<Utc>::from_timestamp(1_500_000_000, 0).unwrap();
        let mut pages = Vec::new();
        for kind in ["reddit", "wiki", "discord"] {
            let n = generate_posts(&fake, "FALLOUT4", kind, cutoff, tmp.path(), &|| false, &mut |p, w| pages.push((p, w))).unwrap();
            assert_eq!(n, 1, "{kind}");
        }
        let base = "2027-01-15_Author_Mod_new-paid";
        assert!(tmp.path().join("reddit").join(base).join(format!("{base}.md")).is_file());
        assert!(image::open(tmp.path().join("reddit").join(base).join("image_00_preview.jpg")).is_ok());
        assert!(tmp.path().join("wiki").join(base).join("Mod_new-paid.wiki").is_file());
        assert!(tmp.path().join("wiki").join(base).join("image_01.jpg").is_file());
        assert!(tmp.path().join("discord").join(format!("{base}.md")).is_file());
        let requests = fake.requests.into_inner().unwrap();
        // The bnet key is fetched once per run; wiki reuses reddit's images instead of downloading.
        assert_eq!(requests.iter().filter(|r| r.0 == CORE_URL).count(), 3);
        assert_eq!(requests.iter().filter(|r| r.0.starts_with("https://img/")).count(), 2);
        let content = requests.iter().find(|r| r.0 == CONTENT_URL).unwrap();
        assert!(content.2.contains(&("x-bnet-key".into(), "public-key".into())));
        assert!(content.1.contains(&("marketplace".into(), "true".into())));
        assert_eq!(pages, [(1, 1), (1, 1), (1, 1)]);
    }

    #[test]
    fn html_unescape_and_epoch() {
        assert_eq!(html_unescape("a &amp; b &#8211; &#x27;c&#39; &bogus; &"), "a & b \u{2013} 'c' &bogus; &");
        assert_eq!(iso_from_epoch(Some(&json!(0))).unwrap(), "1970-01-01T00:00:00+00:00");
        assert_eq!(iso_from_epoch(Some(&json!(1741000000.5))).unwrap(), "2025-03-03T11:06:40+00:00");
    }
}
