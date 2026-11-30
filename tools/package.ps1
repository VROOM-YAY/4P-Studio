# Builds everything for 4P Studio and refreshes the installed copy. Run through update.bat.
#
#   update.bat     build app + installer into dist\, then update the installed copy
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Step($n, $text) { Write-Host ""; Write-Host "[$n/6] $text" -ForegroundColor Cyan }
function Fail($text) { Write-Host ""; Write-Host "FAILED: $text" -ForegroundColor Red; exit 1 }

$target = 'x86_64-pc-windows-gnu'
$relDir = Join-Path $root "target\$target\release"
$dist = Join-Path $root 'dist'
$appOut = Join-Path $dist '4P Studio.exe'
$setupOut = Join-Path $dist '4P Studio Setup.exe'
$iconTool = Join-Path $root 'tools\icon.ps1'

# ---------------------------------------------------------------- 1. toolchain
Step 1 'Checking build tools'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Fail 'Rust (cargo) was not found. Install it from https://rustup.rs and run this again.'
}
$binDir = Join-Path $root '.cargo\bin'
foreach ($f in 'dlltool.exe', 'gcc-ld\ld.exe', 'gcc-ld\ld.lld.exe') {
    if (-not (Test-Path (Join-Path $binDir $f))) { Fail "Missing linker helper .cargo\bin\$f (see docs\toolchain-report.md)." }
}
# The linker helper paths must be absolute, so rewrite them for wherever this folder lives now.
$fwd = $binDir.Replace([char]92, [char]47)
$config = @"
[build]
target = "$target"

[target.$target]
rustflags = [
    "-C", "dlltool=$fwd/dlltool.exe",
    "-C", "link-arg=-B$fwd/gcc-ld/",
]
"@
$configPath = Join-Path $root '.cargo\config.toml'
$current = if (Test-Path $configPath) { [IO.File]::ReadAllText($configPath) } else { '' }
if ($current.Trim() -ne $config.Trim()) {
    [IO.File]::WriteAllText($configPath, $config + "`n", (New-Object Text.UTF8Encoding($false)))
    Write-Host '  build config updated for this folder location'
}

# ---------------------------------------------------------------- 2. icon
Step 2 'Preparing icon'
if (-not (Test-Path (Join-Path $root 'assets\icon.ico')) -or -not (Test-Path (Join-Path $root 'assets\icon.png'))) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File $iconTool -Make
    if ($LASTEXITCODE -ne 0) { Fail 'Could not generate the icon.' }
} else {
    Write-Host '  using assets\icon.png + assets\icon.ico'
}

# ---------------------------------------------------------------- 3. app
Step 3 'Building 4P Studio (release)'
& cargo build --release -p daw-app
if ($LASTEXITCODE -ne 0) { Fail 'The app did not compile (see the errors above).' }

New-Item -ItemType Directory -Force $dist | Out-Null
try { Copy-Item (Join-Path $relDir 'fourp-studio.exe') $appOut -Force }
catch { Fail "Could not overwrite dist\4P Studio.exe - is it running? Close it and run this again." }
& powershell -NoProfile -ExecutionPolicy Bypass -File $iconTool -Embed $appOut
if ($LASTEXITCODE -ne 0) { Fail 'Could not embed the icon into the app.' }

# ---------------------------------------------------------------- 4. installer
Step 4 'Building setup / uninstaller'
$env:FOURP_PAYLOAD = $appOut
& cargo build --release -p studio-setup
if ($LASTEXITCODE -ne 0) { Fail 'The installer did not compile (see the errors above).' }
Copy-Item (Join-Path $relDir 'fourp-studio-setup.exe') $setupOut -Force
& powershell -NoProfile -ExecutionPolicy Bypass -File $iconTool -Embed $setupOut
if ($LASTEXITCODE -ne 0) { Fail 'Could not embed the icon into the installer.' }
# The installer used to be called 4P-Studio-Setup.exe; do not leave a stale copy behind.
$oldSetup = Join-Path $dist '4P-Studio-Setup.exe'
if (Test-Path $oldSetup) { Remove-Item $oldSetup -Force }

# ---------------------------------------------------------------- 5. update installed copy
Step 5 'Updating the installed copy'
$proc = Start-Process -FilePath $setupOut -ArgumentList '--update' -Wait -PassThru
switch ($proc.ExitCode) {
    0 { Write-Host '  installed copy updated' -ForegroundColor Green }
    2 { Write-Host '  4P Studio is not installed yet - run "dist\4P Studio Setup.exe" once to install it' -ForegroundColor Yellow }
    default { Write-Host '  could NOT update the installed copy - close 4P Studio and run update.bat again' -ForegroundColor Red }
}

# ---------------------------------------------------------------- 6. summary
Step 6 'Done'
'{0,-28} {1,8:N1} MB' -f 'dist\4P Studio.exe', ((Get-Item $appOut).Length / 1MB) | Write-Host
'{0,-28} {1,8:N1} MB' -f 'dist\4P Studio Setup.exe', ((Get-Item $setupOut).Length / 1MB) | Write-Host
if ($proc.ExitCode -ne 0 -and $proc.ExitCode -ne 2) { exit 1 }
