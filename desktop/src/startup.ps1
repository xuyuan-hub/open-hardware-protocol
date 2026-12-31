$ErrorActionPreference = 'Stop'
$owner = '@USER@'
$exe = '@PATH@'
$task = 'OHP Desktop'
$old = Get-ScheduledTask -TaskPath '\' -TaskName $task -ErrorAction SilentlyContinue
if ($old -and ($old.Actions.Execute -ne $exe)) { throw 'OHP is configured for a different user.' }
if ('@ACTION@' -eq 'disable') {
    if ($old) { Unregister-ScheduledTask -TaskName $task -TaskPath '\' -Confirm:$false }
} else {
    $start = New-ScheduledTaskTrigger -AtStartup
    $identity = New-ScheduledTaskPrincipal -UserId $owner -LogonType S4U -RunLevel Limited
    $action = New-ScheduledTaskAction -Execute $exe -Argument '--background'
    $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 10 -RestartInterval (New-TimeSpan -Minutes 1) -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskName $task -TaskPath '\' -Trigger $start -Principal $identity -Settings $settings -Action $action -Description 'OHP device service' -Force | Out-Null
}
