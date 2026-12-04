# Собирает веб-клиент и копирует статику на VPS.
# Контейнер монтирует ./static, поэтому без этого шага веб-версия остаётся старой.
param(
    [string]$Server = "root@31.76.61.9",
    [string]$Key = "$env:USERPROFILE\.ssh\mm_vps",
    [string]$RemoteDir = "/opt/mane-messenger/static"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$client = Join-Path $root "client"

Push-Location $client
try {
    npm run build
    if ($LASTEXITCODE -ne 0) { throw "npm run build failed" }
} finally {
    Pop-Location
}

$dist = Join-Path $client "dist"
scp -i $Key -o BatchMode=yes -r `
    (Join-Path $dist "assets") `
    (Join-Path $dist "index.html") `
    (Join-Path $dist "sw.js") `
    (Join-Path $dist "icons.svg") `
    (Join-Path $dist "favicon.png") `
    "${Server}:${RemoteDir}/"

if ($LASTEXITCODE -ne 0) { throw "scp failed" }
Write-Host "web static copied to ${Server}:${RemoteDir}"
