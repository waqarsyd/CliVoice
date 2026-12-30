@echo off
setlocal
set "CLIVOICE_SETUP_EXE=%~dp0clivoice.exe"
powershell.exe -NoLogo -NoProfile -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$clivoiceExecutable = (Get-Item -LiteralPath $env:CLIVOICE_SETUP_EXE).FullName;" ^
  "$clivoiceSource = Join-Path (Split-Path (Split-Path $clivoiceExecutable)) 'clivoice\agents';" ^
  "$clivoiceSkill = Join-Path $env:USERPROFILE '.agents\skills';" ^
  "$clivoiceFiles = @{'talk\SKILL.md' = '<!-- Managed by CliVoice -->'; 'talk\agents\openai.yaml' = '# Managed by CliVoice'; 'log\SKILL.md' = '<!-- Managed by CliVoice -->'; 'log\agents\openai.yaml' = '# Managed by CliVoice'};" ^
  "foreach ($clivoiceRelative in $clivoiceFiles.Keys) { $clivoiceFrom = Join-Path $clivoiceSource $clivoiceRelative; $clivoiceTo = Join-Path $clivoiceSkill $clivoiceRelative; if (-not [IO.File]::Exists($clivoiceFrom)) { throw ('Missing ' + $clivoiceFrom) }; if ([IO.File]::Exists($clivoiceTo) -and [IO.File]::ReadAllLines($clivoiceTo) -cnotcontains $clivoiceFiles[$clivoiceRelative]) { throw ('There is already a different command at ' + $clivoiceTo) } };" ^
  "$clivoiceConfigDir = if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $env:USERPROFILE '.codex' };" ^
  "$clivoiceConfigPath = Join-Path $clivoiceConfigDir 'config.toml';" ^
  "$clivoiceConfig = if ([IO.File]::Exists($clivoiceConfigPath)) { [IO.File]::ReadAllText($clivoiceConfigPath) } else { '' };" ^
  "if ($clivoiceConfig -notmatch '(?m)^[ \t]*\[mcp_servers\.(?:clivoice|[\x22\x27]clivoice[\x22\x27])(?:\]|\.)') {" ^
  "  $clivoiceCommand = ConvertTo-Json -InputObject $clivoiceExecutable -Compress;" ^
  "  $clivoiceEntry = @('', '', '[mcp_servers.clivoice]', ('command = ' + $clivoiceCommand), 'tool_timeout_sec = 130', ('env = { CLIVOICE_LANGUAGES = ' + [char]34 + 'en,hi' + [char]34 + ' }'), '') -join [Environment]::NewLine;" ^
  "  [void][IO.Directory]::CreateDirectory($clivoiceConfigDir); [IO.File]::AppendAllText($clivoiceConfigPath, $clivoiceEntry);" ^
  "  Write-Host ('CliVoice registered in ' + $clivoiceConfigPath);" ^
  "} else { Write-Host 'CliVoice was already registered.' };" ^
  "foreach ($clivoiceRelative in $clivoiceFiles.Keys) { $clivoiceFrom = Join-Path $clivoiceSource $clivoiceRelative; $clivoiceTo = Join-Path $clivoiceSkill $clivoiceRelative; if (-not [IO.File]::Exists($clivoiceTo) -or [IO.File]::ReadAllText($clivoiceTo) -cne [IO.File]::ReadAllText($clivoiceFrom)) { [void][IO.Directory]::CreateDirectory((Split-Path $clivoiceTo)); [IO.File]::Copy($clivoiceFrom, $clivoiceTo, $true) } };" ^
  "Write-Host 'Start a new Codex session and type $talk or $log, or select a command from /skills.'"
set "CLIVOICE_SETUP_RESULT=%ERRORLEVEL%"
pause
exit /b %CLIVOICE_SETUP_RESULT%
