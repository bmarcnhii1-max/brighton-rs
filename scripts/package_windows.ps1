param(
    [ValidateSet('rust', 'swift')]
    [string]$Engine = $(if ($env:BRIGHTON_ENGINE) { $env:BRIGHTON_ENGINE } else { 'rust' }),
    [switch]$DesktopOnly
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$arch = switch ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture) {
    'Arm64' { 'arm64' }
    'X64' { 'x64' }
    default { throw 'unsupported windows architecture' }
}
if (-not $env:BRIGHTON_GRAPHICS -or -not $env:BRIGHTON_ZLIB) {
    throw 'set BRIGHTON_GRAPHICS and BRIGHTON_ZLIB'
}
$dist = (New-Item -ItemType Directory -Force build/dist).FullName
$stage = (New-Item -ItemType Directory (Join-Path $dist ("windows." + [guid]::NewGuid()))).FullName
$version = (Select-String '^version: (\S+)' app/flutter/pubspec.yaml).Matches.Groups[1].Value
$name = "Brighton-v$version-windows-$arch"
$runtime = Join-Path $stage 'runtime'

# Rust engine is the default. Without -DesktopOnly the Rust CLI tools
# (BrightonIOSPrep/BrightonDiskTool) are built from rust/crates/brighton-tools;
# -DesktopOnly skips them. The default Rust build needs no Swift toolchain.
$buildArgs = @('-3', '-B', '-m', 'windows', '--output', $runtime,
    '--engine', $Engine, '--graphics', $env:BRIGHTON_GRAPHICS, '--zlib', $env:BRIGHTON_ZLIB)
if ($DesktopOnly) { $buildArgs += '--desktop-only' }
& py @buildArgs
Push-Location app/flutter
try {
    flutter build windows --release
} finally {
    Pop-Location
}

$bundle = Join-Path $stage $name
Copy-Item -LiteralPath "app/flutter/build/windows/$arch/runner/Release" -Destination $bundle -Recurse
Move-Item -LiteralPath $runtime -Destination (Join-Path $bundle 'runtime')
$required = @('brighton.exe', 'flutter_windows.dll', 'runtime/brighton-desktop.exe')
if (-not $DesktopOnly) { $required += @('runtime/BrightonIOSPrep.exe', 'runtime/BrightonDiskTool.exe') }
foreach ($path in $required) {
    if (-not (Test-Path -LiteralPath (Join-Path $bundle $path) -PathType Leaf)) {
        throw "missing bundle file: $path"
    }
}

$zip = Join-Path $stage "$name.zip"
Compress-Archive -LiteralPath $bundle -DestinationPath $zip
py -3 -B scripts/check_windows_zip.py $zip
Move-Item -LiteralPath $zip -Destination (Join-Path $dist "$name.zip") -Force
