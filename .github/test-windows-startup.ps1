# Validate the actual native task definition in memory. No task is registered.
$ErrorActionPreference = 'Stop'
$source = Get-Content -Raw -Encoding UTF8 desktop/src/startup.ps1
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$program = 'C:\Users\OHP Test\OHP\startup\ohp.exe'
$script:created = $false
function Get-ScheduledTask { return $null }
function Register-ScheduledTask {
    param($TaskName,$TaskPath,$Trigger,$Principal,$Settings,$Action,$Description,[switch]$Force)
    if ([string]$Principal.LogonType -notin 'S4U','2' -or [string]$Principal.RunLevel -notin 'Limited','0') { throw 'wrong principal' }
    if ($Trigger.CimClass.CimClassName -ne 'MSFT_TaskBootTrigger') { throw 'not a boot trigger' }
    if ($Action.Execute -ne $program -or $Action.Arguments -ne '--background') { throw 'wrong command' }
    if ([Xml.XmlConvert]::ToTimeSpan($Settings.ExecutionTimeLimit) -ne [TimeSpan]::Zero -or $Settings.RestartCount -ne 10) { throw 'wrong restart policy' }
    $script:created = $true
}
$source = $source.Replace('@USER@',$sid).Replace('@PATH@',$program).Replace('@ACTION@','enable')
& ([scriptblock]::Create($source))
if (-not $script:created) { throw 'missing startup job' }
Write-Host 'Boot task uses a limited user, no interactive logon or time limit.'
