use crate::{
    config::{self, AppResult, Registry, Route, Upstreams},
    platform::{self, Process},
};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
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
    bound: Vec<u16>,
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
        }
        false
    }

    pub fn bound(&self, port: u16) -> bool {
        self.bound.contains(&port)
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
        let (text, _, _) = config::render(&registry, &self.probe_path, Uuid::new_v4(), None, &self.upstreams, None)?;
        self.test_text(&text)
    }

    pub fn start(&mut self, registry: &Registry) -> AppResult<()> {
        self.start_using(registry, &Upstreams::new())
    }

    fn start_using(&mut self, registry: &Registry, previous: &Upstreams) -> AppResult<()> {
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
        let (text, checks, upstreams) = config::render(registry, &self.probe_path, revision, Some(control), previous, None)?;
        check_free(registry.sites.iter().filter(|site| site.enabled).map(|site| site.settings.port))?;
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
        self.bound = registry.sites.iter().filter(|site| site.enabled)
            .map(|site| site.settings.port).collect();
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
        if !self.running() {
            let (text, _, _) = config::render(new, &self.probe_path, Uuid::new_v4(), None, &self.upstreams, refresh)?;
            self.test_text(&text)?;
            return persist();
        }
        if self.deployment_uncertain {
            return Err("无法确认当前 Nginx 配置，请先关闭服务再操作。".into());
        }
        let enabled = |registry: &Registry| -> Vec<u16> {
            registry.sites.iter().filter(|site| site.enabled).map(|site| site.settings.port).collect()
        };
        let next = enabled(new);
        check_free(next.iter().copied().filter(|port| !self.bound.contains(port)))?;
        let removed: Vec<u16> = self.bound.iter().copied().filter(|port| !next.contains(port)).collect();
        let (text, checks, upstreams) = config::render(new, &self.probe_path, Uuid::new_v4(), self.control, &self.upstreams, refresh)?;
        self.test_text(&text)?;
        atomic_write(&self.root.join(ACTIVE), text.as_bytes())?;
        let result = self.signal("reload")
            .and_then(|()| self.confirm(&checks, &removed))
            .and_then(|()| persist());
        if let Err(error) = result {
            if let Err(restore) = self.restore(old, new) {
                return Err(format!("{error}\n恢复上一版失败：{restore}"));
            }
            return Err(format!("{error}\n上一版配置仍有效。"));
        }
        self.bound = next;
        self.upstreams = upstreams;
        Ok(())
    }

    fn restore(&mut self, old: &Registry, attempted: &Registry) -> AppResult<()> {
        if !self.running() {
            return self.start_using(old, &self.upstreams.clone());
        }
        let result = (|| {
            let (text, checks, _) = config::render(old, &self.probe_path, Uuid::new_v4(), self.control, &self.upstreams, None)?;
            let removed: Vec<u16> = attempted.sites.iter()
                .filter(|site| site.enabled)
                .map(|site| site.settings.port)
                .chain(self.bound.iter().copied())
                .filter(|port| !checks.iter().any(|route| route.port == *port))
                .collect();
            atomic_write(&self.root.join(ACTIVE), text.as_bytes())?;
            self.signal("reload")?;
            self.confirm(&checks, &removed)
        })();
        if let Err(error) = result {
            self.deployment_uncertain = true;
            return Err(match self.stop() {
                Ok(()) => format!("{error}\nNginx 已停止。"),
                Err(stop) => format!("{error}\n无法确认 Nginx 已退出：{stop}"),
            });
        }
        self.bound = old.sites.iter().filter(|site| site.enabled)
            .map(|site| site.settings.port).collect();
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

    fn confirm(&mut self, expected: &[Route], removed: &[u16]) -> AppResult<()> {
        let deadline = Instant::now() + Duration::from_secs(6);
        while self.running() && Instant::now() < deadline {
            let confirmed = expected.iter().all(|route| {
                response(route.port, &route.host, &self.probe_path).is_some_and(|value| value == route.token)
            });
            let retired = if let Some(process) = &self.process {
                let mut released = true;
                for port in removed {
                    match process.owns_listener(*port) {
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

fn response(port: u16, host: &str, path: &str) -> Option<String> {
    let timeout = Duration::from_millis(160);
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut connection = TcpStream::connect_timeout(&address, timeout).ok()?;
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
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, Duration::from_millis(130)).is_err()
        && TcpListener::bind(address).is_ok()
}

fn check_free(ports: impl Iterator<Item = u16>) -> AppResult<()> {
    for port in ports {
        if !port_free(port) {
            return Err(format!("本地端口 {port} 已被占用，请在项目配置中更换端口。"));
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

pub fn atomic_write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let parent = path.parent().ok_or("无法确定数据目录。")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(display)?;
    temporary.write_all(bytes).map_err(display)?;
    temporary.as_file().sync_all().map_err(display)?;
    temporary.persist(path).map_err(display)?;
    Ok(())
}
