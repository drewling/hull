[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BinDirectory,
    [Parameter(Mandatory)][string]$Layout,
    [string]$DriverArchive
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$driverName = 'cua-driver-rs-0.73.3-windows-x86_64'
$driverHash = 'c0ee69bde9d6c28b269b75863539708b2fed0dcefd8e3ce88e35bf06aae9c183'
$temporary = New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) ('hull-release-layout-' + [guid]::NewGuid()))
try {
    if (-not $DriverArchive) {
        $DriverArchive = Join-Path $temporary.FullName "$driverName.zip"
        Invoke-WebRequest "https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.73.3/$driverName.zip" -OutFile $DriverArchive
    }
    if ((Get-FileHash -LiteralPath $DriverArchive -Algorithm SHA256).Hash -ne $driverHash) {
        throw 'Cua Driver archive failed SHA-256 verification.'
    }
    Expand-Archive -LiteralPath $DriverArchive -DestinationPath $temporary.FullName

    $manifest = Join-Path $root 'Cargo.toml'
    $metadata = cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc --manifest-path $manifest
    if ($LASTEXITCODE) { throw 'Cargo metadata failed.' }
    $hound = @(($metadata | ConvertFrom-Json).packages | Where-Object { $_.name -eq 'hound' -and $_.version -eq '3.5.1' })
    if ($hound.Count -ne 1) { throw 'Expected the locked hound 3.5.1 dependency.' }

    $destination = New-Item -ItemType Directory -Path $Layout
    $driver = New-Item -ItemType Directory (Join-Path $destination.FullName 'cua-driver')
    $licenses = New-Item -ItemType Directory (Join-Path $destination.FullName 'licenses')
    foreach ($name in 'hull-app.exe', 'hull.exe', 'hull-updater.exe') {
        Copy-Item -LiteralPath (Join-Path $BinDirectory $name) -Destination $destination.FullName
    }
    foreach ($name in 'cua-driver.exe', 'cua-driver-uia.exe', 'cua-cursor-theme.exe', 'LICENSE', 'THIRD_PARTY_NOTICES.md') {
        Copy-Item -LiteralPath (Join-Path $temporary.FullName "$driverName/$name") -Destination $driver.FullName
    }
    Copy-Item -LiteralPath (Join-Path $root LICENSE) -Destination $destination.FullName
    Copy-Item -LiteralPath (Join-Path (Split-Path $hound[0].manifest_path) license) -Destination (Join-Path $licenses.FullName 'hound-3.5.1.txt')
    Copy-Item -LiteralPath (Join-Path $root 'docs/windows-download.md') -Destination (Join-Path $destination.FullName 'README.txt')
} finally {
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    $tempTarget = (Resolve-Path -LiteralPath $temporary.FullName).Path
    if ((Split-Path $tempTarget) -eq $tempRoot.TrimEnd('\', '/') -and (Split-Path $tempTarget -Leaf) -like 'hull-release-layout-*') {
        Remove-Item -LiteralPath $tempTarget -Recurse -Force
    }
}
