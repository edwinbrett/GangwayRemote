# Stands in for other Windows computers, which the tests can't have. Read by the app's scripts
# through GANGWAY_POWERSHELL_SETUP. This computer is managed for real, as long as nothing connects.
function Write-Log($text) { [IO.File]::AppendAllText("$PSLog", "$text`n") }
$global:PSLog = $env:GANGWAY_POWERSHELL_LOG

function New-PSSession {
    [CmdletBinding()] param($ComputerName, $Port, [switch]$UseSSL, $Credential, $SessionOption)
    # Real, and refused before anything is sent.
    if ($ComputerName -like '127.*') { return Microsoft.PowerShell.Core\New-PSSession @PSBoundParameters }
    $password = if ($Credential) { $Credential.GetNetworkCredential().Password }
    Write-Log "connect $ComputerName port=$Port ssl=$UseSSL user=$($Credential.UserName) password=$($password -eq 'pass')"
    # The way through a jump host.
    if ($ComputerName -eq 'localhost') {
        $client = New-Object Net.WebClient
        $client.Proxy = $null
        Write-Log "reached $($client.DownloadString("http://localhost:$Port/")) name=$(-not $SessionOption.SkipCNCheck)"
    }
    if ($Credential -and $password -ne 'pass') {
        throw (New-Object Management.Automation.ErrorRecord (New-Object Exception 'Access is denied.'), 'LogonFailure', 'OpenError', $null)
    }

    $global:VMs = @(
        [pscustomobject]@{ Id = [guid]'11111111-1111-1111-1111-111111111111'; Name = 'web01'; State = 'Running'; Status = 'Operating normally'; CPUUsage = 7; MemoryAssigned = 4294967296; Uptime = [timespan]'3.04:00:00'; NetworkAdapters = @([pscustomobject]@{ IPAddresses = '10.0.0.21', 'fe80::1' }) }
        [pscustomobject]@{ Id = [guid]'22222222-2222-2222-2222-222222222222'; Name = 'db01'; State = 'Off'; Status = 'Operating normally'; CPUUsage = 0; MemoryAssigned = 0; Uptime = [timespan]0; NetworkAdapters = @() }
    )
    function global:Get-VM($Id) { $global:VMs | Where-Object { -not $Id -or "$($_.Id)" -eq $Id } }
    function global:Start-VM($VM) { Write-Log "start $($VM.Name)"; $VM.State = 'Running'; $VM.MemoryAssigned = 2147483648; $VM.Uptime = [timespan]'00:00:05' }
    function global:Stop-VM($VM, [switch]$TurnOff, [switch]$Force, [switch]$AsJob) { Write-Log "stop $($VM.Name) off=$TurnOff"; $VM.State = 'Off'; if ($AsJob) { Start-Job { } } }
    function global:Checkpoint-VM($VM) { throw 'There is not enough space on the disk.' }

    $global:Fake = [ordered]@{
        spool = [pscustomobject]@{ Name = 'spool'; DisplayName = 'Print queue'; State = 'Running'; StartMode = 'Auto'; DelayedAutoStart = $true; StartName = 'LocalSystem'; Description = "$([char]0xDC)nicode `"quoted`"" }
        fax   = [pscustomobject]@{ Name = 'fax'; DisplayName = 'Fax'; State = 'Running'; StartMode = 'Manual'; DelayedAutoStart = $false; StartName = 'NT AUTHORITY\NetworkService'; Description = '' }
        old   = [pscustomobject]@{ Name = 'old'; DisplayName = 'Old thing'; State = 'Stopped'; StartMode = 'Disabled'; DelayedAutoStart = $false; StartName = 'LocalSystem'; Description = '' }
    }
    function global:Get-CimInstance($ClassName) { $global:Fake.Values }
    function global:Get-Service($Name) {
        $dependents = @(if ($Name -eq 'spool') { [pscustomobject]@{ Name = 'fax'; DisplayName = 'Fax'; Status = $global:Fake.fax.State } })
        [pscustomobject]@{ Name = $Name; DisplayName = $global:Fake[$Name].DisplayName; DependentServices = $dependents }
    }
    function global:Start-Service($InputObject) { Write-Log "start $($InputObject.Name)"; $global:Fake[$InputObject.Name].State = 'Running' }
    function global:Stop-Service($InputObject, [switch]$Force) {
        Write-Log "stop $($InputObject.Name)"
        # As a service that warns while it takes its time.
        Write-Warning 'Waiting for the service to stop...'
        foreach ($d in $InputObject.DependentServices) { $global:Fake[$d.Name].State = 'Stopped' }
        $global:Fake[$InputObject.Name].State = 'Stopped'
    }
    function global:Get-WinEvent($ListLog, $FilterHashtable, $MaxEvents, $ErrorAction) {
        if ($ListLog) { return [pscustomobject]@{ LogName = 'Fake/Operational'; RecordCount = 1; LogType = 'Operational' } }
        Write-Log "events $($FilterHashtable.LogName) level=$($FilterHashtable.Level -join '+') max=$MaxEvents"
        foreach ($n in $MaxEvents..1) {
            if ($FilterHashtable.Level -and $n % 2) { continue }
            [pscustomobject]@{
                RecordId = $n; Id = 7000 + $n % 5; Level = $(if ($n % 2) { 4 } else { 2 }); ProviderName = 'Disk "tools"'; Keywords = 0
                TimeCreated = [datetime]'2026-03-04T05:06:07Z'; Message = "Record $n <b>says</b> $([char]0xFC)`r`nSecond line"; Properties = @()
            }
        }
    }
    [pscustomobject]@{ State = 'Opened' }
}

function Invoke-Command($Session, $ScriptBlock, $ArgumentList) {
    if (Test-Path "$PSLog.cut") {
        Remove-Item "$PSLog.cut"
        $Session.State = 'Broken'
        throw (New-Object Management.Automation.ErrorRecord (New-Object Exception 'The network went away.'), 'PSSessionStateBroken', 'OpenError', $null)
    }
    & $ScriptBlock @ArgumentList
}

# A session in another process, which the console treats like one on another computer.
function Enter-PSSession($Session) {
    $other = Start-Process powershell.exe '-NoProfile -Command Start-Sleep 90' -WindowStyle Hidden -PassThru
    Write-Log "other $($other.Id)"
    Start-Sleep -Milliseconds 1500
    Enter-PSHostProcess -Id $other.Id
}
