param(
    [string]$Repository,
    [string]$Tag,
    [string]$Vpk = 'vpk'
)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $project
try {
    $metadata = cargo +stable-x86_64-pc-windows-gnu metadata --no-deps --format-version 1 --locked
    if ($LASTEXITCODE -ne 0) { throw 'Could not read Cargo metadata.' }
    $metadata = $metadata | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'autonest-gui').version
    if ($version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
        throw 'The installer requires a stable Cargo version such as 1.0.0.'
    }
    if ($Tag -and $Tag -cne "v$version") { throw "Tag $Tag must match Cargo version v$version." }
    if ($Repository -and $Repository -notmatch '^[a-zA-Z0-9-]+/[a-zA-Z0-9_.-]+$') {
        throw 'The update repository must be a GitHub OWNER/REPOSITORY.'
    }

    $previousRepository = $env:AUTONEST_UPDATE_REPOSITORY
    try {
        $env:AUTONEST_UPDATE_REPOSITORY = $Repository
        cargo +stable-x86_64-pc-windows-gnu build --release --locked -p autonest-gui
        if ($LASTEXITCODE -ne 0) { throw 'Auto Nest build failed.' }
    }
    finally {
        $env:AUTONEST_UPDATE_REPOSITORY = $previousRepository
    }

    $installerRoot = Join-Path $metadata.target_directory 'installer'
    $output = Join-Path $installerRoot $version
    $scratch = Join-Path $installerRoot ('build-' + [guid]::NewGuid().ToString('N'))
    $staging = Join-Path $scratch 'app'
    $packages = Join-Path $scratch 'packages'
    $assets = Join-Path $project 'crates\AutoNest-gui\assets'
    $icon = Join-Path $assets 'auto_nest.ico'
    $license = Join-Path $project 'LICENSE'
    New-Item -ItemType Directory -Force -Path $staging, $packages | Out-Null
    Copy-Item -LiteralPath (Join-Path $metadata.target_directory 'release\autonest-gui.exe') -Destination (Join-Path $staging 'AutoNest.exe') -Force
    Copy-Item -LiteralPath $license -Destination (Join-Path $staging 'LICENSE.txt') -Force
    Copy-Item -LiteralPath (Join-Path $assets 'NotoSansArabic-OFL.txt') -Destination $staging

    & $Vpk pack --packId AutoNest --packTitle 'Auto Nest' --packVersion $version --packDir $staging `
        --mainExe AutoNest.exe --runtime win-x64 --icon $icon --shortcuts StartMenuRoot `
        --delta None --noPortable --outputDir $packages
    if ($LASTEXITCODE -ne 0) { throw 'Velopack packaging failed.' }

    $payload = Join-Path $packages 'AutoNest-win-Setup.exe'
    $installer = Join-Path $packages 'AutoNestSetup.exe'
    $versionResource = Join-Path $scratch 'version.txt'
    [IO.File]::WriteAllText($versionResource, $version)
    $compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    $sources = 'Setup.cs', 'SetupWizard.cs', 'WizardControls.cs' | ForEach-Object { Join-Path $PSScriptRoot $_ }
    & $compiler /nologo /codepage:65001 /target:winexe /platform:x64 /optimize+ `
        "/out:$installer" "/win32icon:$icon" "/resource:$payload,Installer" "/resource:$license,License" `
        "/resource:$versionResource,Version" /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:Microsoft.CSharp.dll $sources
    if ($LASTEXITCODE -ne 0) { throw 'The setup wizard build failed.' }

    New-Item -ItemType Directory -Force -Path $output | Out-Null
    $feed = Join-Path $packages 'releases.win.json'
    $package = Join-Path $packages "AutoNest-$version-full.nupkg"
    Copy-Item -LiteralPath $installer, $feed, $package -Destination $output -Force
    Write-Output (Join-Path $output 'AutoNestSetup.exe')
}
finally {
    Pop-Location
    if ($scratch -and (Test-Path -LiteralPath $scratch)) {
        $resolvedScratch = (Resolve-Path -LiteralPath $scratch).ProviderPath
        $resolvedRoot = (Resolve-Path -LiteralPath $installerRoot).ProviderPath
        if ((Split-Path -Parent $resolvedScratch) -eq $resolvedRoot) {
            Remove-Item -LiteralPath $resolvedScratch -Recurse -Force
        }
    }
}
