# builds the pure-rust engine (rust/crates/brighton-core), its libraries and
# the Rust CLI tools (brighton-tools), staging them where build.py and the
# makefile expect them:
#   scripts/build_core_rust.ps1                     build/rust/host/
#   scripts/build_core_rust.ps1 -Target <triple>    build/rust/<triple>/
#   scripts/build_core_rust.ps1 -OutDir <dir>       also copy into <dir>
# BRIGHTON_CARGO picks cargo, BRIGHTON_RUST_FLAGS adds rustc flags and
# BRIGHTON_CORE_OUT supplies the default -OutDir.
param(
    [string]$Kind = 'host',
    [string]$Target = '',
    [string]$OutDir = '',
    [string]$Cargo = ''
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (-not $Cargo) {
    $Cargo = if ($env:BRIGHTON_CARGO) { $env:BRIGHTON_CARGO } else { 'cargo' }
}
if (-not $OutDir) { $OutDir = $env:BRIGHTON_CORE_OUT }
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$cargoCommand = Get-Command $Cargo -ErrorAction SilentlyContinue
if (-not $cargoCommand) { throw 'cargo not found, install rust with rustup' }
Set-Location $root
$targetDir = Join-Path $root 'build/rust/core-target'
$env:CARGO_TARGET_DIR = $targetDir
if ($env:BRIGHTON_RUST_FLAGS) { $env:RUSTFLAGS = $env:BRIGHTON_RUST_FLAGS }
$arguments = @('build', '--release', '-p', 'brighton-core', '--manifest-path', 'rust/Cargo.toml')
$toolArguments = @('build', '--release', '-p', 'brighton-tools', '--bins', '--manifest-path', 'rust/Cargo.toml')
$triple = $Target
switch ($Kind) {
    'host' { }
    'android' {
        if (-not $triple) { $triple = 'aarch64-linux-android' }
    }
    default {
        if (-not $triple) {
            if ($Kind -match '[/\\]' -or $Kind.StartsWith('.')) { throw "invalid target: $Kind" }
            $triple = $Kind
        }
    }
}
if ($triple) {
    $arguments += @('--target', $triple)
    $toolArguments += @('--target', $triple)
    $built = Join-Path $targetDir (Join-Path $triple 'release')
} else {
    $built = Join-Path $targetDir 'release'
}
& $Cargo @arguments
if ($LASTEXITCODE -ne 0) { throw "cargo failed with exit code $LASTEXITCODE" }
if ($Kind -ne 'android') {
    & $Cargo @toolArguments
    if ($LASTEXITCODE -ne 0) { throw "cargo failed with exit code $LASTEXITCODE" }
}

$names = @('brighton_core.lib', 'brighton_core.dll', 'brighton_core.dll.lib',
           'libbrighton_core.a', 'libbrighton_core.so', 'libbrighton_core.dylib')
$staged = @()
$dest = Join-Path $root "build/rust/$Kind"
foreach ($name in $names) {
    $source = Join-Path $built $name
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { continue }
    New-Item -ItemType Directory -Force $dest | Out-Null
    $copy = Join-Path $dest $name
    Copy-Item -LiteralPath $source -Destination $copy -Force
    $staged += $copy
}
if ($staged.Count -eq 0) {
    throw "cargo did not produce brighton_core libraries in $built"
}
if ($Kind -ne 'android') {
    foreach ($name in @('BrightonIOSPrep', 'BrightonDiskTool')) {
        $found = $false
        foreach ($suffix in @('', '.exe')) {
            $source = Join-Path $built ($name + $suffix)
            if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { continue }
            New-Item -ItemType Directory -Force $dest | Out-Null
            $copy = Join-Path $dest ($name + $suffix)
            Copy-Item -LiteralPath $source -Destination $copy -Force
            $staged += $copy
            $found = $true
        }
        if (-not $found) { throw "cargo did not produce $name in $built" }
    }
}
foreach ($path in $staged) {
    Write-Output ([System.IO.Path]::GetRelativePath($root, $path) -replace '\\', '/')
}
if ($OutDir) {
    $out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
    New-Item -ItemType Directory -Force $out | Out-Null
    foreach ($path in $staged) {
        $copy = Join-Path $out (Split-Path -Leaf $path)
        Copy-Item -LiteralPath $path -Destination $copy -Force
        Write-Output ([System.IO.Path]::GetRelativePath($root, $copy) -replace '\\', '/')
    }
}
