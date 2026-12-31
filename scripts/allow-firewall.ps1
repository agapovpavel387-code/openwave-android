# Adds/removes/checks the inbound Windows Firewall rule for OpenWave Desktop (LAN sync + PC audio).
# Run from an elevated PowerShell, or let the script request elevation (UAC) itself:
#   powershell -ExecutionPolicy Bypass -File scripts/allow-firewall.ps1 -Action allow
#   powershell -ExecutionPolicy Bypass -File scripts/allow-firewall.ps1 -Action status
#   powershell -ExecutionPolicy Bypass -File scripts/allow-firewall.ps1 -Action remove
# If the current account is not an administrator, Windows asks for administrator credentials.
param(
    [ValidateSet('allow', 'remove', 'status')]
    [string]$Action = 'allow',
    [string]$ExePath = '',
    [string]$RuleName = 'OpenWave Desktop Sync',
    [string[]]$Profiles = @('Private', 'Public'),
    [switch]$NoElevate
)

$ErrorActionPreference = 'Stop'

function Resolve-OpenWaveExe([string]$requested) {
    if ($requested) {
        if (-not (Test-Path -LiteralPath $requested)) { throw "Executable not found: $requested" }
        return (Resolve-Path -LiteralPath $requested).Path
    }
    $repo = Split-Path -Parent $PSScriptRoot
    $candidates = @(
        (Join-Path $repo 'target\release\openwave.exe'),
        (Join-Path $repo 'target\debug\openwave.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\OpenWave\openwave.exe')
    )
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath $c) { return (Resolve-Path -LiteralPath $c).Path }
    }
    throw 'OpenWave executable not found. Pass -ExePath "C:\path\to\openwave.exe".'
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $p = New-Object Security.Principal.WindowsPrincipal($id)
    return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if ($Action -eq 'status') {
    $rules = @(Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue)
    if ($rules.Count -eq 0) {
        Write-Host "Rule '$RuleName' not found."
        exit 1
    }
    foreach ($r in $rules) {
        $app = $r | Get-NetFirewallApplicationFilter -ErrorAction SilentlyContinue
        Write-Host ("Rule: {0} | Enabled={1} | Direction={2} | Action={3} | Profile={4} | Program={5}" -f `
            $r.DisplayName, $r.Enabled, $r.Direction, $r.Action, $r.Profile, $app.Program)
    }
    exit 0
}

if (-not (Test-Admin)) {
    if ($NoElevate) {
        Write-Error 'Administrator rights are required to change Windows Firewall rules. Run PowerShell as Administrator.'
        exit 1
    }
    $exe = if ($ExePath) { (Resolve-Path -LiteralPath $ExePath).Path } else { '' }
    $argList = @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
        '-Action', $Action, '-RuleName', "`"$RuleName`"",
        '-Profiles', ($Profiles -join ','), '-NoElevate'
    )
    if ($exe) { $argList += @('-ExePath', "`"$exe`"") }
    Write-Host 'Requesting administrator rights (UAC prompt)...'
    try {
        $p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList $argList -Wait -PassThru
        exit $p.ExitCode
    } catch {
        Write-Error "Elevation was cancelled or failed: $($_.Exception.Message)"
        exit 1
    }
}

if ($Action -eq 'remove') {
    $existing = @(Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue)
    if ($existing.Count -eq 0) {
        Write-Host "Rule '$RuleName' does not exist."
        exit 0
    }
    $existing | Remove-NetFirewallRule
    Write-Host "Removed firewall rule '$RuleName'."
    exit 0
}

$program = Resolve-OpenWaveExe $ExePath
Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue | Remove-NetFirewallRule
New-NetFirewallRule `
    -DisplayName $RuleName `
    -Description 'OpenWave Desktop: LAN sync (ephemeral port) and PC audio media server (41239); TCP inbound.' `
    -Direction Inbound `
    -Action Allow `
    -Protocol TCP `
    -Program $program `
    -Profile ($Profiles -join ',') `
    -Enabled True | Out-Null
Write-Host "Firewall rule '$RuleName' added for $program (profiles: $($Profiles -join ', '))."
