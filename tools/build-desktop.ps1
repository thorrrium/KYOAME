param([switch]$Portable)

$ErrorActionPreference = 'Stop'

$compiler = Get-Command rc.exe -ErrorAction SilentlyContinue
if ($compiler) {
    $resourceCompiler = $compiler.Source
} else {
    $sdk = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots'
    $architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    $resourceCompiler = Get-ChildItem -LiteralPath (Join-Path $sdk.KitsRoot10 'bin') -Directory |
        Where-Object Name -Match '^\d+(\.\d+){3}$' |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName "$architecture\rc.exe" } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
    if (-not $resourceCompiler) { throw 'rc.exe was not found in the Windows SDK.' }
}

$project = Split-Path -Parent $PSScriptRoot
$variant = if ($Portable) { 'portable' } else { 'desktop' }
$exeName = if ($Portable) { 'PSLSVT-SND-Portable' } else { 'PSLSVT-SND' }
$output = Join-Path $project "target\$variant"
$resource = Join-Path $output 'pslsvt-snd.res'
$executable = Join-Path $output "$exeName.exe"
New-Item -Path $output -ItemType Directory -Force | Out-Null

Push-Location -LiteralPath (Join-Path $project 'assets')
try {
    & $resourceCompiler /nologo /fo $resource pslsvt-snd.rc
    if ($LASTEXITCODE -ne 0) { throw "Icon compilation failed (rc.exe exit code $LASTEXITCODE)." }
} finally {
    Pop-Location
}

Push-Location -LiteralPath $project
$previousRustFlags = $env:RUSTFLAGS
try {
    if ($Portable) {
        $env:RUSTFLAGS = ("$previousRustFlags -C target-feature=+crt-static").Trim()
    }
    $target = Join-Path $project "target\$variant-build"
    cargo rustc --locked --release --features $variant --target-dir $target --bin pslsvt-snd -- -C "link-arg=$resource"
    if ($LASTEXITCODE -ne 0) { throw "$variant build failed (Cargo exit code $LASTEXITCODE)." }

    # Stage the executable before replacing the published file.
    $staged = Join-Path $output "$exeName.new.exe"
    Copy-Item -LiteralPath (Join-Path $target 'release\pslsvt-snd.exe') -Destination $staged -Force
    if (Test-Path -LiteralPath $executable) {
        [System.IO.File]::Replace($staged, $executable, [NullString]::Value)
    } else {
        [System.IO.File]::Move($staged, $executable)
    }
    Write-Output $executable
} finally {
    if ($Portable) { $env:RUSTFLAGS = $previousRustFlags }
    Pop-Location
}
