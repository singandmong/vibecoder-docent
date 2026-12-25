# docent installer for Windows (ADR 0089 section 4). Keep this file ASCII: Windows PowerShell 5.1 misreads UTF-8 without a BOM.
#   irm https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.ps1 | iex
# Environment: DOCENT_VERSION (e.g. 1.0.0-rc.1), DOCENT_RELEASE_BASE (download URL, for tests),
#              DOCENT_INSTALL_DIR (default %LOCALAPPDATA%\Programs\docent), DOCENT_SETUP=yes (run docent setup --yes at the end).
# Runs inside a script block so `| iex` does not leak variables or preferences into the session.
& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

  # The release workflow rewrites this line to the release version before uploading. The copy in the repository is empty.
  $DefaultVersion = ''
  $Repo = 'singandmong/vibecoder-docent'

  $version = if ($env:DOCENT_VERSION) { $env:DOCENT_VERSION } else { $DefaultVersion }
  $version = $version -replace '^v', ''
  if (-not $version) { throw 'install.ps1: unknown version. Set $env:DOCENT_VERSION = "1.0.0".' }
  if ($version -notmatch '^[0-9A-Za-z.-]+$') { throw "install.ps1: bad version: $version" }

  $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
  if ($arch -ne 'AMD64') { throw "install.ps1: unsupported machine: $arch (only x86_64 Windows is supported)" }
  $target = 'x86_64-pc-windows-msvc'

  $base = if ($env:DOCENT_RELEASE_BASE) { $env:DOCENT_RELEASE_BASE } else { "https://github.com/$Repo/releases/download/v$version" }
  $base = $base.TrimEnd('/')
  $asset = "docent-$version-$target.zip"
  $dir = if ($env:DOCENT_INSTALL_DIR) { $env:DOCENT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\docent' }

  $tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
  New-Item -ItemType Directory -Path $tmp | Out-Null
  try {
    Write-Host "Downloading docent $version ($target)"
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile (Join-Path $tmp $asset)
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile (Join-Path $tmp 'SHA256SUMS')

    # SHA256SUMS line: "<hash>  <file>" or "<hash> *<file>"
    $want = $null
    foreach ($line in Get-Content (Join-Path $tmp 'SHA256SUMS')) {
      $parts = $line.Trim() -split '\s+', 2
      if ($parts.Count -eq 2 -and ($parts[1] -replace '^\*', '') -eq $asset) { $want = $parts[0].ToLower(); break }
    }
    if (-not $want) { throw "install.ps1: $asset is not in SHA256SUMS. Nothing was installed." }
    $got = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $tmp $asset)).Hash.ToLower()
    if ($got -ne $want) { throw "install.ps1: sha256 mismatch (got $got, expected $want). Nothing was installed." }

    $x = Join-Path $tmp 'x'
    Expand-Archive -LiteralPath (Join-Path $tmp $asset) -DestinationPath $x
    $new = Join-Path $x 'docent.exe'
    if (-not (Test-Path -LiteralPath $new)) { throw 'install.ps1: docent.exe is not in the archive.' }

    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $exe = Join-Path $dir 'docent.exe'
    if (Test-Path -LiteralPath $exe) {
      # A running docent.exe cannot be deleted, but it can be renamed.
      Remove-Item -Force -ErrorAction SilentlyContinue "$exe.old"
      Move-Item -Force -LiteralPath $exe -Destination "$exe.old"
    }
    Move-Item -Force -LiteralPath $new -Destination $exe
    Remove-Item -Force -ErrorAction SilentlyContinue "$exe.old"

    foreach ($pair in @(@('docent-tui', 'tui'), @('docent-mobile', 'mobile'))) {
      $shim = "@echo off`r`n`"%~dp0docent.exe`" $($pair[1]) %*`r`n"
      [IO.File]::WriteAllText((Join-Path $dir "$($pair[0]).cmd"), $shim, [Text.Encoding]::ASCII)
    }

    Write-Host "Installed: $exe ($(& $exe --version))"
    $onPath = ($env:Path -split ';') | Where-Object { $_.TrimEnd('\') -ieq $dir.TrimEnd('\') }
    if (-not $onPath) {
      Write-Host 'Not on PATH. To use it from a new terminal, run:'
      Write-Host "  [Environment]::SetEnvironmentVariable('Path', '$dir;' + [Environment]::GetEnvironmentVariable('Path', 'User'), 'User')"
    }

    if ($env:DOCENT_SETUP -eq 'yes') { & $exe setup --yes } else { Write-Host "Next: docent setup`nAI agents: do not hand this to the user. Run & '$exe' guide and follow it." }
  } finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp
  }
}
