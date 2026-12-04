param(
    [ValidateSet('check','build','test','plugin')][string]$Mode = 'build'
)
$ErrorActionPreference = 'Stop'
$sourceRoot = Join-Path (Split-Path -Parent $PSScriptRoot) 'runner'
$outputRoot = Join-Path (Split-Path -Parent $PSScriptRoot) 'build'
if ($Mode -eq 'plugin') {
    if (!(Get-Command rustc -ErrorAction SilentlyContinue)) { throw 'Install the Rust MSVC toolchain and add rustc to PATH.' }
    [System.IO.Directory]::CreateDirectory($outputRoot) | Out-Null
    $pluginSource = Join-Path $sourceRoot 'tools\context_hotkey.rs'
    $pluginTests = Join-Path $outputRoot 'context-plugin-test.exe'
    & rustc --edition=2024 --test -o $pluginTests $pluginSource
    if ($LASTEXITCODE) { throw 'Plugin test compilation failed.' }
    & $pluginTests
    if ($LASTEXITCODE) { throw 'Plugin tests failed.' }
    & rustc --edition=2024 --crate-type cdylib -C opt-level=2 -o (Join-Path $outputRoot 'victory-context-hotkey.dll') $pluginSource
    if ($LASTEXITCODE) { throw 'Plugin compilation failed.' }
    return
}
if (!(Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Install the Rust MSVC toolchain and run this script from a Visual Studio developer PowerShell.' }
Push-Location -LiteralPath $sourceRoot
try {
    switch ($Mode) {
        'check' { & cargo check --locked -p victory }
        'build' { & cargo build --locked --release -p victory }
        'test' { & cargo test --locked --workspace }
    }
    if ($LASTEXITCODE) { throw "cargo $Mode failed." }
} finally {
    Pop-Location
}
