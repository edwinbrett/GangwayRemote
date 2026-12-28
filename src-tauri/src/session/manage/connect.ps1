$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$WarningPreference = 'SilentlyContinue'

# Opens a session on another computer. The target has no user name for the account Windows is signed in with.
function Connect-Target($target) {
    $options = @{
        ComputerName  = $target.host
        SessionOption = New-PSSessionOption -OpenTimeout 30000 -CancelTimeout 5000
        ErrorAction   = 'Stop'
    }
    if ($target.port -ne 5985) { $options.Port = $target.port }
    if ($target.tunnel) {
        # Through a jump host. The certificate is for the computer's own name, not for this one.
        $options.ComputerName = 'localhost'
        $options.Port = $target.tunnel
        $options.SessionOption.SkipCNCheck = $true
    }
    if ($target.port -eq 5986) { $options.UseSSL = $true }
    if ($target.username) {
        $secret = New-Object Security.SecureString
        foreach ($c in $target.password.ToCharArray()) { $secret.AppendChar($c) }
        $options.Credential = New-Object Management.Automation.PSCredential($target.username, $secret)
    }
    New-PSSession @options
}

function Format-Failure($record) {
    $failed = @{ code = ("$($record.FullyQualifiedErrorId)" -split ',')[0]; message = "$($record.Exception.Message)" }
    ConvertTo-Json -Compress @{ failed = $failed }
}
