# LocalDevBridge

[简体中文](README.md) · **English**

LocalDevBridge lets backend developers test their APIs through the frontend in a browser while frontend developers keep working in their usual development environment. Import a built `dist` folder, and the bundled Nginx server serves it at a local URL and forwards API requests according to the site's settings. The backend can run on the same computer or on another computer on the local network.

- **Frontend development** continues on the existing development server, such as Vite, with hot reload.
- **Backend integration testing** uses the imported build. To test frontend changes, rebuild the frontend and select **更新 dist** (Update dist) in the site menu.

`v0.1.7` provides installers for **Windows x64**, **macOS Apple Silicon (arm64)**, and **Linux x64**. It automatically generates LAN URLs for sites that enable sharing. See the [release notes](.github/release-notes/v0.1.7.md).

| Platform | Recommended asset | Other assets |
| --- | --- | --- |
| Windows x64 | `LocalDevBridge_<version>_x64-setup.exe` | `LocalDevBridge_<version>_x64_en-US.msi` |
| macOS Apple Silicon | `LocalDevBridge_<version>_aarch64.dmg` | — |
| Linux x64 | `LocalDevBridge_<version>_amd64.deb` | `LocalDevBridge_<version>_amd64.AppImage` |

Download all installers from [GitHub Releases](https://github.com/zjwxg/LocalDevBridge/releases). Each package includes the bundled Nginx for its platform.

## Quick Start

The app's controls are labeled in Chinese. The steps below include the labels as they appear in the app.

1. Download the installer for your platform from [GitHub Releases](https://github.com/zjwxg/LocalDevBridge/releases) and install it. The installer includes Nginx. You can also [build from source](#build-from-source).
2. Select **导入 dist** (Import dist) or drag the build folder into the window, then name the site. The folder must contain `index.html` at its root.
3. Start the backend. Open **配置 → 常用设置** (Settings → General), enter the backend URL, and expand **路径规则** (Path rules) if needed. Select **保存并应用** (Save and apply). See [API Proxy](#api-proxy) for examples.
4. Select **启动 Nginx** (Start Nginx) and open the local URL on the site card. To share the site with a teammate, copy the LAN URL from the card. See [LAN access](#lan-access).
5. When you receive a new build, select **更新 dist** (Update dist) in the site menu. This replaces the managed copy and keeps the site URL and settings.

Use **修改域名** (Change host) in the site menu to replace `site-<random>` in `http://site-<random>.localhost:<port>/` with a memorable name, such as `http://crm.localhost:18081/`. Enter only the part before `.localhost`; letters, digits, and hyphens are allowed, and the name must be unique across sites. The port stays unchanged and the old address stops working.

The service button in the main window starts or stops Nginx for all sites. The **启用** (Enable) and **停用** (Disable) controls apply to the selected site. Closing the main window keeps the app running in the system tray. Select **退出并停止 Nginx** (Quit and stop Nginx) from the tray menu to exit and stop the service.

The main window shows the installed version. The app checks GitHub Releases on startup and shows **更新** (Update) when a newer version is available. Open **关于 → 检查更新** (About → Check for updates) for a manual check. The app verifies the download signature, stops Nginx before installation, and restarts afterwards. Use the NSIS installer for Windows in-app updates and AppImage for Linux in-app updates. Update deb installations using a package.

## Site Settings

Open **配置** (Settings) from a site's menu to set its local port, History fallback, API proxy, and custom Nginx directives. You can preview the generated `server` block before saving. The app validates the configuration with Nginx before saving it and reloads Nginx if the service is running.

- Enable **History 路由回退** (History fallback) for single-page apps that use history-based routing. Requests for client-side routes fall back to `index.html` when you open or refresh them directly.
- **自定义片段** (Custom directives) supports `gzip`, `expires`, `client_max_body_size`, and a subset of `add_header` directives, such as `add_header X-Preview "local";`.

### LAN access

Newly imported sites have **允许局域网访问** (Allow LAN access) enabled by default. For a site imported before the upgrade, enable it under **配置 → 常用设置** (Settings → General). LocalDevBridge selects an available Ethernet or Wi-Fi IPv4 address and displays a URL such as `http://192.168.1.20:18081/` on the site card. The site is also available through its `.localhost` URL. If the adapter's address changes, the app refreshes the Nginx listener and the card's URL.

Devices on the same subnet can access the site and its configured API and WebSocket routes. Share sites on trusted networks. If a device cannot connect, check that it is on the same subnet and that the host firewall allows the site's TCP port from that subnet. Turn off **允许局域网访问** (Allow LAN access) to restrict the site to the host computer.

### API Proxy

When upgrading from a version with a single proxy rule, existing rules migrate automatically and keep their original path handling.

Use a same-origin request path in the frontend, such as `fetch('/api/users')`. With only **后端地址** (Backend URL) filled in, requests that miss static files or directories are forwarded with their original paths and query parameters. For a static preview, leave both the backend URL and path rules empty.

For a backend on the same computer, use its listening port with a URL such as `http://127.0.0.1:3000`. For a backend on another computer, use that computer's LAN IP and port, such as `http://192.168.1.116:9999`. The backend must listen on an address reachable over the LAN, and the computer running LocalDevBridge must be able to reach that port.

Same-origin paths let the browser send requests to the site without making cross-origin requests to the backend. An absolute backend URL embedded in the build bypasses the proxy and may trigger CORS restrictions. To use the proxy, switch the frontend to same-origin request paths, rebuild, and update the site's `dist`. Your frontend development server uses its own URL and proxy settings.

To limit which requests are forwarded or change their paths, open **路径规则** (Path rules) and map the frontend prefix to the corresponding backend prefix. The longest matching prefix wins. Rules share the backend URL by default, and each rule can override it. With `http://127.0.0.1:3000` as the backend URL, use one of these mappings.

| Frontend path | Backend path | Where `/api/users` is forwarded |
| --- | --- | --- |
| `/api/` | Blank or `/api/` | `http://127.0.0.1:3000/api/users` |
| `/api/` | `/` | `http://127.0.0.1:3000/users` |
| `/api/` | `/v1/` | `http://127.0.0.1:3000/v1/users` |

With path rules, you can enable **未匹配的请求也转发** (Also forward unmatched requests). With History fallback also enabled, page navigations that miss both the rules and static files receive `index.html`, and the remaining requests go to the backend.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| Import reports a missing entry point | Select the folder that directly contains `index.html`. Build folders named `build` or `out` also work. |
| The home page loads, but refreshing a client-side route returns 404 | Check whether History fallback is enabled. If JavaScript or CSS requests return 404, check the asset base path used in the frontend build. |
| A LAN page loads but an API GET returns 403 | Make the same-origin request from the site page. Proxying plain HTTP LAN requests can require a same-origin `Referer`. Check the page or custom directives for `Referrer-Policy: no-referrer`. |
| The page loads, but API requests return 502 | Check that the upstream service is reachable and the port is correct. If the upstream uses a hostname, resave the site settings after changing VPN or DNS settings to refresh name resolution. |
| Nginx reports that a port is in use | Choose a free port in the site settings, then use the updated URL on the site card. |

On Windows, site copies, configuration, and logs are stored in `data` under the installation folder when writable. If the installation folder is read-only, the app continues to use the previous data directory or uses `%LOCALAPPDATA%\com.localwebserver.desktop` on a fresh install. When switching to a writable installation folder, the app copies the existing data and keeps a backup at the original location. macOS and Linux use their standard app data locations by default.

Open **关于 → 更改数据目录** (About → Change data directory) to see the active path or copy data to a `LocalDevBridge-data` folder at the selected location. Stop Nginx before switching. The original directory remains available as a backup. Check `logs/error.log` under the active directory when troubleshooting Nginx startup or proxy errors.

On Windows, select **Delete app data** in the NSIS uninstaller to remove the app-managed `data` directory and the current user's default app data. In-place upgrades preserve the data. If you choose to uninstall the old version first, keep the app data when prompted. Custom folders and migration backups remain under your control, and MSI uninstall also preserves the site directory.

## Build from Source

Building from source requires Node.js 22.12 or later, the Rust toolchain for the target platform, and platform-specific system dependencies. Windows also needs Microsoft C++ Build Tools with the **Desktop development with C++** workload, the Windows SDK, and the Edge WebView2 Runtime. See [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). This section uses Windows x64 as an example.

Open Developer PowerShell for Visual Studio and run these commands from the repository root.

```powershell
npm.cmd ci
.\scripts\prepare-windows.ps1
npm.cmd run tauri -- dev
```

The setup script downloads and verifies the Nginx archive, prepares CA certificates for HTTPS upstreams, and generates the app icons. It uses the Windows SDK's `mt.exe` to embed a UTF-8 application manifest. If the script cannot find `mt.exe`, pass its path with `-ManifestTool`.

Once the dependencies and resources are ready, build the installer.

```powershell
npm.cmd run tauri -- build
```

By default, the NSIS installer is written to `src-tauri/target/release/bundle/nsis/`. The [release workflow](.github/workflows/release.yml) automatically builds Windows, macOS, and Linux packages when a `v*` tag is pushed and uploads them to the matching GitHub Release.

## Project Structure

- [`src/`](src/) contains the TypeScript UI and styles, built with Vite.
- [`src-tauri/src/`](src-tauri/src/) contains the Tauri entry point, site data management, Nginx configuration generation, and process management.
- [`scripts/prepare-windows.ps1`](scripts/prepare-windows.ps1) prepares the Windows packaging resources.
- [`scripts/prepare-nginx-unix.sh`](scripts/prepare-nginx-unix.sh) prepares the macOS and Linux packaging resources.
- [`.github/workflows/release.yml`](.github/workflows/release.yml) builds and publishes installers for all three platforms.

## License

This project currently has no declared source code license. The licenses for the bundled Nginx distribution and its dependencies are in the `nginx/licenses/` folder under the installation directory.
