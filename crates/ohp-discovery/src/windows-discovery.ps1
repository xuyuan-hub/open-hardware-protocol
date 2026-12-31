# Read one live PnP snapshot. A USB port locates a printer node, never its identity.
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$ErrorActionPreference='Stop'
$present=@{}
$ports=@{}
$byPort=@{}
foreach ($node in Get-PnpDevice -PresentOnly) {
  $key=$node.InstanceId
  if (!$key) {continue}
  $present[$key]=$node
  if ($key -notmatch '^USBPRINT\\') {continue}
  $path='HKLM:\SYSTEM\CurrentControlSet\Enum\'+$key+'\Device Parameters'
  $port=(Get-ItemProperty -LiteralPath $path -Name PortName -ErrorAction SilentlyContinue).PortName
  if ($key -match '[\\&](USB[0-9]+)$') {
    if ($port -and $port -ne $Matches[1]) {
      $ports[$key]='conflict'
      continue
    }
    $port=$Matches[1]
  }
  if ($port -match '^USB[0-9]+$') {
    $ports[$key]=$port
    $byPort[$port]+= @($key)
  }
}

function Get-PhysicalDevice($id,$expectedPort) {
  for ($i=0; $i -lt 6 -and $id -and $present.ContainsKey($id); $i++) {
    if ($expectedPort -and $ports[$id] -and $ports[$id] -ne $expectedPort) {return $false}
    if ($id -match '^USB\\VID_[0-9A-F]{4}&PID_[0-9A-F]{4}\\[^\\]+$') {
      $caps=(Get-PnpDeviceProperty -InstanceId $id -KeyName DEVPKEY_Device_Capabilities -ErrorAction SilentlyContinue).Data
      if ($caps -band 16) {return $id}
      return
    }
    if ($id -notmatch '^(USBPRINT|SWD\\PRINTENUM|USB\\VID_[^\\]+&MI_[0-9A-F]{2})\\') {return}
    $id=(Get-PnpDeviceProperty -InstanceId $id -KeyName DEVPKEY_Device_Parent -ErrorAction SilentlyContinue).Data
  }
}

function Get-PrinterIdentity($q) {
  $port=$q.PortName
  if ($port -notmatch '^USB[0-9]+$' -or $q.Name -match '\\') {return}
  $nodes=$byPort[$port]
  if ($nodes.Count -gt 1) {return}
  $path='HKLM:\SYSTEM\CurrentControlSet\Control\Print\Printers\'+$q.Name
  $saved=(Get-ItemProperty -LiteralPath $path -Name PNPDeviceID -ErrorAction SilentlyContinue).PNPDeviceID
  $found=$null
  if ($nodes) {
    $found=Get-PhysicalDevice $nodes[0] $port
    if (!$found) {return}
  }
  foreach ($link in @($q.PNPDeviceID,$saved)) {
    if (!$link -or !$present.ContainsKey($link)) {continue}
    $device=Get-PhysicalDevice $link $port
    # A live parent belongs to another port. Ignore the entire association.
    if ($device -is [bool]) {return}
    if (!$device) {continue}
    if ($found -and $found -ne $device) {return}
    $found=$device
  }
  return $found
}

# A stopped print spooler must not hide independent PnP devices.
$printerError=$null
try { $queues=@(Get-CimInstance Win32_Printer) }
catch { $printerError=$_; $queues=@() }
$devices=@(
  foreach ($q in $queues) {
    if ($q.PortName -notmatch '^(USB[0-9]+$|IP_|WSD-)') {continue}
    $id=Get-PrinterIdentity $q
    if ($id -isnot [string]) { $id=$null }
    @{id=$id;model=$q.DriverName;queue=$q.Name;port=$q.PortName;kind='label_printer';ready=(!$q.WorkOffline -and $q.PrinterStatus -notin 6,7)}
  }
  foreach ($d in $present.Values) {
    if ($d.Class -notin 'Camera','Ports') {continue}
    $id=Get-PhysicalDevice $d.InstanceId
    # Windows PowerShell can serialize an empty pipeline as an object.
    if ($id -isnot [string]) { $id=$null }
    $port=$null
    if ($d.Class -eq 'Ports' -and $d.InstanceId -match '^(USB|FTDIBUS)\\') {
      $key='HKLM:\SYSTEM\CurrentControlSet\Enum\'+$d.InstanceId+'\Device Parameters'
      $port=(Get-ItemProperty -LiteralPath $key -Name PortName -ErrorAction SilentlyContinue).PortName
    }
    if ($id -or $port -match '^COM[0-9]+$') {
      if ($port -is [string]) { $port=$port.ToUpperInvariant() }
      $kind=if ($d.Class -eq 'Camera') {'camera'} else {'serial'}
      $model=$d.FriendlyName -replace '\s*\(COM[0-9]+\)$',''
      @{id=$id;model=$model;queue='';port=$port;kind=$kind;ready=($d.Status -eq 'OK')}
    }
  }
)
if ($printerError -and !$devices.Count) { throw $printerError }
ConvertTo-Json -InputObject $devices -Compress
