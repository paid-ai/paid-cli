param([Parameter(Mandatory = $true)][string]$Binary)
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$work = Join-Path ([IO.Path]::GetTempPath()) ("paid-install-test-" + [guid]::NewGuid())
$release = Join-Path $work 'release'
New-Item -ItemType Directory -Force -Path $release | Out-Null
$version = (& $Binary --version).Trim()

$staging = Join-Path $work 'staging'
New-Item -ItemType Directory -Force -Path $staging | Out-Null
Copy-Item $Binary (Join-Path $staging 'paid.exe')
$zip = Join-Path $release 'paid-win32-x64.zip'
Compress-Archive -Path (Join-Path $staging 'paid.exe') -DestinationPath $zip
$hash = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
Set-Content -Path (Join-Path $release 'SHA256SUMS') -Value "$hash  paid-win32-x64.zip"

$portFile = Join-Path $work 'port'
$serverScript = @'
const http = require("node:http"), fs = require("node:fs"), path = require("node:path");
const [root, portFile] = process.argv.slice(2);
const server = http.createServer((req, res) => {
  const file = path.join(root, path.basename(new URL(req.url, "http://x").pathname));
  fs.readFile(file, (error, data) => {
    if (error) { res.writeHead(404); res.end("not found"); return; }
    res.writeHead(200); res.end(data);
  });
});
server.listen(0, "127.0.0.1", () => fs.writeFileSync(portFile, String(server.address().port)));
'@
$serverFile = Join-Path $work 'server.js'
Set-Content -Path $serverFile -Value $serverScript
$server = Start-Process -PassThru -NoNewWindow -FilePath node -ArgumentList @($serverFile, $release, $portFile)
for ($i = 0; $i -lt 50 -and -not (Test-Path $portFile); $i++) { Start-Sleep -Milliseconds 100 }
$base = "http://127.0.0.1:$((Get-Content $portFile).Trim())"

$failures = 0
function Check([string]$Name, [bool]$Ok) {
  if ($Ok) { Write-Host "ok: $Name" } else { Write-Host "FAIL: $Name"; $script:failures++ }
}

function Invoke-Installer([string]$InstallDir, [hashtable]$Env = @{}) {
  $saved = @{}
  $vars = @{ PAID_DOWNLOAD_BASE = $base; PAID_INSTALL_DIR = $InstallDir; PAID_NO_MODIFY_PATH = '1' } + $Env
  foreach ($name in $vars.Keys) {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, $vars[$name])
  }
  try {
    Invoke-Expression (Get-Content -Raw (Join-Path $here 'install.ps1'))
    return $true
  } catch {
    Write-Host "  (installer said: $($_.Exception.Message))"
    return $false
  } finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
  }
}

try {
  $dir = Join-Path $work 'bin'
  Check 'installs the build' (Invoke-Installer $dir)
  $installed = Join-Path $dir 'paid.exe'
  Check 'the installed CLI runs and is this version' ((Test-Path $installed) -and ((& $installed --version).Trim() -eq $version))

  Add-Content -Path $zip -Value 'x' -NoNewline
  $dir = Join-Path $work 'bin-tampered'
  Check "refuses a download that doesn't match SHA256SUMS" (-not (Invoke-Installer $dir))
  Check 'and installs nothing' (-not (Test-Path (Join-Path $dir 'paid.exe')))
} finally {
  Stop-Process -Id $server.Id -ErrorAction SilentlyContinue
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

if ($failures -gt 0) { Write-Host "$failures check(s) failed"; exit 1 }
Write-Host 'install.ps1 works'
