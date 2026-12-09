param([string]$ManifestTool = 'mt.exe')

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$tooling = Join-Path $project '.tooling'
$vendor = Join-Path $project 'src-tauri/vendor/nginx'
$icons = Join-Path $project 'src-tauri/icons'
New-Item -ItemType Directory -Force -Path $tooling, $vendor, "$vendor/conf", "$vendor/licenses", $icons | Out-Null

$version = '1.30.8'
$archive = Join-Path $tooling "nginx-$version.zip"
$expectedHash = 'CCD0C03FF665D4534E6595E455624EDEDC9EEB11A81A6A128920FCC928BE1151'
if (!(Test-Path -LiteralPath $archive)) {
    curl.exe -fLsS --retry 3 "https://nginx.org/download/nginx-$version.zip" -o $archive
    if ($LASTEXITCODE) { throw '无法下载 Windows Nginx。' }
}
if ((Get-FileHash -LiteralPath $archive).Hash -ne $expectedHash) {
    throw "Windows Nginx 压缩包校验失败：$archive"
}

Expand-Archive -LiteralPath $archive -DestinationPath $tooling -Force
$nginx = Join-Path $tooling "nginx-$version"
$manifestCompiler = Get-Command $ManifestTool -CommandType Application -ErrorAction SilentlyContinue
if (!$manifestCompiler) {
    throw '找不到 Windows SDK 的 mt.exe。请从 Visual Studio 开发者终端运行脚本，或使用 -ManifestTool 指定路径。'
}
$preparedNginx = Join-Path $tooling "nginx-$version-utf8.exe"
Copy-Item -LiteralPath "$nginx/nginx.exe" -Destination $preparedNginx -Force
$manifest = Join-Path $PSScriptRoot 'nginx-utf8.manifest'
& $manifestCompiler.Source -nologo -manifest $manifest "-outputresource:$preparedNginx;#1"
if ($LASTEXITCODE) { throw '无法为 Windows Nginx 写入 UTF-8 应用清单。' }
Copy-Item -LiteralPath $preparedNginx -Destination "$vendor/nginx.exe" -Force
Copy-Item -LiteralPath "$nginx/conf/mime.types" -Destination "$vendor/conf" -Force
foreach ($license in @('LICENSE', 'OpenSSL.LICENSE', 'PCRE.LICENCE', 'zlib.LICENSE')) {
    Copy-Item -LiteralPath "$nginx/docs/$license" -Destination "$vendor/licenses" -Force
}
$ca = Join-Path $tooling 'cacert.pem'
if (!(Test-Path -LiteralPath $ca)) {
    curl.exe -fLsS --retry 3 https://curl.se/ca/cacert.pem -o $ca
    if ($LASTEXITCODE) { throw '无法下载 HTTPS 转发需要的 CA 根证书。' }
}
if (!(Select-String -LiteralPath $ca -SimpleMatch '-----BEGIN CERTIFICATE-----' -Quiet)) {
    throw 'CA 根证书文件格式错误。'
}
Copy-Item -LiteralPath $ca -Destination "$vendor/conf/cacert.pem" -Force

Add-Type -AssemblyName System.Drawing
$bitmap = [System.Drawing.Bitmap]::new(256, 256)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$blue = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml('#2254DF'))
$light = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::White)
$green = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml('#80F1B5'))
$graphics.FillEllipse($blue, 10, 10, 236, 236)
$graphics.FillRectangle($light, 66, 82, 124, 42)
$graphics.FillRectangle($light, 66, 136, 124, 42)
$graphics.FillEllipse($green, 152, 93, 20, 20)
$graphics.FillEllipse($green, 152, 147, 20, 20)
$png = Join-Path $tooling 'icon-source.png'
$bitmap.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
$graphics.Dispose()
$bitmap.Dispose()
$blue.Dispose()
$light.Dispose()
$green.Dispose()

Push-Location $project
try {
    & npm.cmd run tauri -- icon $png --output $icons
    if ($LASTEXITCODE) { throw '无法生成桌面应用图标。' }
} finally {
    Pop-Location
}
