//! The Caddyfile of one server, written whole from the records: every live site on that server
//! (any project's), each on its own `sslip.io` name and on the person's own domains.
//!
//! Written as Caddy documents its Caddyfile (https://caddyserver.com/docs/caddyfile):
//!
//! - Automatic HTTPS for every site address. Without a domain a site is named
//!   `<site>.<ip with dashes>.sslip.io`: sslip.io answers every such name with the IP inside it,
//!   so Let's Encrypt issues an ordinary certificate. (Let's Encrypt has also issued certificates
//!   for bare IP addresses since 2026, through the ACME `shortlived` profile, which Caddy can ask
//!   for with `tls { issuer acme { profile shortlived } }`; NOT CONFIRMED on a real server, so it
//!   is not used yet.)
//! - The person's own domains get on-demand TLS: Caddy asks the gate's `/_cx/ask?domain=` first
//!   and obtains the certificate at the first visit once DNS points here (`on_demand_tls { ask }`
//!   in the global options, `tls { on_demand }` in the site).
//! - Identity headers coming from outside are removed before anything else (`request_header -`).
//! - `/_cx/*` (the password form, invitation links) goes to the gate; every other request passes
//!   `forward_auth` to the gate first when the site is not open to anyone, and the gate's
//!   `X-Cx-User` is copied to the app's request.
//! - The app is a container on the `cortex` network (`reverse_proxy cx-<site>-v<n>:8080`), or a
//!   static folder (`file_server` over `/srv/sites/<site>/v<n>`).

use cc_protocol::contracts::publish::access;

/// The port every app container is given (`PORT`) and listens on.
pub const APP_PORT: u16 = 8080;
/// The gate's address on the `cortex` network.
pub const GATE: &str = "cortex-gate:9180";
/// Identity headers a visitor may not send.
const IDENTITY_HEADERS: &[&str] = &["X-Cx-User", "X-Cx-Site", "X-Forwarded-User", "X-Remote-User", "Remote-User", "X-Auth-Request-User", "X-Auth-Request-Email"];

/// What one site serves.
pub enum Upstream {
    /// An app container on the `cortex` network.
    Container(String),
    /// A static folder inside the Caddy container (`/srv/sites/<site>/v<n>`).
    Folder(String),
}

pub struct Site {
    pub site: String,
    /// The `sslip.io` name.
    pub address: String,
    pub domains: Vec<String>,
    pub access_mode: String,
    pub upstream: Upstream,
}

/// `203.0.113.5` -> `203-0-113-5.sslip.io`; an IPv6 address uses dashes for its colons.
pub fn sslip(ip: &str) -> String {
    format!("{}.sslip.io", ip.replace(['.', ':'], "-"))
}

/// The site's address on its own server, before any domain.
pub fn site_address(site: &str, ip: &str) -> String {
    format!("{site}.{}", sslip(ip))
}

/// The container a version of a site runs in.
pub fn container(site: &str, version: u32) -> String {
    format!("cx-{site}-v{version}")
}

/// The whole Caddyfile.
pub fn caddyfile(sites: &[Site]) -> String {
    let mut out = String::new();
    out.push_str("# Written by CortexCode's publish plugin from its records; a change here is replaced at the next publish.\n");
    out.push_str("{\n\ton_demand_tls {\n");
    out.push_str(&format!("\t\task http://{GATE}/_cx/ask\n"));
    out.push_str("\t}\n}\n\n");
    for site in sites {
        out.push_str(&format!("(site-{}) {{\n", site.site));
        out.push_str("\tencode zstd gzip\n");
        for header in IDENTITY_HEADERS {
            out.push_str(&format!("\trequest_header -{header}\n"));
        }
        out.push_str("\thandle /_cx/* {\n");
        out.push_str(&format!("\t\treverse_proxy {GATE} {{\n\t\t\theader_up X-Cx-Site {}\n\t\t}}\n", site.site));
        out.push_str("\t}\n");
        out.push_str("\thandle {\n");
        if site.access_mode != access::ANYONE {
            out.push_str(&format!("\t\tforward_auth {GATE} {{\n\t\t\turi /_cx/check\n\t\t\theader_up X-Cx-Site {}\n\t\t\tcopy_headers X-Cx-User\n\t\t}}\n", site.site));
        }
        match &site.upstream {
            Upstream::Container(name) => out.push_str(&format!("\t\treverse_proxy {name}:{APP_PORT}\n")),
            Upstream::Folder(dir) => {
                out.push_str(&format!("\t\troot * {dir}\n"));
                out.push_str("\t\ttry_files {path} {path}/ {path}.html /index.html\n");
                out.push_str("\t\tfile_server\n");
            }
        }
        out.push_str("\t}\n}\n\n");
        out.push_str(&format!("{} {{\n\timport site-{}\n}}\n\n", site.address, site.site));
        for domain in &site.domains {
            out.push_str(&format!("{domain} {{\n\ttls {{\n\t\ton_demand\n\t}}\n\timport site-{}\n}}\n\n", site.site));
        }
    }
    out
}
