use crate::{
    config::{self, AppResult, Registry, Settings, Site},
    lan, platform,
    server::{atomic_write, display, port_free, Server},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    net::Ipv4Addr,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    running: bool,
    lan_ip: Option<Ipv4Addr>,
    sites: Vec<Site>,
    missing: Vec<Uuid>,
    accessible: Vec<Uuid>,
}

pub struct Manager {
    root: PathBuf,
    registry: Registry,
    server: Server,
}

impl Manager {
    pub fn new(root: PathBuf, resources: &Path) -> AppResult<Self> {
        let server = Server::new(root.clone(), resources)?;
        let registry: Registry = match fs::read(root.join("projects.json")) {
            Ok(bytes) => parse_registry(&bytes)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if has_site_content(&root.join("sites"))? {
                    return Err(format!("项目记录缺失。请恢复 {} 后重启，现有产物已保留。", root.join("projects.json").display()));
                }
                atomic_write(&root.join("projects.json"), br#"{"sites":[]}"#)?;
                Registry::default()
            }
            Err(error) => return Err(display(error)),
        };
        let manager = Self { root, registry, server };
        manager.clean_versions();
        Ok(manager)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn snapshot(&mut self) -> Snapshot {
        let running = self.server.running();
        Snapshot {
            running,
            lan_ip: self.server.lan().map(|network| network.ip),
            sites: self.registry.sites.clone(),
            missing: self.registry.sites.iter().filter(|site| !self.has_index(site)).map(|site| site.id).collect(),
            accessible: self.registry.sites.iter().filter(|site| {
                running && site.enabled && self.server.bound(site.settings.port) && self.has_index(site)
            }).map(|site| site.id).collect(),
        }
    }

    pub fn snapshot_running(&mut self) -> bool {
        self.server.running()
    }

    pub fn start(&mut self) -> AppResult<Snapshot> {
        self.server.start(&self.available(&self.registry), lan::detect())?;
        Ok(self.snapshot())
    }

    pub fn refresh_lan(&mut self, network: Option<lan::Network>) -> bool {
        if !self.server.running() || self.server.lan() == network {
            return false;
        }
        let previous = self.server.lan();
        self.server.refresh_lan(&self.available(&self.registry), network);
        !self.server.running() || self.server.lan() != previous
    }

    pub fn stop(&mut self) -> AppResult<Snapshot> {
        self.server.stop()?;
        Ok(self.snapshot())
    }

    pub fn shutdown(&mut self) -> AppResult<()> {
        self.server.stop()
    }

    pub fn url(&mut self, id: Uuid) -> AppResult<String> {
        if !self.server.running() {
            return Err("请先启动 Nginx。".into());
        }
        let site = find(&self.registry, id)?;
        if !site.enabled || !self.has_index(site) || !self.server.bound(site.settings.port) {
            return Err("站点尚不可访问。请确认已启用且 dist 已应用。".into());
        }
        let port = site.settings.port;
        Ok(format!("http://{}:{port}/", config::site_host(site)))
    }

    pub fn inspect(&self, directory: &Path) -> AppResult<u16> {
        self.inspect_source(directory)?;
        self.next_port()
    }

    pub fn inspect_update(&self, directory: &Path) -> AppResult<()> {
        self.inspect_source(directory)
    }

    fn inspect_source(&self, directory: &Path) -> AppResult<()> {
        validate_directory(directory)?;
        let directory = directory.canonicalize().map_err(display)?;
        let root = self.root.canonicalize().map_err(display)?;
        if directory.starts_with(&root) || root.starts_with(&directory) {
            return Err("请选择项目的 dist 文件夹。".into());
        }
        let index = fs::symlink_metadata(directory.join("index.html"))
            .map_err(|_| "目录根部缺少 index.html。请选择打包后的 dist 文件夹。")?;
        if !index.is_file() || platform::is_link(&index) {
            return Err("index.html 必须是普通文件。".into());
        }
        Ok(())
    }

    pub fn import(&mut self, directory: &Path, name: String, port: u16) -> AppResult<(Snapshot, Uuid)> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("请输入 1 到 80 个字符的项目名。".into());
        }
        if port < 1024
            || self.registry.sites.iter().any(|site| site.settings.port == port)
            || !port_free(port)
        {
            return Err(format!("预分配端口 {port} 已不可用，请重新选择文件夹。"));
        }
        let id = Uuid::new_v4();
        let version = Uuid::new_v4();
        let site = Site {
            id,
            name: name.into(),
            local_host: config::default_local_host(id),
            version,
            enabled: true,
            settings: Settings {
                port,
                history: false,
                lan_enabled: true,
                proxy_base: None,
                proxy_rules: Vec::new(),
                fallback_target: None,
                snippet: String::new(),
            },
        };
        let staged = self.stage(directory, id, version)?;
        let mut next = self.registry.clone();
        next.sites.push(site);
        let snapshot = self.commit_staged(next, staged)?;
        Ok((snapshot, id))
    }

    pub fn update(&mut self, id: Uuid, directory: &Path) -> AppResult<Snapshot> {
        let mut next = self.registry.clone();
        let site = find_mut(&mut next, id)?;
        site.version = Uuid::new_v4();
        let staged = self.stage(directory, id, site.version)?;
        self.commit_staged(next, staged)
    }

    fn commit_staged(&mut self, next: Registry, staged: PathBuf) -> AppResult<Snapshot> {
        let result = self.commit(next, None);
        if result.is_err() && !self.server.deployment_uncertain() {
            let _ = fs::remove_dir_all(staged);
        }
        result
    }

    pub fn enabled(&mut self, id: Uuid, enabled: bool) -> AppResult<Snapshot> {
        let mut next = self.registry.clone();
        let site = find_mut(&mut next, id)?;
        if enabled && !self.has_index(site) {
            return Err("项目产物缺失，请先更新 dist。".into());
        }
        site.enabled = enabled;
        self.commit(next, None)
    }

    pub fn rename_host(&mut self, id: Uuid, local_host: String) -> AppResult<Snapshot> {
        let normalized = config::normalize_local_host(&local_host)?;
        let mut next = self.registry.clone();
        let site = find_mut(&mut next, id)?;
        if normalized == config::normalize_local_host(&site.local_host).unwrap_or_else(|_| site.local_host.clone()) {
            return Ok(self.snapshot());
        }
        site.local_host = normalized;
        self.commit(next, None)
    }

    pub fn delete(&mut self, id: Uuid) -> AppResult<Snapshot> {
        find(&self.registry, id)?;
        let mut next = self.registry.clone();
        next.sites.retain(|site| site.id != id);
        let snapshot = self.commit(next, None)?;
        let _ = fs::remove_dir_all(self.root.join("sites").join(id.to_string()));
        Ok(snapshot)
    }

    pub fn preview(&self, id: Uuid, settings: Settings) -> AppResult<String> {
        let mut site = find(&self.registry, id)?.clone();
        site.settings = settings;
        config::preview(&site, &self.server.probe_path, "<当前版本标识>", lan::detect())
    }

    pub fn save(&mut self, id: Uuid, mut settings: Settings) -> AppResult<Snapshot> {
        let mut next = self.registry.clone();
        let site = find_mut(&mut next, id)?;
        if settings.port != site.settings.port && !port_free(settings.port) {
            return Err(format!("本地端口 {} 已被占用。", settings.port));
        }
        settings.normalize_proxies()?;
        site.settings = settings;
        self.server.validate_site(site)?;
        self.commit(next, Some(id))
    }

    fn commit(&mut self, next: Registry, refresh: Option<Uuid>) -> AppResult<Snapshot> {
        validate_keys(&next)?;
        let bytes = serde_json::to_vec_pretty(&next).map_err(display)?;
        let registry_file = self.root.join("projects.json");
        let candidate = self.available(&next);
        let previous = self.available(&self.registry);
        self.server.publish(&previous, &candidate, refresh, || {
            atomic_write(&registry_file, &bytes).map_err(|error| format!("保存项目记录失败：{error}"))
        })?;
        self.registry = next;
        Ok(self.snapshot())
    }

    fn stage(&self, directory: &Path, id: Uuid, version: Uuid) -> AppResult<PathBuf> {
        self.inspect_source(directory)?;
        let target = self.site_directory(id, version);
        fs::create_dir_all(&target).map_err(display)?;
        if let Err(error) = copy_tree(directory, &target) {
            let _ = fs::remove_dir_all(&target);
            return Err(error);
        }
        if !target.join("index.html").is_file() {
            let _ = fs::remove_dir_all(&target);
            return Err("导入时找不到 index.html，请重新打包后再试。".into());
        }
        Ok(target)
    }

    fn site_directory(&self, id: Uuid, version: Uuid) -> PathBuf {
        self.root.join("sites").join(id.to_string()).join(version.to_string())
    }

    fn next_port(&self) -> AppResult<u16> {
        (18081..=19080)
            .find(|port| {
                !self.registry.sites.iter().any(|site| site.settings.port == *port) && port_free(*port)
            })
            .ok_or_else(|| "无法自动分配本地端口。".into())
    }

    fn has_index(&self, site: &Site) -> bool {
        let directory = self.site_directory(site.id, site.version);
        validate_directory(&directory).is_ok()
            && fs::symlink_metadata(directory.join("index.html"))
                .is_ok_and(|metadata| metadata.is_file() && !platform::is_link(&metadata))
    }

    fn available(&self, registry: &Registry) -> Registry {
        Registry { sites: registry.sites.iter().filter(|site| self.has_index(site)).cloned().collect() }
    }

    fn clean_versions(&self) {
        let Ok(directories) = fs::read_dir(self.root.join("sites")) else { return };
        for directory in directories.flatten() {
            let Ok(id) = Uuid::parse_str(&directory.file_name().to_string_lossy()) else { continue };
            let path = directory.path();
            if validate_directory(&path).is_err() { continue; }
            let Ok(versions) = fs::read_dir(&path) else { continue };
            for version_dir in versions.flatten() {
                let Ok(version) = Uuid::parse_str(&version_dir.file_name().to_string_lossy()) else { continue };
                if !self.registry.sites.iter().any(|site| site.id == id && site.version == version)
                    && validate_directory(&version_dir.path()).is_ok()
                {
                    let _ = fs::remove_dir_all(version_dir.path());
                }
            }
            let _ = fs::remove_dir(path);
        }
    }
}

fn find(registry: &Registry, id: Uuid) -> AppResult<&Site> {
    registry.sites.iter().find(|site| site.id == id).ok_or_else(|| "项目已不存在。".into())
}

fn find_mut(registry: &mut Registry, id: Uuid) -> AppResult<&mut Site> {
    registry.sites.iter_mut().find(|site| site.id == id).ok_or_else(|| "项目已不存在。".into())
}

pub(crate) fn parse_registry(bytes: &[u8]) -> AppResult<Registry> {
    let registry = serde_json::from_slice(bytes).map_err(|error| format!("无法读取站点列表：{error}"))?;
    validate_keys(&registry)?;
    Ok(registry)
}

fn validate_keys(registry: &Registry) -> AppResult<()> {
    let mut ports = HashSet::new();
    let mut ids = HashSet::new();
    let mut hosts = HashSet::new();
    for site in &registry.sites {
        if !ports.insert(site.settings.port) {
            return Err(format!("本地端口 {} 已分配给另一个项目。", site.settings.port));
        }
        if !ids.insert(site.id) {
            return Err("站点记录包含重复的项目编号。".into());
        }
        let host = config::site_host(site);
        let prefix = host.strip_suffix(".localhost").unwrap_or_default();
        if config::normalize_local_host(prefix).is_err() {
            return Err(format!("项目 {} 的本地域名无效。", site.name));
        }
        if !hosts.insert(host.to_ascii_lowercase()) {
            return Err(format!("本地域名 {} 已分配给另一个项目。", host));
        }
    }
    Ok(())
}

fn validate_directory(directory: &Path) -> AppResult<()> {
    let metadata = fs::symlink_metadata(directory).map_err(display)?;
    if metadata.is_dir() && !platform::is_link(&metadata) {
        Ok(())
    } else {
        Err("请选择普通文件夹。导入不支持符号链接和目录联接。".into())
    }
}

pub(crate) fn has_site_content(directory: &Path) -> AppResult<bool> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(display(error)),
    };
    validate_directory(directory)?;
    for item in entries {
        let path = item.map_err(display)?.path();
        let metadata = fs::symlink_metadata(&path).map_err(display)?;
        if platform::is_link(&metadata) || !metadata.is_dir() || has_site_content(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn copy_tree(directory: &Path, target: &Path) -> AppResult<()> {
    validate_directory(directory)?;
    for item in fs::read_dir(directory).map_err(display)? {
        let item = item.map_err(display)?;
        let source = item.path();
        let target = target.join(item.file_name());
        let metadata = fs::symlink_metadata(&source).map_err(display)?;
        if platform::is_link(&metadata) {
            return Err(format!("无法导入链接：{}", source.display()));
        }
        if metadata.is_dir() {
            fs::create_dir(&target).map_err(display)?;
            copy_tree(&source, &target)?;
        } else if metadata.is_file() {
            fs::copy(&source, &target).map_err(display)?;
        } else {
            return Err(format!("无法导入此文件：{}", source.display()));
        }
    }
    Ok(())
}
