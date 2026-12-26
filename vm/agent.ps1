# Test VMs only. Runs commands sent by vm.py over the virtual serial port.
$port = New-Object System.IO.Ports.SerialPort 'COM1', 115200
$port.NewLine = "`n"
$port.Open()
while ($true) {
    $id, $data = $port.ReadLine().Trim() -split ' ', 2
    if (-not $data) { continue }
    $status = 'OK'
    try {
        $command = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($data))
        $text = Invoke-Expression $command *>&1 | Out-String -Width 200
    }
    catch { $status = 'ERR'; $text = "$_`n$($_.ScriptStackTrace)" }
    $port.WriteLine("$id $status " + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("$text ")))
}
