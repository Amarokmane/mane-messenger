# Очистка артефактов сборки. Не трогает data/, .env и исходники.
# Использование:
#   .\scripts\clean.ps1           # target + client/target + client/src-tauri/target
#   .\scripts\clean.ps1 -All      # ещё client/dist и client/node_modules
param(
    [switch]$All
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

if (Get-Process app -ErrorAction SilentlyContinue) {
    throw "Mane Messenger запущен. Закройте приложение перед очисткой target."
}

function Remove-BuildDir([string]$relative) {
    $path = Join-Path $root $relative
    if (-not (Test-Path $path)) {
        Write-Host "skip: $relative (нет)"
        return
    }
    # Страховка: удаляем только внутри папки проекта.
    $full = (Resolve-Path $path).Path
    if (-not $full.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Отказ: $full вне папки проекта"
    }
    Remove-Item $full -Recurse -Force
    Write-Host "removed: $relative"
}

$before = (Get-PSDrive ([System.IO.Path]::GetPathRoot($root).TrimEnd('\').TrimEnd(':'))).Free
Remove-BuildDir "target"
Remove-BuildDir "client\target"
Remove-BuildDir "client\src-tauri\target"

if ($All) {
    Remove-BuildDir "client\dist"
    Remove-BuildDir "client\node_modules"
}

$drive = (Get-PSDrive ([System.IO.Path]::GetPathRoot($root).TrimEnd('\').TrimEnd(':'))).Free
Write-Host ("Свободно: {0:N1} ГБ (было {1:N1} ГБ)" -f ($drive / 1GB), ($before / 1GB))
