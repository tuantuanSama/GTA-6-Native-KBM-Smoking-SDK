param(
    [ValidateSet('check','build','test','plugin')][string]$Mode = 'build',
    [string]$VictoryRoot,
    [string]$DarnerRoot,
    [ValidateSet('V','D')][string]$Variant = 'V',
    [string]$OutputRoot,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$addonRoot = Split-Path -Parent $PSScriptRoot
if (!$OutputRoot) { $OutputRoot = Join-Path $addonRoot 'build' }
if ($Mode -eq 'plugin') {
    if (!(Get-Command rustc -ErrorAction SilentlyContinue)) { throw 'Install the Rust MSVC toolchain and add rustc to PATH.' }
    $runtime = if ($Variant -eq 'D') { 'darner' } else { 'victory' }
    $pluginSource = Join-Path $addonRoot ('native-kbm\' + $runtime + '-plugin\context_hotkey.rs')
    if (!(Test-Path -LiteralPath $pluginSource -PathType Leaf)) { throw 'The native KBM plugin source is missing.' }
    [System.IO.Directory]::CreateDirectory($OutputRoot) | Out-Null
    $pluginTests = Join-Path $OutputRoot 'context-plugin-test.exe'
    & rustc --edition=2024 --test -o $pluginTests $pluginSource
    if ($LASTEXITCODE) { throw 'Plugin test compilation failed.' }
    & $pluginTests
    if ($LASTEXITCODE) { throw 'Plugin tests failed.' }
    & rustc --edition=2024 --crate-type cdylib -C opt-level=2 -o (Join-Path $OutputRoot ($runtime + '-context-hotkey.dll')) $pluginSource
    if ($LASTEXITCODE) { throw 'Plugin compilation failed.' }
    return
}
# This repository contains source overlays; Cargo runs in the caller's integrated workspace.
$runtime = if ($Variant -eq 'D') { 'darner' } else { 'victory' }
$workspace = if ($Variant -eq 'D') { $DarnerRoot } else { $VictoryRoot }
if (!$workspace) { throw "Pass the integrated external source workspace: -VictoryRoot for V, or -Variant D -DarnerRoot for D." }
$sourceRoot = (Resolve-Path -LiteralPath $workspace).Path
if (!(Test-Path -LiteralPath (Join-Path $sourceRoot 'Cargo.toml') -PathType Leaf) -or
    !(Test-Path -LiteralPath (Join-Path $sourceRoot ('apps\' + $runtime + '\Cargo.toml')) -PathType Leaf)) {
    throw "The selected source workspace must contain apps/$runtime."
}
if (!(Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Install the Rust MSVC toolchain and run this script from a Visual Studio developer PowerShell.' }
$cargoArgs = @('--locked')
if ($Offline) { $cargoArgs += '--offline' }
Push-Location -LiteralPath $sourceRoot
try {
    switch ($Mode) {
        'check' { & cargo check @cargoArgs -p $runtime }
        'build' { & cargo build @cargoArgs --release -p $runtime }
        'test' { & cargo test @cargoArgs --workspace }
    }
    if ($LASTEXITCODE) { throw "cargo $Mode failed." }
} finally {
    Pop-Location
}
