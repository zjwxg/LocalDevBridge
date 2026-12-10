use serde::{Deserialize, Serialize};
use std::{
    fmt::Write,
    collections::HashMap,
    net::{SocketAddr, ToSocketAddrs},
    sync::mpsc,
    thread,
    time::Duration,
};
use url::{Host, Position, Url};
use uuid::Uuid;

pub type AppResult<T> = Result<T, String>;
pub const DEFAULT_API_PATH: &str = "/api/";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub port: u16,
    pub history: bool,
    pub api_path: String,
    pub api_target: String,
    pub snippet: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Site {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub local_host: String,
    pub version: Uuid,
    pub enabled: bool,
    pub settings: Settings,
}

pub fn default_local_host(id: Uuid) -> String {
    format!("site-{}", id.simple())
}

pub fn normalize_local_host(value: &str) -> AppResult<String> {
    let mut value = value.trim().to_ascii_lowercase();
    if let Some(prefix) = value.strip_suffix(".localhost") {
        value = prefix.to_owned();
    }
    if value.starts_with('.') || value.ends_with('.') || value.contains("..") {
        return Err("本地域名前缀只能包含字母、数字和连字符，并以字母或数字开头和结尾。".into());
    }
    let mut labels = value.split('.');
    let host = labels.next().unwrap_or_default();
    if labels.next().is_some() {
        return Err("本地域名只能填写 .localhost 前面的部分。".into());
    }
    if host.is_empty()
        || host.len() > 63
        || !host.as_bytes()[0].is_ascii_alphanumeric()
        || !host.as_bytes()[host.len() - 1].is_ascii_alphanumeric()
        || !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err("本地域名前缀只能包含字母、数字和连字符，并以字母或数字开头和结尾。".into());
    }
    Ok(host.into())
}

pub fn site_host(site: &Site) -> String {
    if site.local_host.trim().is_empty() {
        format!("{}.localhost", default_local_host(site.id))
    } else {
        format!("{}.localhost", site.local_host.trim())
    }
}

pub fn normalize_api_path(value: &str) -> AppResult<String> {
    let path = value.trim();
    if path.is_empty() {
        return Ok(DEFAULT_API_PATH.into());
    }
    if path == "/"
        || path.contains("//")
        || path.split('/').any(|part| part == "." || part == "..")
        || !path.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
    {
        return Err("请输入有效的 API 路径前缀，例如 /api/ 或 /service/v1/。".into());
    }
    Ok(format!("/{}/", path.trim_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(local_host: &str) -> Site {
        Site {
            id: Uuid::nil(),
            name: "Demo".into(),
            local_host: local_host.into(),
            version: Uuid::nil(),
            enabled: true,
            settings: Settings {
                port: 18081,
                history: false,
                api_path: "/api/".into(),
                api_target: String::new(),
                snippet: String::new(),
            },
        }
    }

    #[test]
    fn normalizes_and_rejects_local_hosts() {
        assert_eq!(normalize_local_host(" CRM.localhost ").unwrap(), "crm");
        assert_eq!(normalize_local_host("my-crm").unwrap(), "my-crm");
        assert!(normalize_local_host("-crm").is_err());
        assert!(normalize_local_host("crm-").is_err());
        assert!(normalize_local_host("crm.example").is_err());
        assert!(normalize_local_host("crm_local").is_err());
    }

    #[test]
    fn renders_custom_host_and_falls_back_to_default() {
        let custom = site("crm");
        assert_eq!(site_host(&custom), "crm.localhost");
        let config = render_site(&custom, "/__probe", "token", None).unwrap();
        assert!(config.contains("server_name crm.localhost;"));
        let legacy = site("");
        assert_eq!(site_host(&legacy), "site-00000000000000000000000000000000.localhost");
    }

    #[test]
    fn normalizes_blank_and_shorthand_api_paths() {
        for path in ["", "  ", "api", "/api", "api/", "/api/"] {
            assert_eq!(normalize_api_path(path).unwrap(), DEFAULT_API_PATH);
        }
        assert_eq!(normalize_api_path(" service/v1.2 ").unwrap(), "/service/v1.2/");
        for path in ["/", "api//v1", "api/../v1", "./api", "https://example.com", "api?test", "api;"] {
            assert!(normalize_api_path(path).is_err(), "accepted {path}");
        }
    }

    #[test]
    fn renders_normalized_api_prefix_for_matching_and_rewriting() {
        let mut site = site("crm");
        site.settings.api_path.clear();
        site.settings.api_target = "http://127.0.0.1:6601".into();
        let config = preview(&site, "/__probe", "token").unwrap();
        assert!(config.contains("location ^~ /api/ {"));
        assert!(config.contains("proxy_pass http://127.0.0.1:6601;"));
        assert!(!config.contains("rewrite "));

        site.settings.api_path = "service/v1.2".into();
        site.settings.api_target = "http://127.0.0.1:6601/backend/".into();
        let config = preview(&site, "/__probe", "token").unwrap();
        assert!(config.contains("location ^~ /service/v1.2/ {"));
        assert!(config.contains(r#"rewrite "^/service/v1\.2/(.*)$" "/backend/$1" break;"#));
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Registry {
    pub sites: Vec<Site>,
}

pub struct Route {
    pub port: u16,
    pub host: String,
    pub token: String,
}

#[derive(Clone)]
pub struct Upstream {
    host: String,
    port: u16,
    address: Option<SocketAddr>,
}

pub type Upstreams = HashMap<Uuid, Upstream>;

struct Resolution<'a> {
    previous: &'a Upstreams,
    next: &'a mut Upstreams,
    refresh: bool,
}

impl Resolution<'_> {
    fn address(self, id: Uuid, host: &str, port: u16) -> Option<SocketAddr> {
        let cached = self.previous.get(&id)
            .filter(|upstream| upstream.host == host && upstream.port == port);
        let address = match cached {
            Some(upstream) if !self.refresh => upstream.address,
            _ => resolve_first(host, port).or_else(|| cached.and_then(|upstream| upstream.address)),
        };
        self.next.insert(id, Upstream { host: host.to_owned(), port, address });
        address
    }
}

pub fn preview(site: &Site, probe_path: &str, signature: &str) -> AppResult<String> {
    render_site(site, probe_path, signature, None)
}

fn render_site(site: &Site, probe_path: &str, signature: &str, resolution: Option<Resolution<'_>>) -> AppResult<String> {
    let settings = &site.settings;
    if settings.port < 1024 {
        return Err("端口必须在 1024 到 65535 之间。".into());
    }
    let extra = snippet(&settings.snippet)?;
    let host = site_host(site);
    let port = settings.port;
    let mut conf = format!(
        "server {{\n    listen 127.0.0.1:{port};\n    server_name {host};\n    if ($http_host != \"{host}:{port}\") {{ return 421; }}\n    root sites/{}/{};\n    index index.html;\n\n",
        site.id, site.version
    );
    if !settings.api_target.trim().is_empty() {
        let path = normalize_api_path(&settings.api_path)?;
        let url = Url::parse(settings.api_target.trim())
            .map_err(|_| "请输入有效的 HTTP 或 HTTPS 转发地址。")?;
        let target = url.as_str();
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !target.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || b":/.-_[]%~".contains(&byte)
            })
        {
            return Err("转发地址仅支持 HTTP/HTTPS 主机、端口和路径。".into());
        }
        let authority = &url[Position::BeforeHost..Position::AfterPort];
        let upstream_host = url.host_str().unwrap();
        let upstream_port = url.port_or_known_default().unwrap();
        let endpoint = match (url.host(), resolution) {
            (Some(Host::Domain("localhost")), _) => Some(format!("{}://127.0.0.1:{upstream_port}", url.scheme())),
            (Some(Host::Domain(domain)), Some(resolution)) => resolution.address(site.id, domain, upstream_port)
                .map(|address| format!("{}://{address}", url.scheme())),
            _ => Some(url[..Position::BeforePath].to_owned()),
        };
        let origin = format!("http://{host}:{port}");
        writeln!(conf, "    location ^~ {path} {{\n        if ($localwebserver_origin_allowed = 0) {{ return 403; }}").unwrap();
        if let Some(endpoint) = endpoint {
            writeln!(conf, "        proxy_set_header Host \"{authority}\";").unwrap();
            if url.scheme() == "https" {
                writeln!(conf, "        proxy_ssl_server_name on;\n        proxy_ssl_name \"{upstream_host}\";\n        proxy_ssl_verify on;\n        proxy_ssl_trusted_certificate conf/cacert.pem;").unwrap();
            }
            if url.path() != "/" || settings.api_target.trim().ends_with('/') {
                let pattern = path.replace('.', "\\.");
                let base = url.path().trim_end_matches('/');
                writeln!(conf, "        rewrite \"^{pattern}(.*)$\" \"{base}/$1\" break;").unwrap();
            }
            writeln!(conf, "        proxy_pass {endpoint};").unwrap();
        } else {
            writeln!(conf, "        return 502 \"Upstream DNS unavailable. Restart Nginx or save this site again after the hostname resolves.\";").unwrap();
        }
        conf.push_str("    }\n\n");
        writeln!(conf, "    set $localwebserver_origin_allowed 0;\n    if ($http_sec_fetch_site = same-origin) {{ set $localwebserver_origin_allowed 1; }}\n    if ($http_origin = \"{origin}\") {{ set $localwebserver_origin_allowed 1; }}\n    if ($http_sec_fetch_site ~ ^(same-site|cross-site)$) {{ set $localwebserver_origin_allowed 0; }}\n").unwrap();
    }
    let fallback = if settings.history { "/index.html" } else { "=404" };
    write!(
        conf,
        "    location = {probe_path} {{\n        if (!-f $document_root/index.html) {{ return 404; }}\n        return 200 \"{signature}\";\n    }}\n\n    location / {{\n        try_files $uri $uri/ {fallback};\n    }}\n"
    )
    .unwrap();
    if !extra.is_empty() {
        conf.push('\n');
        conf.push_str(&extra);
    }
    conf.push_str("}\n");
    Ok(conf)
}

fn resolve_first(domain: &str, port: u16) -> Option<SocketAddr> {
    let domain = domain.to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let address = (domain.as_str(), port).to_socket_addrs().ok().and_then(|mut addresses| {
            let first = addresses.next()?;
            Some(if first.is_ipv4() { first } else { addresses.find(|address| address.is_ipv4()).unwrap_or(first) })
        });
        let _ = sender.send(address);
    }).ok()?;
    receiver.recv_timeout(Duration::from_secs(2)).ok().flatten()
}

fn snippet(source: &str) -> AppResult<String> {
    if source.len() > 8192 {
        return Err("自定义片段不能超过 8 KB。".into());
    }
    let mut output = String::new();
    for (index, line) in source.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let error = || format!("自定义片段第 {} 行格式或指令不受支持。", index + 1);
        let body = line.strip_suffix(';').ok_or_else(error)?;
        if body.bytes().any(|byte| {
            byte.is_ascii_control() || b";{}\\$'".contains(&byte)
        }) {
            return Err(error());
        }
        let (directive, argument) = body.split_once(' ').ok_or_else(error)?;
        let argument = argument.trim();
        let simple = |argument: &str| {
            !argument.is_empty()
                && argument.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        let allowed = match directive {
            "expires" | "client_max_body_size" => simple(argument),
            "gzip" => matches!(argument, "on" | "off"),
            "add_header" => {
                if let Some((name, value)) = argument.split_once(' ') {
                    let value = value.trim();
                    let value = value.strip_suffix(" always").unwrap_or(value);
                    simple(name)
                        && (name.to_ascii_lowercase().starts_with("x-")
                            || matches!(name.to_ascii_lowercase().as_str(),
                                "cache-control" | "referrer-policy" | "permissions-policy"))
                        && value.strip_prefix('"').and_then(|part| part.strip_suffix('"'))
                            .is_some_and(|part| !part.contains('"'))
                } else {
                    false
                }
            }
            _ => false,
        };
        if !allowed {
            return Err(error());
        }
        writeln!(output, "    {directive} {argument};").unwrap();
    }
    Ok(output)
}

pub fn render(
    registry: &Registry,
    probe_path: &str,
    revision: Uuid,
    control: Option<u16>,
    previous: &Upstreams,
    refresh: Option<Uuid>,
) -> AppResult<(String, Vec<Route>, Upstreams)> {
    let mut content = String::from(
        "daemon off;\nworker_processes 1;\nworker_shutdown_timeout 2s;\nerror_log logs/error.log notice;\npid logs/nginx.pid;\nevents { worker_connections 256; }\nhttp {\n    include mime.types;\n    default_type application/octet-stream;\n    access_log off;\n",
    );
    let mut routes = Vec::new();
    let mut next = Upstreams::new();
    if let Some(port) = control {
        let token = revision.to_string();
        writeln!(content, "server {{ listen 127.0.0.1:{port}; location = {probe_path} {{ return 200 \"{token}\"; }} location / {{ return 404; }} }}").unwrap();
        routes.push(Route { port, host: "127.0.0.1".into(), token });
    }
    for site in registry.sites.iter().filter(|site| site.enabled) {
        let token = format!("{revision}:{}", site.id);
        let resolution = Resolution { previous, next: &mut next, refresh: refresh == Some(site.id) };
        content.push_str(&render_site(site, probe_path, &token, Some(resolution))?);
        routes.push(Route { port: site.settings.port, host: site_host(site), token });
    }
    content.push_str("}\n");
    Ok((content, routes, next))
}
