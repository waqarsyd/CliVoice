[CmdletBinding()]
param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '../target/packages'),
    [string]$SigningThumbprint,
    [uri]$TimestampServer
)

$ErrorActionPreference = 'Stop'
$crate = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$repo = (Resolve-Path -LiteralPath (Join-Path $crate '..')).Path
$output = [IO.Path]::GetFullPath($OutputDirectory)
$target = Join-Path $crate 'target'

$certificate = $null
if ($SigningThumbprint) {
    if (-not $TimestampServer) { throw 'Supply the timestamp server for your signing certificate.' }
    if ($SigningThumbprint -notmatch '^[0-9a-fA-F]+$') { throw 'Supply a certificate thumbprint in hexadecimal.' }
    $certificate = Get-Item -LiteralPath "Cert:\CurrentUser\My\$SigningThumbprint"
    if (-not $certificate.HasPrivateKey) { throw 'The signing certificate must have its private key available.' }
}

$cargoPath = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupPath = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$remaps = [ordered]@{ $repo = '/clivoice'; $cargoPath = '/cargo'; $rustupPath = '/rustup' }
$nativeRemaps = [ordered]@{}
$fileSystem = New-Object -ComObject Scripting.FileSystemObject
foreach ($entry in $remaps.GetEnumerator()) {
    $nativeRemaps[$entry.Key] = $entry.Value
    if (Test-Path -LiteralPath $entry.Key -PathType Container) {
        $nativeRemaps[$fileSystem.GetFolder($entry.Key).ShortPath] = $entry.Value
    }
}
$nativeRemaps[$env:USERPROFILE] = '/build-user'
$nativeRemaps[$fileSystem.GetFolder($env:USERPROFILE).ShortPath] = '/build-user'
$buildFlags = @('-C', 'target-feature=+crt-static', '-C', 'control-flow-guard=checks', '-C', 'link-arg=/PDBALTPATH:%_PDB%')
$nativeFlags = @('/experimental:deterministic')
foreach ($entry in $remaps.GetEnumerator()) {
    $buildFlags += "--remap-path-prefix=$($entry.Key)=$($entry.Value)"
}
foreach ($entry in $nativeRemaps.GetEnumerator()) {
    $nativeFlags += '"/pathmap:' + $entry.Key + '=' + $entry.Value + '"'
}

$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousNativeFlags = $env:CL
Push-Location $crate
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $buildFlags -join [char]31
    $env:CL = (@($previousNativeFlags) + $nativeFlags) -join ' '
    $platform = ((rustc -vV | Select-String '^host: ').Line -split ' ')[1]
    $metadata = cargo metadata --locked --format-version 1 --filter-platform $platform | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo could not read the release metadata.' }
    $version = ($metadata.packages | Where-Object name -EQ 'clivoice').version
    cargo build --release --locked --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw 'The CliVoice release build failed.' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    $env:CL = $previousNativeFlags
    Pop-Location
}

$binary = Join-Path $target 'release/clivoice.exe'
$binaryBytes = [IO.File]::ReadAllBytes($binary)
$binaryStrings = @(
    [Text.Encoding]::UTF8.GetString($binaryBytes),
    [Text.Encoding]::Unicode.GetString($binaryBytes),
    [Text.Encoding]::Unicode.GetString($binaryBytes, 1, $binaryBytes.Length - 1)
)
foreach ($pathPrefix in $nativeRemaps.Keys) {
    $prefix = [string]$pathPrefix
    foreach ($binaryText in $binaryStrings) {
        if ($binaryText.IndexOf($prefix, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or
            $binaryText.IndexOf($prefix.Replace('\', '/'), [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw 'The release executable contains a local build path.'
        }
    }
}

$name = "clivoice-$version-windows"
if (-not $certificate) { $name += '-unsigned' }
$stage = Join-Path $output $name
$archive = Join-Path $output "$name.zip"
if ((Test-Path -LiteralPath $stage) -or (Test-Path -LiteralPath $archive)) {
    throw "The package already exists in $output. Choose an empty output directory."
}
New-Item -Path $stage -ItemType Directory | Out-Null
$packagedBinary = Join-Path $stage 'clivoice.exe'
Copy-Item -LiteralPath $binary -Destination $packagedBinary
if ($certificate) {
    $signature = Set-AuthenticodeSignature -LiteralPath $packagedBinary -Certificate $certificate -HashAlgorithm SHA256 -TimestampServer $TimestampServer.AbsoluteUri
    if ($signature.Status -ne 'Valid' -or -not $signature.TimeStamperCertificate) {
        throw "The signature or timestamp could not be verified: $($signature.StatusMessage)"
    }
}
Get-ChildItem -LiteralPath (Join-Path $repo 'app') -Filter '*.bat' -File | Copy-Item -Destination $stage
Copy-Item -LiteralPath (Join-Path $repo 'docs/Model_Notices.md') -Destination $stage
if (Test-Path -LiteralPath (Join-Path $repo 'LICENSE')) { Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination $stage }
$notices = Join-Path $stage 'licenses'
New-Item -Path $notices -ItemType Directory | Out-Null
$manifest = foreach ($package in $metadata.packages | Sort-Object name, version) {
    if ($package.name -eq 'clivoice' -and -not $package.source) { continue }
    $packageFolder = Split-Path -Parent $package.manifest_path
    $files = Get-ChildItem -LiteralPath $packageFolder -File | Where-Object Name -Match '^(license|notice|copying|copyright)([_.-]|$)'
    $label = "$($package.name)-$($package.version)"
    if ($files) {
        $destination = Join-Path $notices $label
        New-Item -Path $destination -ItemType Directory | Out-Null
        $files | Copy-Item -Destination $destination
    }
    "$label  $($package.license) $($package.license_file) $($package.repository)"
}
$manifest | Set-Content -LiteralPath (Join-Path $notices 'dependencies.txt') -Encoding UTF8
@'
Extract the whole archive. Double-click Set up CliVoice.bat to install the speech
models and connect your installed coding agents. Start a new agent session after
setup and enter $talk in Codex or /talk in the other supported clients.

See Model_Notices.md for the speech model terms and attribution.
'@ | Set-Content -LiteralPath (Join-Path $stage 'Start here.txt') -Encoding UTF8
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zipEpoch = [DateTime]::new(2000, 1, 1, 0, 0, 0, [DateTimeKind]::Utc)
$zip = [IO.Compression.ZipFile]::Open($archive, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($file in (Get-ChildItem -LiteralPath $stage -Recurse -File | Sort-Object FullName)) {
        if ($file.LastWriteTime.Year -lt 1980 -or $file.LastWriteTime.Year -gt 2107) {
            $file.LastWriteTimeUtc = $zipEpoch
        }
        $entry = $file.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $file.FullName, $entry, [IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally {
    $zip.Dispose()
}
$checksum = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
"$checksum  $name.zip" | Set-Content -LiteralPath "$archive.sha256" -Encoding ASCII
Write-Output $archive
