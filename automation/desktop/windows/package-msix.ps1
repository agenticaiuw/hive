# Packages Hive for Windows into Microsoft Store MSIX (Hive-Windows.msix) and stamps the WinGet manifest (hive-winget.yaml).
param(
  [Parameter(Mandatory = $true)][string]$OutDir,
  [string]$Version = "1.0.0.0",
  [string]$WinGetVersion = "",
  [string]$InstallerUrl = "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Windows.zip",
  [string]$IdentityName = $env:HIVE_MSIX_IDENTITY,
  [string]$Publisher = $env:HIVE_MSIX_PUBLISHER,
  [string]$CertPath = "",
  [string]$CertPassword = ""
)

$ErrorActionPreference = "Stop"
$winDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$outAbs = (Resolve-Path $OutDir).Path

# Normalize MSIX version to strictly 4 numeric parts (Major.Minor.Build.Revision).
if ($Version -notmatch '^\d+\.\d+\.\d+\.\d+$') {
  throw "MSIX Version must be Major.Minor.Build.Revision (got: $Version)"
}
if ([string]::IsNullOrWhiteSpace($WinGetVersion)) {
  $parts = $Version.Split('.')
  $WinGetVersion = "$($parts[0]).$($parts[1]).$($parts[2])"
}

$zipPath = Join-Path $outAbs "Hive-Windows.zip"
if (-not (Test-Path $zipPath)) {
  throw "Missing $zipPath (run automation/desktop/package.sh windows first)"
}

$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("hive-msix-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $stage | Out-Null

try {
  Expand-Archive -Path $zipPath -DestinationPath $stage -Force
  foreach ($req in @("HiveIDE.exe", "hive.exe")) {
    if (-not (Test-Path (Join-Path $stage $req))) {
      throw "Missing $req in $zipPath"
    }
  }
  Copy-Item -Path (Join-Path $winDir "Assets") -Destination (Join-Path $stage "Assets") -Recurse -Force

  [xml]$manifest = Get-Content -Path (Join-Path $winDir "Package.appxmanifest") -Raw
  $manifest.Package.Identity.Version = $Version
  if (-not [string]::IsNullOrWhiteSpace($IdentityName)) {
    $manifest.Package.Identity.Name = $IdentityName
  }
  if (-not [string]::IsNullOrWhiteSpace($Publisher)) {
    $manifest.Package.Identity.Publisher = $Publisher
  }
  $manifestOut = Join-Path $stage "AppxManifest.xml"
  $manifest.Save($manifestOut)

  $sdkRoots = @(
    "${env:ProgramFiles(x86)}\Windows Kits\10\bin",
    "${env:ProgramFiles}\Windows Kits\10\bin"
  ) | Where-Object { Test-Path $_ }
  $makeAppx = $sdkRoots | ForEach-Object {
    Get-ChildItem -Path $_ -Filter "makeappx.exe" -Recurse -ErrorAction SilentlyContinue |
      Where-Object { $_.FullName -match '\\x64\\' } |
      Sort-Object FullName -Descending |
      Select-Object -First 1
  } | Select-Object -First 1

  if (-not $makeAppx) {
    throw "Windows SDK makeappx.exe not found"
  }

  $msixPath = Join-Path $outAbs "Hive-Windows.msix"
  & $makeAppx.FullName pack /d $stage /p $msixPath /o
  if ($LASTEXITCODE -ne 0) {
    throw "makeappx.exe pack failed with exit code $LASTEXITCODE"
  }

  if (-not [string]::IsNullOrWhiteSpace($CertPath) -and (Test-Path $CertPath)) {
    $signTool = Join-Path (Split-Path -Parent $makeAppx.FullName) "signtool.exe"
    if (-not (Test-Path $signTool)) {
      throw "Windows SDK signtool.exe not found next to makeappx.exe"
    }
    $signArgs = @("sign", "/fd", "SHA256", "/f", $CertPath, "/tr", "http://timestamp.digicert.com", "/td", "SHA256")
    if (-not [string]::IsNullOrWhiteSpace($CertPassword)) {
      $signArgs += @("/p", $CertPassword)
    }
    $signArgs += $msixPath
    & $signTool @signArgs
    if ($LASTEXITCODE -ne 0) {
      throw "signtool.exe failed with exit code $LASTEXITCODE"
    }
  }

  # Stamp release WinGet singleton manifest with real version, URL, and SHA256.
  $sha256 = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToUpperInvariant()
  $wingetRaw = Get-Content -Path (Join-Path $winDir "manifests\hive.yaml") -Raw
  $wingetRaw = $wingetRaw -replace '(?m)^PackageVersion: .*$', "PackageVersion: $WinGetVersion"
  $wingetRaw = $wingetRaw -replace '(?m)^(\s*InstallerUrl:\s*).*$', "`${1}$InstallerUrl"
  $wingetRaw = $wingetRaw -replace '(?m)^(\s*InstallerSha256:\s*).*$', "`${1}$sha256"
  $wingetOut = Join-Path $outAbs "hive-winget.yaml"
  [System.IO.File]::WriteAllText($wingetOut, $wingetRaw, [System.Text.UTF8Encoding]::new($false))

  Write-Host "Built $msixPath (MSIX $Version) and $wingetOut (WinGet $WinGetVersion, SHA256 $sha256)"
} finally {
  if (Test-Path $stage) {
    Remove-Item -Path $stage -Recurse -Force -ErrorAction SilentlyContinue
  }
}
