# Install iosforge on Windows 10/11 (using WSL 2 under the hood).
#
# One-line install from PowerShell:
#   irm https://raw.githubusercontent.com/dekay7/iosforge/main/install.ps1 | iex
#
# Creates %LOCALAPPDATA%\iosforge\iosforge.cmd and adds it to your User PATH,
# so you can run `iosforge doctor`, `iosforge ui`, `iosforge init`, and `iosforge build`
# directly from PowerShell or Windows Terminal.
param(
    [string]$Distro = "Ubuntu-24.04",
    [string]$Repo = "dekay7/iosforge",
    [string]$Version = "latest"
)

$ErrorActionPreference = "Stop"

Write-Host "==> Checking WSL 2..." -ForegroundColor Cyan
if (-not (Get-Command wsl.exe -ErrorAction SilentlyContinue)) {
    Write-Error "WSL is not installed. Run 'wsl --install -d $Distro' in an elevated PowerShell, reboot, then re-run this installer."
    exit 1
}

$distros = (wsl.exe -l -q 2>$null) -replace "`0", "" | Where-Object { $_.Trim() -ne "" }
if (-not ($distros -contains $Distro)) {
    if ($distros.Count -gt 0) {
        $Distro = $distros[0].Trim()
        Write-Host "==> Using existing WSL distro: $Distro" -ForegroundColor Cyan
    } else {
        Write-Host "==> Installing WSL distro $Distro (this may prompt for a Linux username/password)..." -ForegroundColor Cyan
        wsl.exe --install -d $Distro
    }
}

$scriptPath = $MyInvocation.MyCommand.Path
$scriptDir = if ($scriptPath) { Split-Path -Parent $scriptPath } else { "" }

if ($scriptDir -and (Test-Path (Join-Path $scriptDir "install.sh")) -and (Test-Path (Join-Path $scriptDir "Cargo.toml"))) {
    $wslPath = (wsl.exe -d $Distro wslpath -u ($scriptDir -replace '\\', '/')).Trim()
    Write-Host "==> Installing iosforge inside WSL ($Distro) from local checkout..." -ForegroundColor Cyan
    wsl.exe -d $Distro sh -lc "cd '$wslPath' && ./install.sh"
    if ($LASTEXITCODE -ne 0) { throw "Install inside WSL failed. See the message above." }
} else {
    $installUrl = "https://raw.githubusercontent.com/$Repo/main/install.sh"
    Write-Host "==> Installing iosforge inside WSL ($Distro)..." -ForegroundColor Cyan
    wsl.exe -d $Distro sh -lc "curl -fsSL '$installUrl' | IOSFORGE_REPO='$Repo' IOSFORGE_VERSION='$Version' sh"
    if ($LASTEXITCODE -ne 0) { throw "Install inside WSL failed. See the message above." }
}

$targetDir = Join-Path $env:LOCALAPPDATA "iosforge"
New-Item -ItemType Directory -Force -Path $targetDir | Out-Null

$cmdPath = Join-Path $targetDir "iosforge.cmd"
$cmdContent = @"
@echo off
setlocal
wsl.exe -d $Distro -- sh -c "exec \"`$HOME/.local/bin/iosforge\" \"`$@\"" _ %*
exit /b %ERRORLEVEL%
"@
Set-Content -Path $cmdPath -Value $cmdContent -Encoding ASCII

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not $userPath) { $userPath = "" }
if ($userPath.Split(";") -notcontains $targetDir) {
    $newPath = if ($userPath) { "$userPath;$targetDir" } else { $targetDir }
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
    Write-Host "==> Added $targetDir to your User PATH (restart your terminal to pick it up)." -ForegroundColor Green
}

Write-Host ""
Write-Host "Installed Windows wrapper -> $cmdPath" -ForegroundColor Green
Write-Host "Next: open a new terminal and run 'iosforge doctor', then 'iosforge ui'."
