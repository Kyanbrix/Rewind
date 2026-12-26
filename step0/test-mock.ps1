# Runs every step0.ps1 step against a simulated Windows, so mistakes show up before a real PC does.
# Usage on Linux: pwsh -NoProfile -File step0/test-mock.ps1 -Windows 10   (or 11)
param([ValidateSet('10', '11')][string]$Windows = '11')
$ErrorActionPreference = 'Stop'
$Build = if ($Windows -eq '10') { @('19045', '10.0.19041.1', 9) } else { @('26200', '10.0.26200.1', 9) }
$top = Join-Path ([IO.Path]::GetTempPath()) "rewind-mock-$PID"
New-Item -ItemType Directory -Path $top | Out-Null
$env:SystemDrive = $top
. "$PSScriptRoot/step0.ps1" -Iso "$top/win.iso"
Set-Content "$top/win.iso" 'iso'

$ORIG = '{11111111-1111-1111-1111-111111111111}'
$script:bcd = @{ $ORIG = @{ description = 'Windows 11'; device = 'disk' } }
$script:default = $ORIG; $script:timeout = 30; $script:hibernate = $true; $script:boot = $null
$script:next = 0; $script:failOn = $null; $script:open = @(); $script:fails = 0

function Assert([bool]$Ok, [string]$What) { if ($Ok) { "ok    $What" } else { "FAIL  $What"; $script:fails++ } }
function Invoke-Native { if ($args[1] -contains '/v') { 'osdevice                vhd=[D:]\RewindTest\disks\a.vhdx,locate=custom:22000002' } else { 'osdevice                partition=C:' } }
Assert ((Get-BootVhd) -eq '\RewindTest\disks\a.vhdx') 'finds the running virtual disk in real bcdedit output'
function Get-BootVhd { $script:boot }
function Find-Root { if (Test-Path "$top/RewindTest/step0.json") { Join-Path $top 'RewindTest' } else { throw 'No RewindTest folder found.' } }
function ConvertTo-BcdPath([string]$Path) { 'vhd=' + $Path.Substring($top.Length).Replace('/', '\') }
function Invoke-Check { $true }
function Get-SecureBoot { 'On' }
$script:synced = 0
function Sync-BootPartition { $script:synced++ }
$script:hostBuild = '26200'; $script:isoVersion = '10.0.26200.1'; $script:arch = 9
function Get-ItemProperty { [pscustomobject]@{ EditionID = 'Professional'; CurrentBuildNumber = $script:hostBuild } }
function Mount-DiskImage { param($ImagePath, $Access, [switch]$PassThru) $script:open += "$ImagePath"; [pscustomobject]@{ ImagePath = $ImagePath } }
function Dismount-DiskImage { param($ImagePath) $script:open = @($script:open | Where-Object { $_ -ne "$ImagePath" }) }
function Get-Volume { param([Parameter(ValueFromPipeline)]$In) process { [pscustomobject]@{ DriveLetter = 'I' } } }
function Test-Path {
    param($LiteralPath, [Parameter(Position = 0)]$Path)
    $p = if ($LiteralPath) { $LiteralPath } else { $Path }
    if ($p -eq 'I:\sources\install.wim') { return $true }
    if ($p -match '^[A-Z]:\\') { return $false }
    Microsoft.PowerShell.Management\Test-Path -LiteralPath $p
}
function Get-WindowsImage { param($ImagePath, $Index)
    $all = @([pscustomobject]@{ ImageIndex = 1; EditionId = 'Core'; ImageName = 'Home'; Version = $script:isoVersion; Architecture = $script:arch },
        [pscustomobject]@{ ImageIndex = 6; EditionId = 'Professional'; ImageName = 'Pro'; Version = $script:isoVersion; Architecture = $script:arch })
    if ($Index) { $all | Where-Object ImageIndex -eq $Index } else { $all }
}
function Get-DiskImage { param($ImagePath) [pscustomobject]@{ Number = 7 } }
function Get-Partition { param($DiskNumber) [pscustomobject]@{ Size = 1 } }
function Add-PartitionAccessPath { param($InputObject, $AccessPath) }
function Remove-PartitionAccessPath { param($InputObject, $AccessPath) Remove-Item "$AccessPath/*" }
function Invoke-DiskPart([string[]]$Lines) {
    if ($Lines[0] -notmatch '^create vdisk file="([^"]+)"(?: parent="([^"]+)")?') { throw "bad diskpart: $($Lines[0])" }
    $file = $Matches[1]; $parent = $Matches[2]
    if ($parent -and (Split-Path $file) -ne (Split-Path $parent)) { throw 'the boot manager needs parent and child in one folder' }
    if ($parent -and $script:boot -and $parent.EndsWith('0.vhdx')) { throw 'parent is open' }
    Set-Content -LiteralPath $file -Value "child of $parent"
    if ($Lines -contains 'attach vdisk') { $script:open += $file }
}
function Invoke-Native([string]$Exe, [string[]]$Arguments) {
    $line = "$Exe $($Arguments -join ' ')"
    if ($script:failOn -and $line -like $script:failOn) { throw "simulated failure: $line" }
    switch -Regex ($line) {
        '/enum \{bootmgr\}' { return @('Windows Boot Manager', "timeout                 $script:timeout") }
        '/enum \{default\} /v' { return @('Windows Boot Loader', "identifier              $script:default") }
        '/export' { Set-Content -LiteralPath $Arguments[1] 'bcd'; return }
        '/copy \{current\}' {
            $script:next++; $id = '{{00000000-0000-0000-0000-{0:d12}}}' -f $script:next
            $script:bcd[$id] = @{ description = $Arguments[3]; device = 'disk' }
            return "The entry was successfully copied to $id."
        }
        '/set ' { $script:bcd[$Arguments[1]][$Arguments[2]] = $Arguments[3]; return }
        '/deletevalue' { throw 'element not found' }
        '/delete ' { if (-not $script:bcd.ContainsKey($Arguments[1])) { throw 'no entry' }; $script:bcd.Remove($Arguments[1]); return }
        '/default ' { if (-not $script:bcd.ContainsKey($Arguments[1])) { throw 'no entry' }; $script:default = $Arguments[1]; return }
        '/timeout ' { $script:timeout = [int]$Arguments[1]; return }
        'powercfg.*off' { $script:hibernate = $false; Remove-Item "$top/hiberfil.sys" -ErrorAction Ignore; return }
        'powercfg.*on' { $script:hibernate = $true; return }
        '^dism' { if ($line -notmatch '/Index:6') { throw 'wrong edition index' }; return }
        default { throw "unexpected command: $line" }
    }
}
function Restart-Mock { $d = $script:bcd[$script:default].device; $script:boot = if ($d -eq 'disk') { $null } else { $d.Substring(4) }; Remove-Item "$top/REWIND-*.txt" -ErrorAction Ignore }
function Assert-Original([string]$When) {
    Assert ($script:bcd.Count -eq 1 -and $script:default -eq $ORIG) "$When boot menu is back to the original"
    Assert ($script:timeout -eq 30 -and $script:hibernate) "$When timeout and hibernation are restored"
    Assert (-not (Test-Path "$top/RewindTest")) "$When test folder is gone"
}

try {
    Assert ((Get-WindowsMajor 19045) -eq 10 -and (Get-WindowsMajor 22000) -eq 11 -and (Get-WindowsMajor 9600) -eq 0) 'tells Windows 10 and 11 apart by build'
    foreach ($case in @('19045', '10.0.26200.1', 9), @('26200', '10.0.19041.1', 9), @('19045', '10.0.19041.1', 0)) {
        $script:hostBuild, $script:isoVersion, $script:arch = $case; $threw = $false
        try { Invoke-Install *> $null } catch { $threw = $true }
        Assert ($threw -and -not (Test-Path "$top/RewindTest") -and $script:bcd.Count -eq 1) "refuses PC build $($case[0]) with ISO $($case[1]) arch $($case[2]), changing nothing"
    }
    $script:hostBuild, $script:isoVersion, $script:arch = $Build

    Set-Content "$top/hiberfil.sys" 'x'
    foreach ($bad in '*dism*', '*/export*', '*/set*osdevice*') {
        $script:failOn = $bad; $threw = $false
        try { Invoke-Install *> $null } catch { $threw = $true }
        $script:failOn = $null
        Assert $threw "install reports failure at $bad"
        Assert ($script:default -eq $ORIG -and $script:open.Count -eq 0) "  default unchanged, no disk left attached"
        Assert (@($script:bcd.Values | Where-Object { $_.description -like 'Rewind*' -and $_.device -eq 'disk' }).Count -eq 0) '  no half-made boot entry'
        $Yes = $true; Invoke-Cleanup *> $null
        Assert-Original '  after cleanup:'
        Set-Content "$top/hiberfil.sys" 'x'; $script:hibernate = $true
    }

    Invoke-Install *> $null
    Assert ($script:default -eq $ORIG) 'install keeps the original Windows as default'
    Assert (-not $script:hibernate) 'install turns hibernation off'
    Assert (@($script:bcd.Values | Where-Object device -eq 'vhd=\RewindTest\disks\0.vhdx').Count -eq 1) 'install adds the SETUP entry'

    Invoke-Seal *> $null
    Assert ($script:open.Count -eq 0) 'seal leaves no disk attached'
    Assert (@($script:bcd.Values | Where-Object device -like '*0.vhdx').Count -eq 0) 'seal removes the SETUP entry'
    Assert ((Get-Item "$top/RewindTest/disks/0.vhdx").IsReadOnly) 'seal makes layer 0 read-only'
    Restart-Mock
    Assert ($script:boot -eq '\RewindTest\disks\a.vhdx') 'first boot is session A'
    Assert (Invoke-Verify 6> $null) 'verify passes in A'

    Switch-Session 'template0.vhdx' 'reset' *> $null
    Assert (-not (Invoke-Verify 6> $null)) 'verify fails while the marker is still there'
    Restart-Mock
    Assert ($script:boot -eq '\RewindTest\disks\b.vhdx') 'reset alternates to B'
    Assert (Invoke-Verify 6> $null) 'verify passes in B'
    $threw = $false; try { Invoke-Cleanup *> $null } catch { $threw = $true }
    Assert $threw 'cleanup refuses to run from a session'
    Assert ($script:synced -gt 0) 'the boot default is written to the disk'

    Switch-Session 'template1.vhdx' 'commit' *> $null
    Assert (-not (Test-Path "$top/RewindTest/disks/probe.vhdx")) 'commit leaves no probe file'
    Restart-Mock
    Assert ((Get-Content "$top/RewindTest/disks/a.vhdx") -match '1\.vhdx') 'commit moves A onto layer 1'
    Assert (-not (Invoke-Verify 6> $null)) 'verify fails when the update is missing'
    Set-Content "$top/REWIND-LAYER1.txt" 'x'
    Assert (Invoke-Verify 6> $null) 'verify passes when the update is present'

    $script:boot = $null; $Yes = $true
    Invoke-Cleanup *> $null
    Assert-Original 'final cleanup:'

    Set-Content "$top/hiberfil.sys" 'x'; $script:hibernate = $true; $script:repaired = 0
    function New-WindowsCapture([string]$Root, $Config) { Set-Content (Join-Path $Root 'capture.wim') 'w'; Join-Path $Root 'capture.wim' }
    function Repair-CopiedWindows([string]$Letter) { $script:repaired++ }
    function Get-WindowsImage { param($ImagePath, $Index) [pscustomobject]@{ ImageIndex = 6; ImageName = 'Rewind'; ImageSize = $script:size } }
    $CopyThisPC = $true; $Iso = ''
    $script:size = 500GB; $threw = $false; try { Invoke-Install *> $null } catch { $threw = $true }
    Assert ($threw -and -not (Test-Path "$top/RewindTest/capture.wim")) 'copy: refuses a Windows that does not fit, removes the temporary file'
    Invoke-Cleanup *> $null
    Assert-Original '  after cleanup:'
    $script:size = 20GB; Set-Content "$top/hiberfil.sys" 'x'; $script:hibernate = $true
    Invoke-Install *> $null
    Assert ($script:repaired -eq 1 -and -not (Test-Path "$top/RewindTest/capture.wim")) 'copy: fixes drive letters and removes the temporary file'
    Assert ($script:default -eq $ORIG -and $script:open.Count -eq 0) 'copy: default unchanged, no disk left attached'
}
finally { Remove-Item -LiteralPath $top -Recurse -Force }
if ($script:fails) { "$script:fails FAILED"; exit 1 } else { 'ALL PASSED' }
