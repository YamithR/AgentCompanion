# Prepares the local MarkItDown service for AgentCompanion (MSI custom action, runs as SYSTEM).
#
#   -Action install : uv downloads a managed Python 3.12 and installs requirements.txt into a venv under -Target.
#   -Action remove  : deletes -Target (feature removed or product uninstalled).
#
# The installer never fails because of this script (Return="ignore"): without network the app keeps using the
# offline converter. Everything is logged to <Target>\setup.log (install) or %TEMP% (remove).
# ASCII only: Windows PowerShell 5.1 reads scripts without a BOM as ANSI.
param(
    [ValidateSet('install', 'remove')][string]$Action = 'install',
    [Parameter(Mandatory = $true)][string]$Target,
    [string]$Uv,
    [string]$Requirements,
    [string]$Server,
    [string]$PythonVersion = '3.12'
)

$ErrorActionPreference = 'Stop'
$Target = $Target.TrimEnd('\')

if ($Action -eq 'remove') {
    try {
        if (Test-Path -LiteralPath $Target) { Remove-Item -LiteralPath $Target -Recurse -Force }
        exit 0
    } catch {
        Add-Content -LiteralPath (Join-Path $env:TEMP 'agentcompanion-markitdown-remove.log') -Value "$(Get-Date -Format o) $_"
        exit 1
    }
}

New-Item -ItemType Directory -Force -Path $Target | Out-Null
$log = Join-Path $Target 'setup.log'
function Write-Log([string]$msg) { Add-Content -LiteralPath $log -Value "$(Get-Date -Format o) $msg" }

# Runs a native program and returns its exit code; stdout and stderr go to the log.
# Windows PowerShell 5.1 turns every stderr line of a native command into an ErrorRecord, and with
# $ErrorActionPreference = 'Stop' the first one aborts the script. uv writes its progress ("Downloading
# cpython...") to stderr, so the preference is relaxed here and success is decided only by the exit code.
function Invoke-Native([string]$Exe, [string[]]$NativeArgs) {
    $saved = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $out = & $Exe @NativeArgs 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $saved
    }
    $script:NativeOutput = @($out)
    if ($out) { Write-Log (($out | Out-String).TrimEnd()) }
    return $code
}

function Invoke-Uv([string[]]$UvArgs) {
    Write-Log ("uv " + ($UvArgs -join ' '))
    $code = Invoke-Native $Uv $UvArgs
    if ($code -ne 0) { throw "uv exited with code $code" }
}

$ready = Join-Path $Target 'ready.json'
try {
    if (-not (Test-Path -LiteralPath $Uv)) { throw "uv not found: $Uv" }
    if (-not (Test-Path -LiteralPath $Requirements)) { throw "requirements not found: $Requirements" }
    if (Test-Path -LiteralPath $ready) { Remove-Item -LiteralPath $ready -Force }
    Write-Log "== MarkItDown setup (Python $PythonVersion) in $Target"

    # Python, cache and tools stay inside the target folder (not in the SYSTEM profile).
    $env:UV_PYTHON_INSTALL_DIR = Join-Path $Target 'python'
    $env:UV_CACHE_DIR = Join-Path $Target 'cache'
    $env:UV_NO_PROGRESS = '1'
    $venv = Join-Path $Target '.venv'
    $python = Join-Path $venv 'Scripts\python.exe'

    Invoke-Uv @('venv', '--clear', '--python', $PythonVersion, '--python-preference', 'only-managed', $venv)
    Invoke-Uv @('pip', 'install', '--python', $python, '-r', $Requirements)

    if ($Server -and (Test-Path -LiteralPath $Server)) {
        Copy-Item -LiteralPath $Server -Destination (Join-Path $Target 'server.py') -Force
    }
    # Same check the service does at startup: the installed markitdown must have the 0.1 API.
    $code = Invoke-Native $python @('-c', "import markitdown; from markitdown import MarkItDown, StreamInfo; print(getattr(markitdown, '__version__', '?'))")
    if ($code -ne 0) { throw "markitdown import check failed (exit $code)" }
    $version = ($script:NativeOutput | Where-Object { $_ -match '\S' } | Select-Object -Last 1).ToString().Trim()

    @{ markitdown = $version; python = $PythonVersion; installedAt = (Get-Date -Format o) } |
        ConvertTo-Json | Set-Content -LiteralPath $ready -Encoding UTF8
    Write-Log "ok: markitdown $version"
    # The wheel cache is not needed after installing (hundreds of MB).
    if (Test-Path -LiteralPath $env:UV_CACHE_DIR) { Remove-Item -LiteralPath $env:UV_CACHE_DIR -Recurse -Force -ErrorAction SilentlyContinue }
    exit 0
} catch {
    Write-Log "ERROR: $_"
    exit 1
}
