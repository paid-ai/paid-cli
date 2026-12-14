function Install-PaidCli {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

  $repository = 'https://github.com/paid-ai/paid-cli'
  $arch = $env:PROCESSOR_ARCHITECTURE
  if ($env:PROCESSOR_ARCHITEW6432) { $arch = $env:PROCESSOR_ARCHITEW6432 }
  if ($arch -ne 'AMD64') {
    throw "paid install: there's no Paid CLI build for Windows on $arch yet. It runs on Windows x64."
  }
  $asset = 'paid-win32-x64.zip'

  $version = "$env:PAID_VERSION".Trim().TrimStart('v')
  if ($env:PAID_DOWNLOAD_BASE) {
    $base = $env:PAID_DOWNLOAD_BASE
  } elseif ($version) {
    $base = "$repository/releases/download/v$version"
  } else {
    $base = "$repository/releases/latest/download"
  }
  $installDir = if ($env:PAID_INSTALL_DIR) { $env:PAID_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Paid\bin' }

  $work = Join-Path ([IO.Path]::GetTempPath()) ("paid-install-" + [guid]::NewGuid())
  New-Item -ItemType Directory -Path $work | Out-Null
  try {
    Write-Host "Downloading the Paid CLI$(if ($version) { " $version" }) for win32-x64..."
    try {
      Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile (Join-Path $work $asset)
      Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile (Join-Path $work 'SHA256SUMS')
    } catch {
      throw "paid install: couldn't download from $base$(if ($version) { " (is $version a released version?)" }): $($_.Exception.Message)"
    }

    $line = Get-Content (Join-Path $work 'SHA256SUMS') | Where-Object { $_ -match "^[0-9a-f]{64}\s+\*?$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $line) { throw "paid install: SHA256SUMS has no line for $asset." }
    $expected = ($line -split ' ')[0]
    $actual = (Get-FileHash -Algorithm SHA256 -Path (Join-Path $work $asset)).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
      throw "paid install: the download's SHA-256 is $actual, but the release says $expected. Nothing was installed."
    }

    Expand-Archive -Path (Join-Path $work $asset) -DestinationPath (Join-Path $work 'out') -Force
    $binary = Join-Path $work 'out\paid.exe'
    if (-not (Test-Path $binary)) { throw "paid install: $asset has no paid.exe in it." }
    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    $target = Join-Path $installDir 'paid.exe'
    Move-Item -Force -Path $binary -Destination $target

    $installed = & $target --version
    if ($LASTEXITCODE -ne 0) { throw "paid install: $target was installed but doesn't run." }
    Write-Host "Installed paid $installed to $target"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $onPath = ($userPath -split ';') -contains $installDir
    if (-not $onPath) {
      if ($env:PAID_NO_MODIFY_PATH) {
        Write-Host "Add $installDir to your PATH to run paid."
      } else {
        $newPath = if ($userPath) { "$installDir;$userPath" } else { $installDir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        $env:Path = "$installDir;$env:Path"
        Write-Host "Added $installDir to your user PATH. New terminals will find paid."
      }
    }
    $found = Get-Command paid -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found -and $found.Source -ne $target) {
      Write-Host "Note: $($found.Source) comes first on your PATH, so ``paid`` runs that one."
    }
    Write-Host 'Get started: paid login'
  } finally {
    Remove-Item -Recurse -Force -Path $work -ErrorAction SilentlyContinue
  }
}

Install-PaidCli
