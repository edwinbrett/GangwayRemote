# Answers the services and Hyper-V tabs: one line of JSON for each line of JSON it gets.
$utf8 = New-Object Text.UTF8Encoding $false
$reader = New-Object IO.StreamReader([Console]::OpenStandardInput(), $utf8)
$writer = New-Object IO.StreamWriter([Console]::OpenStandardOutput(), $utf8)
$writer.AutoFlush = $true

# Runs on the computer being managed, and returns JSON.
$work = {
    param($kind, $action, $id, $value, $local)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $WarningPreference = 'SilentlyContinue'
    $ConfirmPreference = 'None'

    function Get-Items {
        if ($kind -eq 'services') {
            Get-CimInstance Win32_Service | ForEach-Object {
                @{
                    id = $_.Name; name = "$($_.DisplayName)"; state = "$($_.State)"; mode = "$($_.StartMode)"
                    delayed = [bool]$_.DelayedAutoStart; account = "$($_.StartName)"; about = "$($_.Description)"
                }
            }
        } else {
            Get-VM | ForEach-Object {
                @{
                    id = "$($_.Id)"; name = "$($_.Name)"; state = "$($_.State)"; status = "$($_.Status)"
                    cpu = [int]$_.CPUUsage; memory = [long]$_.MemoryAssigned; uptime = [long]$_.Uptime.TotalSeconds
                    addresses = @($_.NetworkAdapters | ForEach-Object { $_.IPAddresses } | Where-Object { $_ } | ForEach-Object { "$_" })
                }
            }
        }
    }

    function Invoke-ServiceAction {
        $service = Get-Service -Name ([Management.Automation.WildcardPattern]::Escape($id))
        # Every one that needs it, the last to stop first.
        $dependents = @($service.DependentServices | Where-Object { "$($_.Status)" -ne 'Stopped' })
        switch ($action) {
            'dependents' { return @($dependents | ForEach-Object { "$($_.DisplayName)" }) }
            'start' { Start-Service -InputObject $service }
            'stop' { Stop-Service -InputObject $service -Force }
            'restart' {
                Stop-Service -InputObject $service -Force
                Start-Service -InputObject $service
                [array]::Reverse($dependents)
                foreach ($d in $dependents) { Start-Service -InputObject $d }
            }
            'mode' {
                # Set-Service doesn't know the delayed start.
                $said = & "$env:windir\System32\sc.exe" config $id start= $value
                if ($LASTEXITCODE -eq 5) { throw (New-Object ComponentModel.Win32Exception 5) }
                if ($LASTEXITCODE) { throw ("$($said -join ' ')".Trim()) }
            }
            default { throw "Unknown action $action" }
        }
    }

    function Invoke-MachineAction {
        $vm = Get-VM -Id $id
        switch ($action) {
            'start' { Start-VM -VM $vm }
            'shutdown' {
                # Takes as long as the machine does. Problems show up right away.
                $job = Stop-VM -VM $vm -Force -AsJob
                if (Wait-Job $job -Timeout 3) { Receive-Job $job | Out-Null }
            }
            'off' { Stop-VM -VM $vm -TurnOff -Force }
            'save' { Save-VM -VM $vm }
            'pause' { Suspend-VM -VM $vm }
            'resume' { Resume-VM -VM $vm }
            'reset' { Restart-VM -VM $vm -Force }
            'checkpoint' { Checkpoint-VM -VM $vm }
            default { throw "Unknown action $action" }
        }
    }

    try {
        $said = @()
        if ($action -ne 'list') { $said = @(if ($kind -eq 'services') { Invoke-ServiceAction } else { Invoke-MachineAction }) }
        if ($action -eq 'dependents') {
            $answer = @{ dependents = $said }
        } else {
            $answer = @{ items = @(Get-Items) }
        }
    } catch {
        $cause = $_.Exception.GetBaseException()
        $message = "$($_.Exception.Message)"
        $denied = "$($cause.NativeErrorCode)" -in '5', 'AccessDenied' -or $cause -is [UnauthorizedAccessException]
        if ($kind -eq 'hyperv' -and $_.FullyQualifiedErrorId -like 'CommandNotFoundException*') {
            $message = 'Hyper-V, or its PowerShell module, is not installed on that computer.'
        }
        if ($denied) {
            $message = "Windows didn't allow this. " + $(
                if ($local) { 'Run Gangway Remote as administrator to manage this computer.' }
                else { 'The account needs to be an administrator there.' }) + $(
                if ($kind -eq 'hyperv') { ' Being in the group Hyper-V Administrators is enough too.' })
        }
        $answer = @{ error = $message }
    }
    ConvertTo-Json -InputObject $answer -Compress -Depth 4
}

$target = $reader.ReadLine() | ConvertFrom-Json
$session = $null
try {
    if (-not $target.local) { $session = Connect-Target $target }
    $writer.WriteLine('{"ready":true}')
} catch {
    $writer.WriteLine((Format-Failure $_))
    exit 1
}

while ($null -ne ($line = $reader.ReadLine())) {
    $asked = $line | ConvertFrom-Json
    try {
        if ($asked.action -eq 'console') {
            # Windows' own viewer. The name comes from the other computer, and only the id counts.
            $name = "$($asked.value)" -replace '["\\]', ''
            Start-Process "$env:windir\System32\vmconnect.exe" -ArgumentList $target.host, "`"$name`"", '-G', ([guid]$asked.id)
            $answer = '{}'
        } else {
            $values = $target.kind, $asked.action, $asked.id, $asked.value, $target.local
            $answer = if ($session) { Invoke-Command -Session $session -ScriptBlock $work -ArgumentList $values } else { & $work @values }
            $answer = "$(@($answer)[-1])"
        }
    } catch {
        if ($session -and "$($session.State)" -ne 'Opened') {
            $writer.WriteLine((Format-Failure $_))
            exit 3
        }
        $answer = ConvertTo-Json -Compress @{ error = "$($_.Exception.Message)" }
    }
    $writer.WriteLine('{"request":' + [long]$asked.request + ',"answer":' + $answer + '}')
}
