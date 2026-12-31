# Exercise the shipped script under Windows PowerShell without accessing a real device.
$ErrorActionPreference = 'Stop'
function Get-PnpDevice {
    param([switch]$PresentOnly)
    foreach ($n in 4,5) {
        [pscustomobject]@{Class='Ports'; InstanceId="USB\VID_067B&PID_2303\PORT$n"; Status='OK'; FriendlyName="USB Serial (COM$n)"}
    }
}
function Get-CimInstance { throw 'Simulated print service unavailable' }
function Get-PnpDeviceProperty { @{Data=0} }
function Get-ItemProperty {
    param($LiteralPath,$Name)
    if ($LiteralPath -match 'PORT([45])\\Device Parameters$') { @{PortName="com"+$Matches[1]} }
}
$items = (& "$PSScriptRoot\..\crates\ohp-discovery\src\windows-discovery.ps1") | ConvertFrom-Json
if ($items.Count -ne 2 -or (($items.port | Sort-Object) -join ',') -ne 'COM4,COM5') {
    throw 'Expected two distinct USB serial ports'
}
foreach ($item in $items) {
    if ($item.id -or $item.kind -ne 'serial' -or !$item.ready -or $item.model -ne 'USB Serial') {
        throw ("Unexpected simulated COM device: " + ($item | ConvertTo-Json -Compress))
    }
}
