//! The person's own domain (`docs/BUILDER-PLAN.md` 8.5, "A real domain"): the person types the
//! domain (the one place typing is unavoidable), the adapter answers the one or two records to add
//! and tells its host about the domain, and the card asks [`check`] every few seconds while it is
//! open: the domain counts as pointing here once it resolves to the same addresses as the site's
//! own name, and as secure once it answers over HTTPS.
//!
//! Lookups go to DNS over HTTPS (Cloudflare's JSON interface), not to this computer's resolver,
//! whose cache would hide a change for minutes.
//!
//! "Set it up for me": when the domain's nameservers are Cloudflare's and a Cloudflare token is
//! kept (or given), the records are added through Cloudflare's interface. Domain Connect needs a
//! template registered with each DNS provider under our name, which we do not have: not offered
//! (the hook is [`domain_connect`]).

use crate::targets::{client, send};
use cc_protocol::contracts::publish::DnsRecord;
use serde_json::{Value, json};
use std::time::Duration;

const DOH: &str = "https://cloudflare-dns.com/dns-query";
const CF_API: &str = "https://api.cloudflare.com/client/v4";

/// The answers of one DNS lookup (`A`, `AAAA`, `CNAME`, `NS`), without trailing dots.
pub async fn lookup(name: &str, record_type: &str) -> Vec<String> {
    let Ok(http) = reqwest::Client::builder().timeout(Duration::from_secs(8)).build() else { return Vec::new() };
    // A domain name and a record type are letters, digits, dots and dashes: nothing to escape.
    let request = http.get(format!("{DOH}?name={name}&type={record_type}")).header("accept", "application/dns-json");
    let Ok(answer) = send(request).await else { return Vec::new() };
    let wanted = match record_type {
        "A" => 1,
        "NS" => 2,
        "CNAME" => 5,
        "AAAA" => 28,
        _ => 0,
    };
    answer
        .get("Answer")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter(|row| row.get("type").and_then(Value::as_u64) == Some(wanted)).filter_map(|row| row.get("data").and_then(Value::as_str)).map(|data| data.trim_end_matches('.').to_ascii_lowercase()).collect())
        .unwrap_or_default()
}

/// A domain as the person typed it, cleaned: no scheme, path, port or trailing dot; lower case.
pub fn clean(typed: &str) -> Option<String> {
    let text = typed.trim().to_ascii_lowercase();
    let text = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(&text);
    let text = text.split(['/', '?', '#']).next().unwrap_or("");
    let text = text.split(':').next().unwrap_or("").trim_end_matches('.');
    let valid = text.contains('.') && text.split('.').all(|label| !label.is_empty() && label.len() <= 63 && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !label.starts_with('-') && !label.ends_with('-'));
    valid.then(|| text.to_owned())
}

/// Whether the domain points at the site: it resolves to an address the site's own name (or the
/// records' values) resolves to.
pub async fn points_here(domain: &str, origin: Option<&str>, records: &[DnsRecord]) -> bool {
    let mut have: Vec<String> = lookup(domain, "A").await;
    have.extend(lookup(domain, "AAAA").await);
    let cnames = lookup(domain, "CNAME").await;
    if records.iter().any(|record| record.record_type == "CNAME" && cnames.contains(&record.value.trim_end_matches('.').to_ascii_lowercase())) {
        return true;
    }
    if have.is_empty() {
        return false;
    }
    let mut want: Vec<String> = records.iter().filter(|record| record.record_type == "A" || record.record_type == "AAAA").map(|record| record.value.clone()).collect();
    if let Some(origin) = origin {
        want.extend(lookup(origin, "A").await);
        want.extend(lookup(origin, "AAAA").await);
    }
    have.iter().any(|address| want.contains(address))
}

/// Whether the domain answers over HTTPS with a certificate the system trusts.
pub async fn secure(domain: &str) -> bool {
    let Ok(http) = reqwest::Client::builder().timeout(Duration::from_secs(10)).build() else { return false };
    http.get(format!("https://{domain}/")).send().await.is_ok()
}

/// Whether the domain's nameservers are Cloudflare's.
pub async fn on_cloudflare(domain: &str) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    for at in 0..labels.len().saturating_sub(1) {
        let zone = labels[at..].join(".");
        let servers = lookup(&zone, "NS").await;
        if !servers.is_empty() {
            return servers.iter().all(|server| server.ends_with(".ns.cloudflare.com"));
        }
    }
    false
}

/// The Cloudflare zone id that holds `domain`, trying the longest name first.
pub async fn cloudflare_zone(http: &reqwest::Client, token: &str, domain: &str) -> Result<Option<String>, String> {
    let labels: Vec<&str> = domain.split('.').collect();
    for at in 0..labels.len().saturating_sub(1) {
        let zone = labels[at..].join(".");
        let answer = send(http.get(format!("{CF_API}/zones?name={zone}")).bearer_auth(token)).await?;
        if let Some(id) = answer.pointer("/result/0/id").and_then(Value::as_str) {
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

/// Add the records in the domain's Cloudflare zone ("Set it up for me").
pub async fn set_up_on_cloudflare(token: &str, domain: &str, records: &[DnsRecord]) -> Result<(), String> {
    let http = client();
    let zone = cloudflare_zone(&http, token, domain).await?.ok_or_else(|| format!("{domain} is not in the Cloudflare account this token sees"))?;
    for record in records {
        let name = if record.name == "@" { domain.to_owned() } else { record.name.clone() };
        let body = json!({ "type": record.record_type, "name": name, "content": record.value, "ttl": 1, "proxied": false });
        send(http.post(format!("{CF_API}/zones/{zone}/dns_records")).bearer_auth(token).json(&body)).await?;
    }
    Ok(())
}

/// Domain Connect: the provider's template flow. Needs a service template registered with each
/// DNS provider under our name; until then, nothing is offered.
pub fn domain_connect(_domain: &str) -> Option<String> {
    None
}
