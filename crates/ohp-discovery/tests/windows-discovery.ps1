$ErrorActionPreference='Stop'
$a='USBPRINT\EXAMPLE_320\6&1&0&USB001'
$b='USBPRINT\EXAMPLE_320\6&2&0&USB002'
$one='USB\VID_ABCD&PID_0102\ZX-1902'
$two='USB\VID_ABCD&PID_0102\ZX-1903'
$q1=@{Name='Printer A';PortName='USB001';DriverName='Example Label Printer';PNPDeviceID=$null}
$q2=@{Name='Printer B';PortName='USB002';DriverName='Example Label Printer';PNPDeviceID=''}
$queues=@($q1,$q2)
$parents=@{$a=$one;$b=$two}
$presentIds=@($a,$b,$one,$two)
$printKeys=@{}
$cap=16
function Get-CimInstance($ClassName) {
  if ($ClassName -ne 'Win32_Printer') {throw 'Unexpected class'}
  $queues
}
function Get-PnpDevice([switch]$PresentOnly,$Class,$InstanceId) {
  if (!$PresentOnly) {throw 'Expected only present devices'}
  foreach ($key in $presentIds) {
    if (!$Class -and (!$InstanceId -or $key -eq $InstanceId)) { @{InstanceId=$key;Class='Printer'} }
  }
}
function Get-PnpDeviceProperty($InstanceId,$KeyName) {
  if ($KeyName -eq 'DEVPKEY_Device_Capabilities') {return @{Data=$cap}}
  @{Data=$parents[$InstanceId]}
}
function Get-ItemProperty($LiteralPath,$Name) {
  $printKeys[$LiteralPath]
}

function Scan {
  $json=& "$PSScriptRoot/../src/windows-discovery.ps1"
  # Windows PowerShell 5 returns the JSON array as one pipeline item.
  foreach ($row in ($json | ConvertFrom-Json)) { $row }
}
function Check($label,$expected) {
  $rows=@(Scan)
  if ($rows.Count -ne $expected.Count) {throw "$label - missing queue"}
  for ($i=0; $i -lt $rows.Count; $i++) {
    if ($rows[$i].queue -ne $queues[$i].Name -or $rows[$i].id -ne $expected[$i]) {
      throw "$label - unexpected identity"
    }
  }
  Write-Output "OK $label"
}

Check 'two identical printers without WMI or queue registry links' @($one,$two)
$parents=@{$a=$two;$b=$one}
Check 'swap USB ports' @($two,$one)
$cap=0
Check 'no unique serial capability' @($null,$null)
$cap=16
$presentIds=@($a,$b,$one)
Check 'disconnected USB parent' @($null,$one)
$presentIds=@($a,$b,$one,$two)
$swd='SWD\PRINTENUM\{D1}'
$parents[$swd]=$b
$presentIds+=$swd
$q1.PNPDeviceID=$swd
Check 'stale print queue link to another port' @($null,$one)
$q1.PNPDeviceID=$null
$extra='USBPRINT\OTHER\3&9&0&USB002'
$presentIds+=$extra
Check 'two live nodes for one port' @($two,$null)
$child='USBPRINT\EXAMPLE_320\7&2&0&PRINTER'
$other='USBPRINT\EXAMPLE_320\7&3&0&PRINTER'
$presentIds=@($child,$other,$one,$two)
$parents=@{$child=$one;$other=$two}
$printKeys=@{'HKLM:\SYSTEM\CurrentControlSet\Enum\USBPRINT\EXAMPLE_320\7&2&0&PRINTER\Device Parameters'=@{PortName='USB001'}}
Check 'port in device parameters only' @($one,$null)
$printKeys=@{'HKLM:\SYSTEM\CurrentControlSet\Control\Print\Printers\Printer A'=@{PNPDeviceID=$child}}
$q2.PNPDeviceID=$other
Check 'registry only and WMI only' @($one,$two)
$q1.PNPDeviceID=$other
Check 'conflicting registry and WMI identity' @($null,$two)
$presentIds=@($other,$one,$two)
Check 'ignore stale registry node' @($two,$two)
$queues=@()
if (@(Scan).Count) {throw 'expected empty inventory'}
function Get-CimInstance {throw 'mock printer service failure'}
try {
  Scan
  throw 'failed query treated as empty inventory'
} catch {
  if ($_.Exception.Message -ne 'mock printer service failure') {throw}
}
Write-Output 'OK empty inventory and scan error are distinct'
