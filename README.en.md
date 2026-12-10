# LocalDevBridge

[简体中文](README.md) · **English**

LocalDevBridge lets backend developers test their APIs through the frontend in a browser while frontend developers keep working in their usual development environment. Import a built `dist` folder, and the bundled Nginx server serves it at a local URL and forwards API requests according to the site's settings. The backend can run on the same computer or on another computer on the local network.

- **Frontend development** continues on the existing development server, such as Vite, with hot reload.
- **Backend integration testing** uses the imported build. To test frontend changes, rebuild the frontend and select **更新 dist** (Update dist) in the site menu.

`v0.1.3` provides installers for **Windows x64**, **macOS Apple Silicon (arm64)**, and **Linux x64**, with in-app updates added. Windows 10 22H2 has been verified at runtime. The macOS and Linux packages pass CI builds but have not yet been manually verified at runtime.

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
3. Start the backend. In the site menu, open **配置 → 常用设置** (Settings → General), fill in **API 路径** (API path) and **API 转发地址** (API upstream URL), then select **保存并应用** (Save and apply). See [API Proxy](#api-proxy) for examples.
4. Select **启动 Nginx** (Start Nginx), then open the URL on the site card and test the API by using the page in your browser. Each site has its own `.localhost` URL, accessible only from the computer running LocalDevBridge.
5. When you receive a new build, select **更新 dist** (Update dist) in the site menu. This replaces the managed copy and keeps the site URL and settings.

Use **修改域名** (Change host) in the site menu to replace `site-<random>` in `http://site-<random>.localhost:<port>/` with a memorable name, such as `http://crm.localhost:18081/`. Enter only the part before `.localhost`; letters, digits, and hyphens are allowed, and the name must be unique across sites. The port stays unchanged and the old address stops working.

The service button in the main window starts or stops Nginx for all sites. The **启用** (Enable) and **停用** (Disable) controls apply to the selected site. Closing the main window keeps the app running in the system tray. Select **退出并停止 Nginx** (Quit and stop Nginx) from the tray menu to exit and stop the service.

Use **检查更新** (Check for updates) to check GitHub Releases for a newer version and verify the update package signature after downloading. On Windows, use the NSIS installer for in-app updates. On Linux, in-app updates target AppImage; update deb installations using a package. Nginx stops before installation and the app restarts afterwards. The update flow has not yet been verified across installed versions.

## Site Settings

Open **配置** (Settings) from a site's menu to set its local port, History fallback, API proxy, and custom Nginx directives. You can preview the generated `server` block before saving. The app validates the configuration with Nginx before saving it and reloads Nginx if the service is running.

- Enable **History 路由回退** (History fallback) for single-page apps that use history-based routing. Requests for client-side routes fall back to `index.html` when you open or refresh them directly.
- **自定义片段** (Custom directives) supports `gzip`, `expires`, `client_max_body_size`, and a subset of `add_header` directives, such as `add_header X-Preview "local";`.

### API Proxy

Use a same-origin request path in the frontend, such as `fetch('/api/users')`. In the site settings, set **API 路径** (API path) to `/api/` and enter the backend URL in **API 转发地址** (API upstream URL). The proxy handles requests whose paths start with the configured prefix.

For a backend on the same computer, use its listening port with a URL such as `http://127.0.0.1:3000`. For a backend on another computer, use that computer's LAN IP and port, such as `http://192.168.1.116:9999`. The backend must listen on an address reachable over the LAN, and the computer running LocalDevBridge must be able to reach that port.

Same-origin paths let the browser send requests to the site without making cross-origin requests to the backend. An absolute backend URL embedded in the build bypasses the proxy and may trigger CORS restrictions. To use the proxy, switch the frontend to same-origin request paths, rebuild, and update the site's `dist`. Your frontend development server uses its own URL and proxy settings.

A path or trailing slash in the upstream URL determines how the proxy handles the `/api/` prefix.

| API upstream URL | Where `/api/users` is forwarded |
| --- | --- |
| `http://127.0.0.1:3000` | `http://127.0.0.1:3000/api/users` |
| `http://192.168.1.116:9999` | `http://192.168.1.116:9999/api/users` |
| `http://192.168.1.116:9999/` | `http://192.168.1.116:9999/users` |
| `http://192.168.1.116:9999/v1/` | `http://192.168.1.116:9999/v1/users` |

Start and end the API path with `/`. Leave the API upstream URL blank to disable proxying. The upstream URL accepts HTTP or HTTPS with an optional port and path. It excludes usernames, passwords, query strings, and fragments.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| Import reports a missing entry point | Select the folder that directly contains `index.html`. Build folders named `build` or `out` also work. |
| The home page loads, but refreshing a client-side route returns 404 | Check whether History fallback is enabled. If JavaScript or CSS requests return 404, check the asset base path used in the frontend build. |
| The page loads, but API requests return 502 | Check that the upstream service is reachable and the port is correct. If the upstream uses a hostname, resave the site settings after changing VPN or DNS settings to refresh name resolution. |
| Nginx reports that a port is in use | Choose a free port in the site settings, then use the updated URL on the site card. |

Site copies, configuration, and logs are stored in `com.localwebserver.desktop` under the application data directory: `%LOCALAPPDATA%\com.localwebserver.desktop` on Windows, `~/Library/Application Support/com.localwebserver.desktop` on macOS, and `~/.local/share/com.localwebserver.desktop` on Linux. Check `logs/error.log` in that folder when troubleshooting Nginx startup or proxy errors.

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
