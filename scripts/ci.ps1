# Local CI for daemon-holographic — mirrors .github/workflows/ci.yml.
# GitHub runners have limits (queued minutes, concurrency, cold caches), so
# this is the primary check loop; run it before pushing.
#
# Usage: powershell -NoProfile -File scripts\ci.ps1

$ErrorActionPreference = "Stop"
$env:RUSTUP_HOME = "C:\Users\haxxor\prog\tools\rust\rustup"
$env:CARGO_HOME = "C:\Users\haxxor\prog\tools\rust\cargo"
# gcc/ld for the gnu toolchain (see %CARGO_HOME%\config.toml linker overrides)
$env:Path = "C:\Users\haxxor\prog\tools\mingw\mingw64\bin;" + $env:Path
Set-Location (Join-Path $PSScriptRoot "..")
$cargo = "$env:CARGO_HOME\bin\cargo.exe"

& $cargo fmt --check
if ($LASTEXITCODE -ne 0) { exit 1 }

& $cargo clippy --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { exit 1 }

& $cargo build --release
if ($LASTEXITCODE -ne 0) { exit 1 }

$env:HOLO_TEST_EMBED = "1"
& $cargo test
if ($LASTEXITCODE -ne 0) { exit 1 }

Write-Host "CI OK"