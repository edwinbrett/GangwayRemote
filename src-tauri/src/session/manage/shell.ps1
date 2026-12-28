# Runs in the tab's terminal. The app hands over the target through a pipe, so that no password is
# in the command line or on screen.
$pipe = New-Object IO.Pipes.NamedPipeClientStream('.', $PipeName, [IO.Pipes.PipeDirection]::InOut)
$pipe.Connect(15000)
$writer = New-Object IO.StreamWriter($pipe)
$writer.AutoFlush = $true
try {
    $global:GangwaySession = Connect-Target ((New-Object IO.StreamReader($pipe)).ReadLine() | ConvertFrom-Json)
    $writer.WriteLine('{"ready":true}')
} catch {
    $writer.WriteLine((Format-Failure $_))
    [Environment]::Exit(1)
}

# This computer's own prompt only appears once the other's is left. Nothing typed after that may
# run here by mistake.
function global:prompt {
    [Environment]::Exit($(if ("$($GangwaySession.State)" -eq 'Opened') { 0 } else { 3 }))
}
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'Continue'
$WarningPreference = 'Continue'
Remove-Item Function:Connect-Target, Function:Format-Failure
Enter-PSSession -Session $GangwaySession
