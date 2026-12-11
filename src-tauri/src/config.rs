use crate::lan::Network;
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write,
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs},
    sync::mpsc,
    thread,
    time::Duration,
};
use url::{Host, Position, Url};
use uuid::Uuid;

pub type AppResult<T> = Result<T, String>;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", from = "StoredSettings")]
pub struct Settings {
    pub port: u16,
    pub history: bool,
    pub lan_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_base: Option<String>,
    pub proxy_rules: Vec<ProxyRule>,
    pub fallback_target: Option<String>,
    pub snippet: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyRule {
    pub path: String,
    pub target: String,
    pub strip_prefix: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSettings {
    port: u16,
    history: bool,
    #[serde(default)]
    lan_enabled: bool,
    proxy_base: Option<String>,
    proxy_rules: Option<Vec<ProxyRule>>,
    fallback_target: Option<String>,
    #[serde(default)]
    api_path: String,
    #[serde(default)]
    api_target: String,
    snippet: String,
}

impl From<StoredSettings> for Settings {
    fn from(stored: StoredSettings) -> Self {
        let proxy_rules = stored.proxy_rules.unwrap_or_else(|| {
            let target = stored.api_target.trim();
            if target.is_empty() {
                return Vec::new();
            }
            let path = match stored.api_path.trim() {
                "" => "/api/",
                path => path,
            };
            vec![ProxyRule {
                path: normalize_proxy_path(path).unwrap_or_else(|_| path.to_owned()),
                target: target.to_owned(),
                strip_prefix: target.ends_with('/')
                    || Url::parse(target).is_ok_and(|url| url.path() != "/"),
            }]
        });
        Self {
            port: stored.port,
            history: stored.history,
            lan_enabled: stored.lan_enabled,
            proxy_base: stored.proxy_base,
            proxy_rules,
            fallback_target: stored.fallback_target,
            snippet: stored.snippet,
        }
    }
}

impl Settings {
    pub fn normalize_proxies(&mut self) -> AppResult<()> {
        if let Some(base) = &mut self.proxy_base {
            let url = parse_target(base.trim(), false).map_err(|error| format!("后端地址：{error}"))?;
            *base = url[..Position::BeforePath].to_owned();
        }
        let mut paths = HashSet::new();
        for (index, rule) in self.proxy_rules.iter_mut().enumerate() {
            let number = index + 1;
            rule.path = normalize_proxy_path(&rule.path)
                .map_err(|error| format!("代理规则 {number}：{error}"))?;
            if !paths.insert(rule.path.clone()) {
                return Err(format!("代理规则 {number} 的匹配路径 {} 已存在。", rule.path));
            }
            rule.target = rule.target.trim().to_owned();
            parse_target(&rule.target, rule.strip_prefix)
                .map_err(|error| format!("代理规则 {number}：{error}"))?;
        }
        if let Some(target) = &mut self.fallback_target {
            *target = target.trim().to_owned();
            parse_target(target, false)
                .map_err(|error| format!("静态未命中转发：{error}"))?;
        }
        Ok(())
    }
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

fn normalize_proxy_path(value: &str) -> AppResult<String> {
    let path = value.trim();
    if path.is_empty() {
        return Err("请填写匹配路径，或使用下方的静态未命中转发。".into());
    }
    if path == "/"
        || path.contains("//")
        || path.split('/').any(|part| part == "." || part == "..")
        || !path.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
    {
        return Err("请输入有效的路径前缀，例如 /api/ 或 /service/v1/。".into());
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
                lan_enabled: false,
                proxy_base: None,
                proxy_rules: Vec::new(),
                fallback_target: None,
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
        let config = preview(&custom, "/__probe", "token", None).unwrap();
        assert!(config.contains("server_name crm.localhost;"));
        let legacy = site("");
        assert_eq!(site_host(&legacy), "site-00000000000000000000000000000000.localhost");
    }

    #[test]
    fn normalizes_shorthand_paths_without_defaulting_blank() {
        for path in ["api", "/api", "api/", "/api/"] {
            assert_eq!(normalize_proxy_path(path).unwrap(), "/api/");
        }
        assert_eq!(normalize_proxy_path(" service/v1.2 ").unwrap(), "/service/v1.2/");
        for path in ["", "  ", "/", "api//v1", "api/../v1", "./api", "https://example.com", "api?test", "api;"] {
            assert!(normalize_proxy_path(path).is_err(), "accepted {path}");
        }
    }

    #[test]
    fn migrates_legacy_targets_and_preserves_explicit_empty_rules() {
        let mut site = site("crm");
        for (target, strip_prefix, rewrite) in [
            ("http://127.0.0.1:6601", false, ""),
            ("http://127.0.0.1:6601/", true, r#"rewrite "^/api/(.*)$" "/$1" break;"#),
            ("http://127.0.0.1:6601/backend/", true, r#"rewrite "^/api/(.*)$" "/backend/$1" break;"#),
        ] {
            site.settings = serde_json::from_value(serde_json::json!({
                "port": 18081, "history": false, "snippet": "", "apiPath": "", "apiTarget": target,
            })).unwrap();
            let rule = &site.settings.proxy_rules[0];
            assert_eq!(rule.path, "/api/");
            assert_eq!(rule.strip_prefix, strip_prefix);
            let config = preview(&site, "/__probe", "token", None).unwrap();
            assert!(config.contains("location ^~ /api/ {"));
            assert!(config.contains("proxy_pass http://127.0.0.1:6601;"));
            if strip_prefix {
                assert!(config.contains(rewrite));
            } else {
                assert!(!config.contains("rewrite "));
            }
            let saved = serde_json::to_vec(&site.settings).unwrap();
            assert_eq!(serde_json::from_slice::<Settings>(&saved).unwrap(), site.settings);
        }
        for legacy_or_empty in [
            serde_json::json!({ "apiPath": "/api/", "apiTarget": "" }),
            serde_json::json!({ "apiPath": "/api/", "apiTarget": "http://localhost:3000", "proxyRules": [] }),
        ] {
            let mut fields = serde_json::json!({ "port": 18081, "history": false, "snippet": "" });
            fields.as_object_mut().unwrap().extend(legacy_or_empty.as_object().unwrap().clone());
            let settings: Settings = serde_json::from_value(fields).unwrap();
            assert!(settings.proxy_rules.is_empty());
            assert!(settings.fallback_target.is_none());
        }
    }

    #[test]
    fn renders_strip_keep_and_static_fallback_independently() {
        let mut site = site("crm");
        site.settings.proxy_rules = vec![
            ProxyRule { path: "service/v1.2".into(), target: "http://localhost:6601/backend/".into(), strip_prefix: true },
            ProxyRule { path: "video/media".into(), target: "http://localhost:6602/".into(), strip_prefix: false },
        ];
        site.settings.fallback_target = Some("http://localhost:6603".into());
        site.settings.history = true;
        let config = preview(&site, "/__probe", "token", None).unwrap();
        assert!(config.contains("location ^~ /service/v1.2/ {"));
        assert!(config.contains(r#"rewrite "^/service/v1\.2/(.*)$" "/backend/$1" break;"#));
        assert!(config.contains("proxy_pass http://127.0.0.1:6601;"));
        assert!(config.contains("location ^~ /video/media/ {"));
        assert!(config.contains("proxy_pass http://127.0.0.1:6602;"));
        assert!(config.contains("location @static_miss {"));
        assert!(config.contains("try_files $uri $uri/ @static_miss;"));
        assert!(config.contains("proxy_pass http://127.0.0.1:6603;"));
        assert!(config.contains("if ($localdevbridge_spa_navigation) { rewrite ^ /index.html last; }"));
        assert_eq!(config.matches("if ($localwebserver_origin_allowed = 0)").count(), 3);
        assert_eq!(config.matches("proxy_buffering off;").count(), 3);

        site.settings.proxy_rules.clear();
        site.settings.history = false;
        let config = preview(&site, "/__probe", "token", None).unwrap();
        assert!(!config.contains("/api/"));
        assert!(!config.contains("rewrite "));
        assert!(config.contains("set $localwebserver_origin_allowed 0;"));
    }

    #[test]
    fn rejects_duplicate_normalized_paths_and_invalid_keep_targets() {
        let mut site = site("crm");
        let rule = ProxyRule { path: "api".into(), target: "http://localhost:6601".into(), strip_prefix: false };
        site.settings.proxy_rules = vec![rule.clone(), ProxyRule { path: "/api/".into(), ..rule }];
        let error = preview(&site, "/__probe", "token", None).unwrap_err();
        assert!(error.contains("代理规则 2"));
        assert!(error.contains("已存在"));
        site.settings.proxy_rules.clear();
        for target in ["", "http://localhost:6601/backend/"] {
            site.settings.fallback_target = Some(target.into());
            assert!(preview(&site, "/__probe", "token", None).unwrap_err().contains("静态未命中转发"));
        }
    }

    #[test]
    fn caches_dns_per_site_host_and_port() {
        let mut site = site("crm");
        let id = site.id;
        site.settings.proxy_rules = vec![
            ProxyRule { path: "/api/".into(), target: "http://api.test:6601".into(), strip_prefix: false },
            ProxyRule { path: "/api/other/".into(), target: "http://api.test:6602".into(), strip_prefix: false },
            ProxyRule { path: "/video/".into(), target: "http://video.test:6601".into(), strip_prefix: false },
        ];
        site.settings.fallback_target = Some("http://api.test:6601".into());
        let previous = Upstreams::from([
            ((id, "api.test".into(), 6601), Some("127.0.0.2:6601".parse().unwrap())),
            ((id, "api.test".into(), 6602), Some("127.0.0.3:6602".parse().unwrap())),
            ((id, "video.test".into(), 6601), None),
        ]);
        let registry = Registry { sites: vec![site] };
        let (config, _, next) = render(&registry, "/__probe", Uuid::nil(), None, &previous, None, None).unwrap();
        assert_eq!(config.matches("proxy_pass http://127.0.0.2:6601;").count(), 2);
        assert!(config.contains("proxy_pass http://127.0.0.3:6602;"));
        assert_eq!(config.matches("return 502").count(), 1);
        assert_eq!(next, previous);
    }

    #[test]
    fn renders_lan_only_for_enabled_sharing_and_preserves_local_authority() {
        let mut sharing = site("sharing");
        sharing.settings.lan_enabled = true;
        sharing.settings.proxy_rules.push(ProxyRule {
            path: "/api/".into(),
            target: "http://127.0.0.1:6601".into(),
            strip_prefix: false,
        });
        let mut local = site("local");
        local.settings.port = 18082;
        let registry = Registry { sites: vec![sharing, local] };
        let network = Network::new(Ipv4Addr::new(192, 168, 2, 116), 25).unwrap();
        let (text, checks, _) = render(
            &registry, "/__probe", Uuid::nil(), Some(18401), &Upstreams::new(), None, Some(network),
        ).unwrap();
        assert!(text.contains("192.168.2.0/25 1;"));
        assert!(text.contains("listen 127.0.0.1:18081;"));
        assert!(text.contains("listen 192.168.2.116:18081;"));
        assert!(!text.contains("listen 192.168.2.116:18082;"));
        assert!(!text.contains("listen 192.168.2.116:18401;"));
        assert!(text.contains("if ($http_host != \"192.168.2.116:18081\") { return 421; }"));
        assert!(text.contains("^ http://192[.]168[.]2[.]116:18081/"));
        assert!(text.contains("if ($http_origin = \"http://192.168.2.116:18081\")"));
        assert_eq!(checks.len(), 4);
        let legacy: Settings = serde_json::from_str(r#"{"port":18081,"history":false,"snippet":""}"#).unwrap();
        assert!(!legacy.lan_enabled);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Registry {
    pub sites: Vec<Site>,
}

pub struct Route {
    pub address: SocketAddrV4,
    pub host: String,
    pub token: String,
}

pub type Upstreams = HashMap<(Uuid, String, u16), Option<SocketAddr>>;

struct Resolution<'a> {
    previous: &'a Upstreams,
    next: &'a mut Upstreams,
    refresh: bool,
}

impl Resolution<'_> {
    fn address(&mut self, id: Uuid, host: &str, port: u16) -> Option<SocketAddr> {
        let key = (id, host.to_owned(), port);
        let cached = self.previous.get(&key).copied();
        *self.next.entry(key).or_insert_with(|| match cached {
            Some(address) if !self.refresh => address,
            _ => resolve_first(host, port).or_else(|| cached.flatten()),
        })
    }
}

pub fn preview(site: &Site, probe_path: &str, signature: &str, lan: Option<Network>) -> AppResult<String> {
    let mut text = render_site(site, probe_path, signature, None, None)?;
    if let Some(network) = lan.filter(|_| site.settings.lan_enabled) {
        text.push('\n');
        text.push_str(&render_site(site, probe_path, signature, Some(network), None)?);
    }
    Ok(text)
}

fn render_site(
    site: &Site,
    probe_path: &str,
    signature: &str,
    lan: Option<Network>,
    mut resolution: Option<&mut Resolution<'_>>,
) -> AppResult<String> {
    let mut settings = site.settings.clone();
    if settings.port < 1024 {
        return Err("端口必须在 1024 到 65535 之间。".into());
    }
    settings.normalize_proxies()?;
    let extra = snippet(&settings.snippet)?;
    let host = lan.map_or_else(|| site_host(site), |network| network.ip.to_string());
    let listen = lan.map_or(Ipv4Addr::LOCALHOST, |network| network.ip);
    let port = settings.port;
    let mut conf = format!(
        "server {{\n    listen {listen}:{port};\n    server_name {host};\n    if ($http_host != \"{host}:{port}\") {{ return 421; }}\n    root sites/{}/{};\n    index index.html;\n\n",
        site.id, site.version
    );
    if lan.is_some() {
        conf.push_str("    if ($localdevbridge_lan_peer = 0) { return 403; }\n");
    }
    let origin = format!("http://{host}:{port}");
    if !settings.proxy_rules.is_empty() || settings.fallback_target.is_some() {
        writeln!(conf, "    set $localwebserver_origin_allowed 0;\n    if ($http_sec_fetch_site = same-origin) {{ set $localwebserver_origin_allowed 1; }}\n    if ($http_origin = \"{origin}\") {{ set $localwebserver_origin_allowed 1; }}").unwrap();
        if lan.is_some() {
            let referrer = origin.replace('.', "[.]");
            writeln!(conf, "    set $localdevbridge_lan_source \"$http_origin $http_referer\";\n    if ($localdevbridge_lan_source ~ \"^ {referrer}/\") {{ set $localwebserver_origin_allowed 1; }}").unwrap();
        }
        conf.push_str("    if ($http_sec_fetch_site ~ ^(same-site|cross-site)$) { set $localwebserver_origin_allowed 0; }\n\n");
    }
    for rule in &settings.proxy_rules {
        writeln!(conf, "    location ^~ {} {{", rule.path).unwrap();
        let url = parse_target(&rule.target, rule.strip_prefix)?;
        write_proxy(&mut conf, site.id, &origin, &url, rule.strip_prefix.then_some(rule.path.as_str()), resolution.as_deref_mut());
        conf.push_str("    }\n\n");
    }
    let fallback = if let Some(target) = &settings.fallback_target {
        conf.push_str("    location @static_miss {\n");
        if settings.history {
            conf.push_str("        if ($localdevbridge_spa_navigation) { rewrite ^ /index.html last; }\n");
        }
        let url = parse_target(target, false)?;
        write_proxy(&mut conf, site.id, &origin, &url, None, resolution.as_deref_mut());
        conf.push_str("    }\n\n");
        if settings.history {
            conf.push_str("    location = /index.html { try_files /index.html =404; }\n\n");
        }
        "@static_miss"
    } else if settings.history {
        "/index.html"
    } else {
        "=404"
    };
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

fn parse_target(target: &str, allow_path: bool) -> AppResult<Url> {
    let url = Url::parse(target).map_err(|_| "请填写有效的 HTTP 或 HTTPS 转发地址。")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.as_str().bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || b":/.-_[]%~".contains(&byte)
        })
    {
        return Err("转发地址仅支持 HTTP/HTTPS 主机、端口和路径。".into());
    }
    if !allow_path && url.path() != "/" {
        return Err("保留原路径时，转发地址只需填写到主机和端口。".into());
    }
    Ok(url)
}

fn write_proxy(
    conf: &mut String,
    id: Uuid,
    origin: &str,
    url: &Url,
    strip: Option<&str>,
    resolution: Option<&mut Resolution<'_>>,
) {
    conf.push_str("        if ($localwebserver_origin_allowed = 0) { return 403; }\n");
    let authority = &url[Position::BeforeHost..Position::AfterPort];
    let upstream_host = url.host_str().unwrap();
    let upstream_port = url.port_or_known_default().unwrap();
    let upstream_origin = &url[..Position::BeforePath];
    let endpoint = match (url.host(), resolution) {
        (Some(Host::Domain("localhost")), _) => Some(format!("{}://127.0.0.1:{upstream_port}", url.scheme())),
        (Some(Host::Domain(domain)), Some(resolution)) => resolution.address(id, domain, upstream_port)
            .map(|address| format!("{}://{address}", url.scheme())),
        _ => Some(upstream_origin.to_owned()),
    };
    let Some(endpoint) = endpoint else {
        conf.push_str("        return 502 \"Upstream DNS unavailable. Restart Nginx or save this site again after the hostname resolves.\";\n");
        return;
    };
    writeln!(conf, "        proxy_set_header Host \"{authority}\";\n        set $localdevbridge_proxy_origin $http_origin;\n        if ($http_origin = \"{origin}\") {{ set $localdevbridge_proxy_origin \"{upstream_origin}\"; }}\n        proxy_set_header Origin $localdevbridge_proxy_origin;").unwrap();
    conf.push_str("        proxy_http_version 1.1;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection $localdevbridge_proxy_connection;\n        proxy_buffering off;\n        proxy_read_timeout 1h;\n");
    if url.scheme() == "https" {
        writeln!(conf, "        proxy_ssl_server_name on;\n        proxy_ssl_name \"{upstream_host}\";\n        proxy_ssl_verify on;\n        proxy_ssl_trusted_certificate conf/cacert.pem;").unwrap();
    }
    if let Some(path) = strip {
        let pattern = path.replace('.', "\\.");
        let base = url.path().trim_end_matches('/');
        writeln!(conf, "        rewrite \"^{pattern}(.*)$\" \"{base}/$1\" break;").unwrap();
    }
    writeln!(conf, "        proxy_pass {endpoint};").unwrap();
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
    lan: Option<Network>,
) -> AppResult<(String, Vec<Route>, Upstreams)> {
    let mut content = String::from(
        "daemon off;\nworker_processes 1;\nworker_shutdown_timeout 2s;\nerror_log logs/error.log notice;\npid logs/nginx.pid;\nevents { worker_connections 256; }\nhttp {\n    include mime.types;\n    default_type application/octet-stream;\n    access_log off;\n    map $http_upgrade $localdevbridge_proxy_connection {\n        default upgrade;\n        '' close;\n    }\n    map \"$request_method:$http_sec_fetch_mode:$http_accept\" $localdevbridge_spa_navigation {\n        default 0;\n        \"~^(GET|HEAD):navigate:\" 1;\n        \"~*^(GET|HEAD)::.*text/html\" 1;\n    }\n",
    );
    let mut routes = Vec::new();
    let mut next = Upstreams::new();
    if let Some(network) = lan {
        writeln!(content, "    geo $localdevbridge_lan_peer {{\n        default 0;\n        {} 1;\n    }}", network.subnet()).unwrap();
    }
    if let Some(port) = control {
        let token = revision.to_string();
        writeln!(content, "server {{ listen 127.0.0.1:{port}; location = {probe_path} {{ return 200 \"{token}\"; }} location / {{ return 404; }} }}").unwrap();
        routes.push(Route { address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), host: "127.0.0.1".into(), token });
    }
    for site in registry.sites.iter().filter(|site| site.enabled) {
        let token = format!("{revision}:{}", site.id);
        let port = site.settings.port;
        let mut resolution = Resolution { previous, next: &mut next, refresh: refresh == Some(site.id) };
        content.push_str(&render_site(site, probe_path, &token, None, Some(&mut resolution))?);
        routes.push(Route { address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), host: site_host(site), token: token.clone() });
        if let Some(network) = lan.filter(|_| site.settings.lan_enabled) {
            content.push_str(&render_site(site, probe_path, &token, Some(network), Some(&mut resolution))?);
            routes.push(Route { address: SocketAddrV4::new(network.ip, port), host: network.ip.to_string(), token });
        }
    }
    content.push_str("}\n");
    Ok((content, routes, next))
}
