# Install iosforge on Windows 10/11 (using WSL 2 under the hood).
# Creates %LOCALAPPDATA%\iosforge\iosforge.cmd and adds it to your User PATH,
# so you can run `iosforge doctor`, `iosforge init`, `iosforge build`, and `iosforge sim hub`
# directly from PowerShell or Windows Terminal.
param(
    [string]$Distro = "Ubuntu-24.04",
    [string]$RepoUrl = "https://github.com/dekay7/iosforge.git"
)

$ErrorActionPreference = "Stop"

Write-Host "==> Checking WSL 2..." -ForegroundColor Cyan
if (-not (Get-Command wsl.exe -ErrorAction SilentlyContinue)) {
    Write-Error "WSL is not installed. Run 'wsl --install -d $Distro' in an elevated PowerShell, reboot, then re-run install.ps1."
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

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
if (Test-Path (Join-Path $scriptDir "install.sh")) {
    $wslPath = (wsl.exe -d $Distro wslpath -u ($scriptDir -replace '\\', '/')).Trim()
    Write-Host "==> Installing iosforge inside WSL ($Distro) from local checkout..." -ForegroundColor Cyan
    wsl.exe -d $Distro bash -lc "cd '$wslPath' && ./install.sh"
    if ($LASTEXITCODE -ne 0) { throw "Install inside WSL failed. See the message above (Rust and build-essential must be installed inside WSL)." }
} else {
    Write-Host "==> Installing iosforge inside WSL ($Distro) from $RepoUrl..." -ForegroundColor Cyan
    wsl.exe -d $Distro bash -lc "IOSFORGE_REPO_URL='$RepoUrl' bash -c 'tmp=\$(mktemp -d); trap \"rm -rf \$tmp\" EXIT; git clone --depth 1 \"$RepoUrl\" \"\$tmp/iosforge\" && \"\$tmp/iosforge/install.sh\"'"
    if ($LASTEXITCODE -ne 0) { throw "Install inside WSL failed. See the message above (Rust and build-essential must be installed inside WSL)." }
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
Write-Host "Next: open a new terminal and run 'iosforge doctor'"
