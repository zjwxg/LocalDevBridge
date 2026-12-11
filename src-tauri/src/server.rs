use crate::{
    config::{self, AppResult, Registry, Route, Upstreams},
    lan::Network,
    platform::{self, Process},
};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const ACTIVE: &str = "conf/local.conf";
const CANDIDATE: &str = "conf/candidate.conf";

pub struct Server {
    root: PathBuf,
    executable: PathBuf,
    process: Option<Process>,
    control: Option<u16>,
    bound: Vec<SocketAddrV4>,
    lan: Option<Network>,
    upstreams: Upstreams,
    deployment_uncertain: bool,
    pub probe_path: String,
}

impl Server {
    pub fn new(root: PathBuf, resources: &Path) -> AppResult<Self> {
        for directory in ["conf", "logs", "sites", "temp"] {
            fs::create_dir_all(root.join(directory)).map_err(display)?;
        }
        for name in ["mime.types", "cacert.pem"] {
            let source = resources.join("conf").join(name);
            let bytes = fs::read(&source)
                .map_err(|error| format!("缺少 Nginx 资源 {}（{error}）", source.display()))?;
            atomic_write(&root.join("conf").join(name), &bytes)?;
        }
        let executable = resources.join(platform::NGINX);
        if !executable.is_file() {
            return Err(format!("找不到随包提供的 Nginx（{}）", executable.display()));
        }
        let version = checked(platform::command(&executable, &root).arg("-v"))?;
        #[cfg(windows)]
        if !version.lines().any(|line| line.trim() == "nginx version: nginx/1.30.8") {
            return Err(format!("随包提供的 Nginx 版本不匹配：{version}"));
        }
        Ok(Self {
            root,
            executable,
            process: None,
            control: None,
            bound: Vec::new(),
            lan: None,
            upstreams: Upstreams::new(),
            deployment_uncertain: false,
            probe_path: format!("/__localwebserver/{}", Uuid::new_v4()),
        })
    }

    fn command(&self, config: &str) -> Command {
        let mut command = platform::command(&self.executable, &self.root);
        command.args(["-p", "./", "-c", config]);
        command
    }

    pub fn running(&mut self) -> bool {
        if let Some(process) = &mut self.process {
            if process.running() {
                return true;
            }
            self.process.take();
            self.control = None;
            self.bound.clear();
            self.lan = None;
        }
        false
    }

    pub fn bound(&self, port: u16) -> bool {
        self.bound.contains(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
    }

    pub fn lan(&self) -> Option<Network> {
        self.lan
    }

    pub fn deployment_uncertain(&mut self) -> bool {
        self.running() && self.deployment_uncertain
    }

    fn test_text(&self, text: &str) -> AppResult<()> {
        atomic_write(&self.root.join(CANDIDATE), text.as_bytes())?;
        checked(self.command(CANDIDATE).arg("-t")).map(drop)
    }

    pub fn validate_site(&self, site: &config::Site) -> AppResult<()> {
        let mut site = site.clone();
        site.enabled = true;
        let registry = Registry { sites: vec![site] };
        let (text, _, _) = config::render(&registry, &self.probe_path, Uuid::new_v4(), None, &self.upstreams, None, self.lan)?;
        self.test_text(&text)
    }

    pub fn start(&mut self, registry: &Registry, lan: Option<Network>) -> AppResult<()> {
        match self.start_using(registry, &Upstreams::new(), lan) {
            Err(_) if lan.is_some() => self.start_using(registry, &Upstreams::new(), None),
            result => result,
        }
    }

    fn start_using(&mut self, registry: &Registry, previous: &Upstreams, lan: Option<Network>) -> AppResult<()> {
        if self.running() {
            return Ok(());
        }
        let control = loop {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(display)?;
            let port = socket.local_addr().map_err(display)?.port();
            if !registry.sites.iter().any(|site| site.settings.port == port) {
                break port;
            }
        };
        let revision = Uuid::new_v4();
        let (text, checks, upstreams) = config::render(registry, &self.probe_path, revision, Some(control), previous, None, lan)?;
        check_free(checks.iter().map(|route| route.address))?;
        self.test_text(&text)?;
        atomic_write(&self.root.join(ACTIVE), text.as_bytes())?;
        self.process = Some(Process::start(&self.executable, &self.root, ACTIVE).map_err(display)?);
        self.control = Some(control);
        if let Err(error) = self.confirm(&checks, &[]) {
            if let Some(process) = &mut self.process {
                let _ = process.terminate();
            }
            self.process.take();
            self.control = None;
            return Err(error);
        }
        self.bound = checks.iter().map(|route| route.address).collect();
        self.lan = lan;
        self.upstreams = upstreams;
        self.deployment_uncertain = false;
        Ok(())
    }

    pub fn stop(&mut self) -> AppResult<()> {
        if self.running() {
            if self.signal("quit").is_ok() {
                let deadline = Instant::now() + Duration::from_secs(4);
                while self.running() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(60));
                }
            }
            if self.running() {
                self.process.as_mut().ok_or("Nginx 进程状态丢失。")?
                    .terminate().map_err(display)?;
            }
            if self.running() {
                return Err("Nginx 进程尚未退出，服务仍在运行。".into());
            }
        }
        self.process.take();
        self.control = None;
        self.bound.clear();
        self.lan = None;
        self.upstreams.clear();
        self.deployment_uncertain = false;
        Ok(())
    }

    pub fn publish(
        &mut self,
        old: &Registry,
        new: &Registry,
        refresh: Option<Uuid>,
        persist: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<()> {
        self.publish_with_lan(old, new, refresh, self.lan, persist)
    }

    pub fn refresh_lan(&mut self, registry: &Registry, lan: Option<Network>) {
        if !self.running() || self.lan == lan {
            return;
        }
        if self.bound.iter().all(|address| address.ip().is_loopback())
            && !registry.sites.iter().any(|site| site.enabled && site.settings.lan_enabled)
        {
            self.lan = lan;
            return;
        }
        if self.publish_with_lan(registry, registry, None, lan, || Ok(())).is_err() {
            if self.running() && self.lan.is_some()
                && self.publish_with_lan(registry, registry, None, None, || Ok(())).is_err()
            {
                let _ = self.stop();
            }
            if !self.running() {
                let _ = self.start_using(registry, &self.upstreams.clone(), None);
            }
        }
    }

    fn publish_with_lan(
        &mut self,
        old: &Registry,
        new: &Registry,
        refresh: Option<Uuid>,
        lan: Option<Network>,
        persist: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<()> {
        if !self.running() {
            let (text, _, _) = config::render(new, &self.probe_path, Uuid::new_v4(), None, &self.upstreams, refresh, lan)?;
            self.test_text(&text)?;
            return persist();
        }
        if self.deployment_uncertain {
            return Err("无法确认当前 Nginx 配置，请先关闭服务再操作。".into());
        }
        let (text, checks, upstreams) = config::render(new, &self.probe_path, Uuid::new_v4(), self.control, &self.upstreams, refresh, lan)?;
        let next: Vec<_> = checks.iter().map(|route| route.address).collect();
        check_free(next.iter().copied().filter(|address| !self.bound.contains(address)))?;
        let removed: Vec<_> = self.bound.iter().copied().filter(|address| !next.contains(address)).collect();
        self.test_text(&text)?;
        atomic_write(&self.root.join(ACTIVE), text.as_bytes())?;
        let result = self.signal("reload")
            .and_then(|()| self.confirm(&checks, &removed))
            .and_then(|()| persist());
        if let Err(error) = result {
            if let Err(restore) = self.restore(old, &checks) {
                return Err(format!("{error}\n恢复上一版失败：{restore}"));
            }
            return Err(format!("{error}\n上一版配置仍有效。"));
        }
        self.bound = next;
        self.lan = lan;
        self.upstreams = upstreams;
        Ok(())
    }

    fn restore(&mut self, old: &Registry, attempted: &[Route]) -> AppResult<()> {
        let lan = self.lan;
        if !self.running() {
            return self.start_using(old, &self.upstreams.clone(), lan);
        }
        let result: AppResult<()> = (|| {
            let (text, checks, _) = config::render(old, &self.probe_path, Uuid::new_v4(), self.control, &self.upstreams, None, lan)?;
            let next: Vec<_> = checks.iter().map(|route| route.address).collect();
            let mut removed: Vec<_> = self.bound.iter().copied().filter(|address| !next.contains(address)).collect();
            for route in attempted {
                if !self.bound.contains(&route.address) && !next.contains(&route.address)
                    && response(route.address, &route.host, &self.probe_path).as_deref() == Some(route.token.as_str())
                {
                    removed.push(route.address);
                }
            }
            atomic_write(&self.root.join(ACTIVE), text.as_bytes())?;
            self.signal("reload")?;
            self.confirm(&checks, &removed)?;
            self.bound = next;
            Ok(())
        })();
        if let Err(error) = result {
            self.deployment_uncertain = true;
            return Err(match self.stop() {
                Ok(()) => format!("{error}\nNginx 已停止。"),
                Err(stop) => format!("{error}\n无法确认 Nginx 已退出：{stop}"),
            });
        }
        self.deployment_uncertain = false;
        Ok(())
    }

    fn signal(&self, action: &str) -> AppResult<()> {
        let process = self.process.as_ref().ok_or("Nginx 已退出。")?;
        let pid = fs::read_to_string(self.root.join("logs/nginx.pid")).map_err(display)?;
        if pid.trim().parse::<u32>().ok() != Some(process.id) {
            return Err("Nginx 进程标识不匹配。".into());
        }
        process.signal(action).map_err(display)
    }

    fn confirm(&mut self, expected: &[Route], removed: &[SocketAddrV4]) -> AppResult<()> {
        let deadline = Instant::now() + Duration::from_secs(6);
        while self.running() && Instant::now() < deadline {
            let confirmed = expected.iter().all(|route| {
                response(route.address, &route.host, &self.probe_path).is_some_and(|value| value == route.token)
            });
            let retired = if let Some(process) = &self.process {
                let mut released = true;
                for address in removed {
                    match process.owns_listener(*address) {
                        Ok(false) => {}
                        Ok(true) | Err(_) => {
                            released = false;
                            break;
                        }
                    }
                }
                released
            } else {
                false
            };
            if confirmed && retired {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(70));
        }
        let log = fs::read(self.root.join("logs/error.log")).unwrap_or_default();
        let tail: Vec<String> = String::from_utf8_lossy(&log)
            .lines()
            .rev()
            .take(6)
            .map(str::to_owned)
            .collect();
        Err(format!("Nginx 未确认应用配置。\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn response(address: SocketAddrV4, host: &str, path: &str) -> Option<String> {
    let timeout = Duration::from_millis(160);
    if !address.ip().is_loopback() && TcpListener::bind((*address.ip(), 0)).is_err() {
        return None;
    }
    let port = address.port();
    let mut connection = TcpStream::connect_timeout(&address.into(), timeout).ok()?;
    connection.set_read_timeout(Some(timeout)).ok()?;
    connection.set_write_timeout(Some(timeout)).ok()?;
    write!(connection, "GET {path} HTTP/1.0\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n").ok()?;
    let mut bytes = Vec::new();
    connection.take(8192).read_to_end(&mut bytes).ok()?;
    let response = String::from_utf8(bytes).ok()?;
    let (headers, body) = response.split_once("\r\n\r\n")?;
    headers.lines().next()?.contains(" 200 ").then(|| body.into())
}

pub fn port_free(port: u16) -> bool {
    address_free(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
}

pub fn address_free(address: SocketAddrV4) -> bool {
    TcpStream::connect_timeout(&address.into(), Duration::from_millis(130)).is_err()
        && TcpListener::bind(address).is_ok()
}

fn check_free(addresses: impl Iterator<Item = SocketAddrV4>) -> AppResult<()> {
    for address in addresses {
        if !address_free(address) {
            return Err(format!("无法监听 {address}，请检查地址和端口是否可用。"));
        }
    }
    Ok(())
}

fn checked(command: &mut Command) -> AppResult<String> {
    let mut stderr = tempfile::tempfile().map_err(display)?;
    let copy = stderr.try_clone().map_err(display)?;
    let mut process = command.stdin(Stdio::null()).stdout(Stdio::null())
        .stderr(Stdio::from(copy)).spawn().map_err(display)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = process.try_wait().map_err(display)? {
            use std::io::{Seek, SeekFrom};
            stderr.seek(SeekFrom::Start(0)).map_err(display)?;
            let mut output = Vec::new();
            stderr.take(32768).read_to_end(&mut output).map_err(display)?;
            let output = String::from_utf8_lossy(&output).trim().to_owned();
            return if status.success() { Ok(output) }
                else { Err(format!("Nginx 命令失败（{status}）\n{output}")) };
        }
        if Instant::now() >= deadline {
            let _ = process.kill();
            let _ = process.wait();
            return Err("Nginx 配置校验超时。".into());
        }
        thread::sleep(Duration::from_millis(45));
    }
}

pub fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::{ProxyRule, Settings, Site}, lan};
    use std::io::{BufRead, BufReader};

    fn get(address: SocketAddrV4, host: &str, path: &str, headers: &str) -> String {
        let mut connection = TcpStream::connect_timeout(&address.into(), Duration::from_secs(1)).unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(connection, "GET {path} HTTP/1.0\r\nHost: {host}\r\n{headers}Connection: close\r\n\r\n").unwrap();
        let mut response = String::new();
        connection.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    #[ignore = "requires the bundled Nginx and a connected LAN adapter"]
    fn serves_lan_and_reloads_to_loopback_on_network_loss() {
        let network = lan::detect().expect("connected LAN adapter");
        let root = tempfile::tempdir().unwrap();
        let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/nginx");
        let mut server = Server::new(root.path().to_path_buf(), &resources).unwrap();
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let backend_address = backend.local_addr().unwrap();
        let site = Site {
            id: Uuid::new_v4(), version: Uuid::new_v4(), name: "LAN test".into(),
            local_host: "lan-test".into(), enabled: true,
            settings: Settings {
                port, lan_enabled: true, history: true, proxy_base: None,
                proxy_rules: vec![ProxyRule {
                    path: "/api/".into(), target: format!("http://{backend_address}/"), strip_prefix: true,
                }],
                fallback_target: None, snippet: String::new(),
            },
        };
        let directory = root.path().join("sites").join(site.id.to_string()).join(site.version.to_string());
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("index.html"), "lan test page").unwrap();
        let registry = Registry { sites: vec![site] };
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let shared = SocketAddrV4::new(network.ip, port);
        let occupied = TcpListener::bind(shared).unwrap();
        server.start(&registry, Some(network)).unwrap();
        assert_eq!(server.lan(), None);
        drop(occupied);
        server.refresh_lan(&registry, Some(network));
        assert_eq!(server.lan(), Some(network));
        let local_host = format!("lan-test.localhost:{port}");
        assert!(get(local, &local_host, "/", "").ends_with("lan test page"));
        assert!(get(shared, &shared.to_string(), "/deep/link", "").ends_with("lan test page"));
        assert!(get(shared, &local_host, "/", "").starts_with("HTTP/1.1 421"));
        assert!(get(shared, &shared.to_string(), "/api/check", "Referer: http://example.invalid/\r\n").starts_with("HTTP/1.1 403"));
        assert!(get(shared, &shared.to_string(), "/api/check", "").starts_with("HTTP/1.1 403"));

        let upstream = thread::spawn(move || {
            let (mut stream, _) = backend.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut input = BufReader::new(&stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /check?probe=1 "));
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();

            let (mut stream, _) = backend.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut request = String::new();
            let mut input = BufReader::new(&stream);
            loop {
                let mut header = String::new();
                if input.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
                request.push_str(&header);
            }
            assert!(request.starts_with("GET /socket "));
            let headers = request.to_ascii_lowercase();
            assert!(headers.contains("upgrade: websocket\r\n"));
            assert!(headers.contains(&format!("origin: http://{backend_address}\r\n")));
            stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n").unwrap();
        });
        let result = get(shared, &shared.to_string(), "/api/check?probe=1", &format!("Referer: http://{shared}/\r\n"));
        assert!(result.starts_with("HTTP/1.1 200") && result.ends_with("ok"));
        let mut websocket = TcpStream::connect_timeout(&shared.into(), Duration::from_secs(2)).unwrap();
        websocket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(websocket, "GET /api/socket HTTP/1.1\r\nHost: {shared}\r\nOrigin: http://{shared}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
        let mut status = String::new();
        BufReader::new(websocket).read_line(&mut status).unwrap();
        assert!(status.starts_with("HTTP/1.1 101"));
        upstream.join().unwrap();

        server.refresh_lan(&registry, None);
        assert_eq!(server.lan(), None);
        assert!(get(local, &local_host, "/", "").ends_with("lan test page"));
        assert!(address_free(shared));
        server.refresh_lan(&registry, Some(network));
        assert_eq!(server.lan(), Some(network));
        assert!(get(shared, &shared.to_string(), "/", "").ends_with("lan test page"));

        let mut disabled = registry.clone();
        disabled.sites[0].settings.lan_enabled = false;
        assert!(server.publish(&registry, &disabled, None, || Err("保存失败".into())).is_err());
        assert!(get(shared, &shared.to_string(), "/", "").ends_with("lan test page"));
        server.publish(&registry, &disabled, None, || Ok(())).unwrap();
        assert!(address_free(shared));
        assert!(get(local, &local_host, "/", "").ends_with("lan test page"));
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let parent = path.parent().ok_or("无法确定数据目录。")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(display)?;
    temporary.write_all(bytes).map_err(display)?;
    temporary.as_file().sync_all().map_err(display)?;
    temporary.persist(path).map_err(display)?;
    Ok(())
}
