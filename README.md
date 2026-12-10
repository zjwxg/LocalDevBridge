# LocalDevBridge

**简体中文** · [English](README.en.md)

LocalDevBridge（本地联调桥）让后端开发者通过前端页面验证本机或局域网接口，前端仍可照常开发。工具内置 Nginx，导入前端构建好的 `dist` 后，会为页面提供本机访问地址，并按项目配置转发 API 请求。

- **前端日常开发**：继续用 Vite 等开发服务器和原有地址，热更新流程不变。
- **后端页面联调**：用 LocalDevBridge 打开已导入的 `dist`，API 请求经 Nginx 转发到后端。前端代码变更后需重新构建，再在站点菜单中选择 **更新 dist**。

`v0.1.5` 提供 **Windows x64**、**macOS Apple Silicon（arm64）** 和 **Linux x64** 安装包。此版本简化了 API 路径填写，并修复保存域名后站点卡片未及时刷新的问题。详见 [更新日志](.github/release-notes/v0.1.5.md)。

| 平台 | 推荐资产 | 其他资产 |
| --- | --- | --- |
| Windows x64 | `LocalDevBridge_<版本>_x64-setup.exe` | `LocalDevBridge_<版本>_x64_en-US.msi` |
| macOS Apple Silicon | `LocalDevBridge_<版本>_aarch64.dmg` | — |
| Linux x64 | `LocalDevBridge_<版本>_amd64.deb` | `LocalDevBridge_<版本>_amd64.AppImage` |

所有安装包均从 [GitHub Releases](https://github.com/zjwxg/LocalDevBridge/releases) 下载，并已内置对应平台的 Nginx。

## 快速开始

1. 从 [GitHub Releases](https://github.com/zjwxg/LocalDevBridge/releases) 下载对应平台的安装包并安装。安装包自带 Nginx。也可以[从源码构建](#从源码构建)。
2. 拿到前端提供的构建产物后，点击 **导入 dist** 选择目录，或直接将目录拖入窗口，然后为站点命名。选择的文件夹根部必须有 `index.html`。
3. 启动后端服务。在站点菜单打开 **配置 → 常用设置**，填写 **API 转发地址**，再点击 **保存并应用**。需要其他前缀时，可修改 **API 路径**。具体填写方式见 [API 转发](#api-转发)。
4. 点击 **启动 Nginx**，从站点卡片打开访问地址，在浏览器里操作页面并验证接口。每个站点都有独立的 `.localhost` 地址，仅供运行本工具的电脑访问。
5. 前端提供新的构建产物后，在站点菜单选择 **更新 dist**。更新会替换工具保存的文件副本，站点地址和配置保留。

站点菜单中的 **修改域名** 可以把 `http://site-<随机值>.localhost:<端口>/` 中的 `site-<随机值>` 改成容易记忆的名字，例如 `http://crm.localhost:18081/`。只需填写 `.localhost` 前面的部分；支持字母、数字和连字符，不能与已有站点重复。端口保持不变，旧地址会失效。

主窗口的服务按钮控制整个 Nginx 实例。站点卡片的 **启用 / 停用** 只影响该项目。关闭主窗口会将应用留在系统托盘，选择托盘菜单里的 **退出并停止 Nginx** 可结束服务。

主界面显示当前版本，启动时会检查 GitHub Releases，有新版时才显示 **更新**。也可以打开 **关于 → 检查更新** 手动检查。下载安装前会校验安装包签名，安装时会停止 Nginx 并重启应用。Windows 建议使用 NSIS 安装包，Linux 应用内更新面向 AppImage，deb 用户可通过安装包升级。

## 站点配置

打开站点菜单中的 **配置**，可以单独修改本地端口、History 路由回退、API 转发和自定义 Nginx 片段。保存前可预览该站点生成的 `server` 配置；应用会先用 Nginx 校验配置，再保存并在服务运行时重载。

- 使用 History 路由的单页应用可以开启 **History 路由回退**，让浏览器直接访问或刷新前端子页面时回退到 `index.html`。
- **自定义片段**支持 `gzip`、`expires`、`client_max_body_size` 和部分 `add_header` 指令，例如 `add_header X-Preview "local";`。

### API 转发

前端请求应使用站点同源的相对 URL，例如 `fetch('/api/users')`。在 **API 转发地址** 填入后端地址，**API 路径**留空时默认使用 `/api/`。请求路径以所配置的前缀开头时会命中代理。

后端和 LocalDevBridge 在同一台电脑时，填写后端实际监听的端口，例如 `http://127.0.0.1:3000`。后端在另一台电脑时，填写那台电脑的局域网 IP 和端口，例如 `http://192.168.1.116:9999`。后端需要监听局域网可达的地址，运行 LocalDevBridge 的电脑也需要能连通该端口。

通过相对路径访问同源站点通常可以避免浏览器直接跨域请求后端。若构建产物把 API 写成 `http://...` 这样的完整地址，请求会绕过 Nginx 代理，可能遇到 CORS 限制。请改成相对路径并重新构建，再更新站点。前端日常开发服务器使用自己的地址和代理设置。这里的 Nginx 代理用于通过 LocalDevBridge 打开的构建产物。

**API 转发地址**是否带路径或末尾 `/`，决定转发时如何处理 `/api/` 前缀。

| API 转发地址 | 请求 `/api/users` 实际转发到 |
| --- | --- |
| `http://127.0.0.1:3000` | `http://127.0.0.1:3000/api/users` |
| `http://192.168.1.116:9999` | `http://192.168.1.116:9999/api/users` |
| `http://192.168.1.116:9999/` | `http://192.168.1.116:9999/users` |
| `http://192.168.1.116:9999/v1/` | `http://192.168.1.116:9999/v1/users` |

**API 路径**可以填写 `api`、`/api` 或 `/api/`，保存时都会整理为 `/api/`。**API 转发地址**留空时关闭代理。上游只接受 HTTP 或 HTTPS 地址，可以包含端口和路径，不能带用户名、密码、查询参数或片段。

## 常见问题

| 现象 | 检查方式 |
| --- | --- |
| 导入时提示找不到入口 | 选择直接包含 `index.html` 的目录。输出目录也可以叫 `build` 或 `out`。 |
| 首页正常，刷新子页面后出现 404 | 检查站点是否开启 **History 路由回退**。如果 404 的是 JS 或 CSS 文件，检查前端打包时的资源基础路径。 |
| 页面正常，但 API 返回 502 | 检查目标服务是否可达、端口是否正确。使用域名的上游在切换 VPN 或 DNS 后，可以重新保存该站点配置来刷新解析。 |
| Nginx 提示端口被占用 | 在站点配置中换一个未占用的端口，并使用卡片更新后的访问地址。 |

Windows 优先把站点副本、配置和日志保存在安装目录下的 `data` 文件夹。安装位置不可写时，已有用户会继续使用原来的数据目录，全新安装会使用 `%LOCALAPPDATA%\com.localwebserver.desktop`。切换到可写的安装目录时，应用会复制原有数据并保留备份。macOS 和 Linux 默认使用各自的应用数据目录。

在 **关于 → 更改数据目录** 可查看当前路径，或将数据复制到所选位置的 `LocalDevBridge-data` 文件夹。请先停止 Nginx，切换后原目录会保留。排查 Nginx 启动和代理问题时，可查看当前数据目录下的 `logs/error.log`。

Windows 的 NSIS 安装包支持在卸载时勾选 **删除应用数据**，清理安装目录内由应用创建的 `data` 和该用户的默认应用数据。覆盖升级会保留数据。手动升级如果选择先卸载旧版，请保留应用数据。自选目录和迁移备份由用户管理，MSI 安装包也会保留站点目录。

## 从源码构建

从源码构建需要 Node.js 22.12 或更高版本，以及目标平台对应的 Rust 工具链和系统依赖。Windows 还需要 Microsoft C++ Build Tools（包含 **使用 C++ 的桌面开发** 工作负载）、Windows SDK 和 Edge WebView2 Runtime。可参阅 [Tauri  prerequisites](https://v2.tauri.app/start/prerequisites/)。本节以 Windows x64 为例。

在 Visual Studio 开发者 PowerShell 中，进入仓库根目录后运行以下命令。

```powershell
npm.cmd ci
.\scripts\prepare-windows.ps1
npm.cmd run tauri -- dev
```

准备脚本会下载并校验 Nginx 压缩包、准备 HTTPS 转发用的 CA 证书，并生成应用图标。脚本通过 Windows SDK 的 `mt.exe` 写入 UTF-8 应用清单。如果找不到 `mt.exe`，可以用 `-ManifestTool` 指定其路径。

完成依赖安装和资源准备后，运行打包命令。

```powershell
npm.cmd run tauri -- build
```

默认的 NSIS 安装包输出到 `src-tauri/target/release/bundle/nsis/`。仓库的 [release workflow](.github/workflows/release.yml) 会在推送 `v*` tag 时自动构建 Windows、macOS 和 Linux 安装包，并上传到对应版本的 GitHub Release。

## 项目结构

- [`src/`](src/) 包含 TypeScript 界面和样式，由 Vite 构建。
- [`src-tauri/src/`](src-tauri/src/) 包含 Tauri 桌面入口、站点数据管理、Nginx 配置生成和进程控制。
- [`scripts/prepare-windows.ps1`](scripts/prepare-windows.ps1) 准备 Windows 打包资源。
- [`scripts/prepare-nginx-unix.sh`](scripts/prepare-nginx-unix.sh) 准备 macOS 和 Linux 打包资源。
- [`.github/workflows/release.yml`](.github/workflows/release.yml) 构建并发布三个平台的安装包。

## 许可证

本项目目前尚未声明源码许可证。随包 Nginx 及其依赖的许可证位于安装目录的 `nginx/licenses/`。
