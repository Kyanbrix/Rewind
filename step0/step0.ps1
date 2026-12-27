# Rewind step 0: prove the VHDX reset idea by hand. Throwaway test script, not the tool.
# Run from an administrator PowerShell. See README.md for the order of the steps.
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet('check', 'install', 'seal', 'status', 'reset', 'commit', 'verify', 'cleanup')]
    [string]$Step = 'check',
    [string]$Iso,
    [switch]$CopyThisPC,
    [string[]]$KeepOutside = @(),
    [string]$EditionId,
    [ValidateRange(30, 500)][int]$SizeGB = 64,
    [string]$Unattend,
    [ValidateSet('none', 'fast')][string]$Compress = 'fast',
    [switch]$Yes
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$FolderName = 'RewindTest'
$GuidPattern = '\{[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\}'

# ---------- helpers ----------

function Invoke-Native([string]$Exe, [string[]]$Arguments) {
    # Windows PowerShell turns redirected stderr into a terminating error under 'Stop'.
    $ErrorActionPreference = 'Continue'
    $out = @(& $Exe @Arguments 2>&1 | ForEach-Object { "$_" })
    if ($LASTEXITCODE -ne 0) {
        throw "$Exe $($Arguments -join ' ') failed with code ${LASTEXITCODE}:`n$($out -join "`n")"
    }
    $out
}

function Invoke-DiskPart([string[]]$Lines) {
    $file = [IO.Path]::GetTempFileName()
    try {
        Set-Content -LiteralPath $file -Value $Lines -Encoding ASCII
        Invoke-Native 'diskpart.exe' @('/s', $file)
    }
    finally { Remove-Item -LiteralPath $file -Force }
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    ([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-BootVhd {
    # The file Windows is running from, such as \RewindTest\disks\a.vhdx, or $null on a normal disk.
    # Without /v, bcdedit shows 'partition=C:' for the running entry even when it is a virtual disk.
    foreach ($line in (Invoke-Native 'bcdedit.exe' @('/enum', '{current}', '/v'))) {
        if ($line -match 'vhd=\[[^\]]*\](\\[^,]+)') { return $Matches[1].Trim() }
    }
    $null
}

function Get-FirstGuid([string[]]$Lines) {
    $m = [regex]::Match(($Lines -join "`n"), $GuidPattern)
    if (-not $m.Success) { throw "No boot entry id in: $($Lines -join ' ')" }
    $m.Value
}

function Find-Root {
    foreach ($drive in [IO.DriveInfo]::GetDrives()) {
        if ($drive.DriveType -ne 'Fixed' -or -not $drive.IsReady) { continue }
        $root = Join-Path $drive.RootDirectory.FullName $FolderName
        if (Test-Path -LiteralPath (Join-Path $root 'step0.json')) { return $root }
    }
    throw "No $FolderName folder found. Run 'install' first."
}

function Read-Config([string]$Root) {
    Get-Content -LiteralPath (Join-Path $Root 'step0.json') -Raw | ConvertFrom-Json
}

function Save-Config([string]$Root, $Config) {
    $path = Join-Path $Root 'step0.json'
    Set-Content -LiteralPath "$path.tmp" -Value ($Config | ConvertTo-Json) -Encoding ASCII
    Sync-File "$path.tmp"
    Move-Item -LiteralPath "$path.tmp" -Destination $path -Force
}

function Sync-File([string]$Path) {
    $stream = [IO.File]::Open($Path, 'Open', 'ReadWrite', 'None')
    try { $stream.Flush($true) } finally { $stream.Dispose() }
}

function Copy-Safely([string]$From, [string]$To) {
    Copy-Item -LiteralPath $From -Destination "$To.tmp" -Force
    Set-ItemProperty -LiteralPath "$To.tmp" -Name IsReadOnly -Value $false
    Sync-File "$To.tmp"
    Move-Item -LiteralPath "$To.tmp" -Destination $To -Force
    Sync-File $To
}

function New-ChildDisk([string]$Path, [string]$Parent) {
    Invoke-DiskPart @("create vdisk file=`"$Path`" parent=`"$Parent`"") | Out-Null
    if (-not (Test-Path -LiteralPath $Path)) { throw "diskpart did not create $Path" }
}

function ConvertTo-BcdPath([string]$Path) {
    # C:\RewindTest\x.vhdx -> vhd=[C:]\RewindTest\x.vhdx
    'vhd=[{0}]{1}' -f $Path.Substring(0, 2), $Path.Substring(2)
}

function New-BootEntry([string]$Name, [string]$VhdPath) {
    $id = Get-FirstGuid (Invoke-Native 'bcdedit.exe' @('/copy', '{current}', '/d', $Name))
    $target = ConvertTo-BcdPath $VhdPath
    try {
        Invoke-Native 'bcdedit.exe' @('/set', $id, 'device', $target) | Out-Null
        Invoke-Native 'bcdedit.exe' @('/set', $id, 'osdevice', $target) | Out-Null
        # The copy points at the original Windows' recovery system. A failed test boot must not start it.
        Invoke-Native 'bcdedit.exe' @('/set', $id, 'recoveryenabled', 'No') | Out-Null
        try { Invoke-Native 'bcdedit.exe' @('/deletevalue', $id, 'recoverysequence') | Out-Null }
        catch { Write-Verbose 'No recoverysequence to remove.' }
    }
    catch {
        # Never leave an entry behind that still points at the original Windows.
        Invoke-Native 'bcdedit.exe' @('/delete', $id) | Out-Null
        throw
    }
    $id
}

function Sync-BootPartition {
    # bcdedit returns before its change is on the disk. A power cut within seconds would bring back the old default.
    # The boot settings are a registry hive: write the hive out first, then flush the volume it is on.
    if (-not ('RewindTest.Native' -as [type])) {
        Add-Type -Namespace RewindTest -Name Native -MemberDefinition '[DllImport("advapi32.dll")] public static extern int RegFlushKey(Microsoft.Win32.SafeHandles.SafeRegistryHandle key);'
    }
    $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('BCD00000000')
    try { $code = [RewindTest.Native]::RegFlushKey($key.Handle) } finally { $key.Dispose() }
    if ($code -ne 0) { throw "The boot settings could not be written to the disk (code $code)." }
    foreach ($part in @(Get-Partition | Where-Object GptType -eq '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}')) {
        Write-VolumeCache -Path ($part.AccessPaths | Where-Object { $_ -like '\\?\Volume*' } | Select-Object -First 1)
    }
}

function Set-DefaultEntry([string]$Id) {
    Invoke-Native 'bcdedit.exe' @('/default', $Id) | Out-Null
    Sync-BootPartition
}

function Assert-OriginalWindows {
    if (Get-BootVhd) { throw 'Restart and choose your original Windows first. This step cannot run from a test disk.' }
}

function Get-Session([string]$BootVhd) {
    if ($BootVhd -match "^\\$FolderName\\disks\\([ab])\.vhdx$") { return $Matches[1].ToLower() }
    throw "This step must run from test session A or B. Windows is running from: $(if ($BootVhd) { $BootVhd } else { 'the original disk' })"
}

function Get-WindowsMajor([int]$Build) {
    # Windows 11 still calls itself "Windows 10" in the registry, so only the build number is reliable.
    if ($Build -ge 22000) { 11 } elseif ($Build -ge 10240) { 10 } else { 0 }
}

function Get-SecureBoot {
    try { if (Confirm-SecureBootUEFI) { 'On' } else { 'Off' } } catch { 'Unavailable' }
}

function New-WindowsCapture([string]$Root, $Config) {
    # Copies the running Windows into a temporary WIM file, from a snapshot so open files are safe to read.
    $link = Join-Path $Root 'snapshot'; $wim = Join-Path $Root 'capture.wim'; $ini = Join-Path $Root 'capture.ini'
    $skip = @('\$ntfs.log', '\hiberfil.sys', '\pagefile.sys', '\swapfile.sys', '\System Volume Information', '\$Recycle.Bin', '\Windows\CSC', "\$FolderName",
        # Update leftovers and temporary files. The folders themselves are kept, because Windows needs them.
        '\$WinREAgent', '\$Windows.~BT', '\$Windows.~WS', '\Windows.old', '\Windows\Temp\*', '\Windows\SoftwareDistribution\Download\*')
    $skip += $KeepOutside | ForEach-Object { '\' + $_.Trim('\') }
    Set-Content -LiteralPath $ini -Encoding ASCII -Value (@('[ExclusionList]') + ($skip | ForEach-Object { if ($_ -match ' ') { "`"$_`"" } else { $_ } }))
    $made = Invoke-CimMethod -ClassName Win32_ShadowCopy -MethodName Create -Arguments @{ Volume = "$env:SystemDrive\"; Context = 'ClientAccessible' }
    if ($made.ReturnValue -ne 0) { throw "Windows could not make a snapshot (code $($made.ReturnValue))." }
    $Config.Snapshot = $made.ShadowID
    Save-Config $Root $Config
    $shadow = Get-CimInstance Win32_ShadowCopy -Filter "ID='$($made.ShadowID)'"
    Write-Stage 'snapshot made, copying to a temporary file'
    try {
        Invoke-Native 'cmd.exe' @('/c', 'mklink', '/d', $link, "$($shadow.DeviceObject)\") | Out-Null
        Invoke-Native 'dism.exe' @('/Capture-Image', "/ImageFile:$wim", "/CaptureDir:$link\", '/Name:Rewind', "/ConfigFile:$ini", "/Compress:$Compress") | Out-Null
    }
    finally {
        if (Test-Path -LiteralPath $link) { [IO.Directory]::Delete($link) }
        Remove-Snapshot $Config
        Save-Config $Root $Config
    }
    Write-Stage "temporary file is $([math]::Round((Get-Item -LiteralPath $wim).Length / 1GB, 1)) GB"
    $wim
}

function Copy-RootPermissions([string]$From, [string]$To) {
    # The capture went through a link, so the copy got the permissions of the link, and normal users had no rights on C:\ itself.
    # Set-Acl would also change every file below. This changes only the folder itself.
    if (-not ('RewindTest.Security' -as [type])) {
        Add-Type -Namespace RewindTest -Name Security -MemberDefinition '[DllImport("advapi32.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern bool SetFileSecurityW(string path, uint what, byte[] descriptor);'
    }
    $descriptor = (Get-Acl -LiteralPath $From).GetSecurityDescriptorBinaryForm()
    if (-not [RewindTest.Security]::SetFileSecurityW($To, 4, $descriptor)) {
        throw "Could not set the permissions of $To (error $([Runtime.InteropServices.Marshal]::GetLastWin32Error()))."
    }
}

function Stop-CopiedRestorePoints([string]$Hive) {
    # System Restore names its drive by volume, so the copy would make its restore points on the real disk, again at every start.
    $list = 'Microsoft\Windows NT\CurrentVersion\SPP\Clients'; $name = '{09F7EDC5-294E-4180-AF6A-FB0E6A0E9513}'
    $listed = (Get-Item -LiteralPath "HKLM:\SOFTWARE\$list" -ErrorAction Ignore).Property -contains $name
    Invoke-Native 'reg.exe' @('load', 'HKLM\RewindSoft', $Hive) | Out-Null
    try {
        if ($listed) { Invoke-Native 'reg.exe' @('delete', "HKLM\RewindSoft\$list", '/v', $name, '/f') | Out-Null }
        Invoke-Native 'reg.exe' @('add', 'HKLM\RewindSoft\Policies\Microsoft\Windows NT\SystemRestore', '/v', 'DisableSR', '/t', 'REG_DWORD', '/d', '1', '/f') | Out-Null
    }
    finally { Invoke-Native 'reg.exe' @('unload', 'HKLM\RewindSoft') | Out-Null }
}

function Repair-CopiedWindows([string]$Letter) {
    # The copy remembers the old disk as C:. Forgetting all letters makes Windows give C: to the disk it starts from.
    Invoke-Native 'reg.exe' @('load', 'HKLM\RewindSys', "${Letter}:\Windows\System32\config\SYSTEM") | Out-Null
    try { Invoke-Native 'reg.exe' @('delete', 'HKLM\RewindSys\MountedDevices', '/va', '/f') | Out-Null }
    finally { Invoke-Native 'reg.exe' @('unload', 'HKLM\RewindSys') | Out-Null }
    Stop-CopiedRestorePoints "${Letter}:\Windows\System32\config\SOFTWARE"
    Copy-RootPermissions "$env:SystemDrive\" "${Letter}:\"
    # Folders that stay on the real disk are reached through a junction at the same path.
    $volume = (Get-Volume -DriveLetter $env:SystemDrive.Substring(0, 1)).Path
    foreach ($name in $KeepOutside) {
        $folder = $name.Trim('\')
        Invoke-Native 'cmd.exe' @('/c', 'mklink', '/j', "${Letter}:\$folder", "$volume$folder") | Out-Null
    }
}

function Write-Stage([string]$Name) { Write-Host "$(Get-Date -Format HH:mm:ss) $Name" }

function Remove-Snapshot($Config) {
    # Snapshots survive a crash, and their folder of old blocks grows until someone deletes them.
    if (-not $Config.Snapshot) { return }
    Get-CimInstance Win32_ShadowCopy -Filter "ID='$($Config.Snapshot)'" | ForEach-Object { Remove-CimInstance -InputObject $_ }
    $Config.Snapshot = ''
}

# ---------- steps ----------

function Get-CheckResults {
    # Changes nothing. Level is OK, WARN or STOP.
    $add = { param($Item, $Value, $Level, $Note) [pscustomobject]@{ Item = $Item; Value = $Value; Level = $Level; Note = $Note } }
    $cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $isHome = $cv.EditionID -like 'Core*'
    $build = [int]$cv.CurrentBuildNumber
    # Riot's Vanguard needs Windows 10 build 19041 (version 2004) or later.
    $versionOk = $build -ge 19041 -and [Environment]::Is64BitOperatingSystem
    & $add 'Windows version' "Windows $(Get-WindowsMajor $build) build $build" $(if ($versionOk) { 'OK' } else { 'STOP' }) $(if ($versionOk) { '' } else { '64-bit Windows 10 version 2004 or later, or Windows 11, is needed.' })
    & $add 'Windows edition' "$($cv.EditionID)" $(if ($isHome) { 'STOP' } else { 'OK' }) $(if ($isHome) { 'Home is reported not to boot from a VHDX. Pro or higher is needed.' } elseif ($cv.EditionID -match 'Enterprise|Education') { 'This edition also has Unified Write Filter built in.' } else { '' })

    $uefi = $env:firmware_type -eq 'UEFI'
    & $add 'Firmware' "$env:firmware_type" $(if ($uefi) { 'OK' } else { 'STOP' }) $(if ($uefi) { '' } else { 'UEFI is needed.' })
    $sb = Get-SecureBoot
    & $add 'Secure Boot' $sb $(if ($sb -eq 'On') { 'OK' } else { 'WARN' }) $(if ($sb -eq 'On') { '' } else { 'Valorant and League may refuse to start.' })
    $tpm = try { (Get-Tpm).TpmReady } catch { $false }
    & $add 'TPM ready' "$tpm" $(if ($tpm) { 'OK' } else { 'WARN' }) $(if ($tpm) { '' } else { 'Valorant and League may refuse to start.' })

    $letter = $env:SystemDrive
    $crypt = try {
        Get-CimInstance -Namespace 'root\cimv2\Security\MicrosoftVolumeEncryption' -ClassName Win32_EncryptableVolume -Filter "DriveLetter='$letter'"
    } catch { $null }
    # ConversionStatus 0 is fully decrypted. Device encryption counts even when protection is suspended.
    $status = if ($crypt) { (Invoke-CimMethod -InputObject $crypt -MethodName GetConversionStatus).ConversionStatus } else { $null }
    & $add 'BitLocker' $(if ($null -eq $status) { 'Unknown' } elseif ($status -eq 0) { 'Off' } else { 'On' }) $(if ($null -eq $status) { 'WARN' } elseif ($status -eq 0) { 'OK' } else { 'STOP' }) $(if ($status) { 'Turn off BitLocker or device encryption and wait for it to finish.' } elseif ($null -eq $status) { 'Check in Settings that device encryption is off.' } else { '' })

    $vol = Get-Volume -DriveLetter $letter.Substring(0, 1)
    & $add 'File system' $vol.FileSystem $(if ($vol.FileSystem -eq 'NTFS') { 'OK' } else { 'STOP' }) ''
    $free = [math]::Floor($vol.SizeRemaining / 1GB)
    $need = 2 * $SizeGB + 20
    & $add 'Free space' "$free GB" $(if ($free -ge $need) { 'OK' } else { 'STOP' }) $(if ($free -ge $need) { '' } else { "$need GB is needed for a $SizeGB GB test disk." })

    # Some PCs report no motherboard, so this must cope with zero results.
    & $add 'Motherboard' ((@(Get-CimInstance Win32_BaseBoard) | ForEach-Object { "$($_.Manufacturer) $($_.Product)" }) -join ', ') 'OK' ''
    & $add 'Graphics' ((@(Get-CimInstance Win32_VideoController) | ForEach-Object Name) -join ', ') 'OK' ''
}

function Invoke-Check {
    $results = @(Get-CheckResults)
    $results | Format-Table Level, Item, Value, Note -AutoSize -Wrap | Out-String -Width 160 | Write-Host
    $stops = @($results | Where-Object Level -eq 'STOP')
    if ($stops.Count) { Write-Host "NOT READY: $(($stops | ForEach-Object { $_.Item }) -join ', ')" } else { Write-Host 'READY for the test.' }
    $stops.Count -eq 0
}

function Invoke-Install {
    Assert-OriginalWindows
    if (-not $Iso -and -not $CopyThisPC) { throw 'Add -CopyThisPC to use the Windows already on this PC, or add -Iso with the full path of the Windows ISO, or the drive letter of a Windows DVD or USB stick (like E:).' }
    if (-not $CopyThisPC -and -not (Test-Path -LiteralPath $Iso)) { throw "ISO not found: $Iso" }
    if (-not (Invoke-Check)) { throw 'Fix the STOP items above first. Nothing was changed.' }
    $root = Join-Path $env:SystemDrive $FolderName
    if (Test-Path -LiteralPath $root) { throw "$root already exists. Run 'cleanup' first." }

    $cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $wanted = if ($EditionId) { $EditionId } else { $cv.EditionID }
    $major = Get-WindowsMajor ([int]$cv.CurrentBuildNumber)
    # hiberfil.sys exists exactly when hibernation (and so Fast Startup) is on.
    $hibernate = $null -ne (Get-ChildItem -LiteralPath "$env:SystemDrive\" -Force -File | Where-Object Name -eq 'hiberfil.sys')
    $timeout = 30
    foreach ($line in (Invoke-Native 'bcdedit.exe' @('/enum', '{bootmgr}'))) { if ($line -match '^timeout\s+(\d+)') { $timeout = [int]$Matches[1] } }

    foreach ($name in $KeepOutside) {
        if (-not (Test-Path -LiteralPath (Join-Path $env:SystemDrive $name.Trim('\')))) { throw "Folder to keep outside not found: $name" }
    }
    $mounted = $false; $attached = $false; $image = $null
    $base = Join-Path $root 'disks\0.vhdx'
    try {
        if (-not $CopyThisPC) {
            if ($Iso -match '^([A-Za-z]):\\?$') { $isoLetter = $Matches[1] }
            else {
                $isoLetter = (Mount-DiskImage -ImagePath $Iso -PassThru | Get-Volume).DriveLetter
                $mounted = $true
            }
            $image = @('install.wim', 'install.esd') | ForEach-Object { "${isoLetter}:\sources\$_" } | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
            if (-not $image) { throw 'This ISO has no sources\install.wim or install.esd.' }
            $found = @(Get-WindowsImage -ImagePath $image | ForEach-Object { Get-WindowsImage -ImagePath $image -Index $_.ImageIndex })
            # The boot entry reuses this PC's boot manager, so test Windows 10 on 10 and 11 on 11.
            $isoMajor = Get-WindowsMajor ([version]$found[0].Version).Build
            if ($isoMajor -ne $major) { throw "This PC has Windows $major but the ISO has Windows $isoMajor. Use a Windows $major ISO." }
            # 9 is 64-bit. Windows 10 ISOs can be 32-bit.
            if ($found[0].Architecture -ne 9) { throw 'Use a 64-bit Windows ISO.' }
            $pick = $found | Where-Object EditionId -eq $wanted | Select-Object -First 1
            if (-not $pick) { throw "The ISO has no '$wanted' edition. It has: $($found.EditionId -join ', ')" }
        }

        $config = [pscustomobject]@{
            HostDefault = Get-FirstGuid (Invoke-Native 'bcdedit.exe' @('/enum', '{default}', '/v'))
            Timeout = $timeout; Hibernate = $hibernate; Sealed = $false
            EntryBase = ''; EntryA = ''; EntryB = ''; Expect = ''; ExpectSession = ''; Snapshot = ''
        }
        # The boot manager only finds a parent disk in the same folder as its child (else 0xC03A000D, without any message).
        New-Item -ItemType Directory -Path (Join-Path $root 'disks') | Out-Null
        # Saved before anything else changes, so 'cleanup' can undo a failed install.
        Save-Config $root $config
        Invoke-Native 'bcdedit.exe' @('/export', (Join-Path $root 'bcd-backup')) | Out-Null
        # Fast Startup leaves this volume half-asleep, and writing to it from another Windows can corrupt it.
        Invoke-Native 'powercfg.exe' @('/hibernate', 'off') | Out-Null

        if ($CopyThisPC) {
            Write-Stage 'Copying the Windows on this PC. This takes a while...'
            $image = New-WindowsCapture $root $config
            $pick = Get-WindowsImage -ImagePath $image -Index 1
            if ($pick.ImageSize -gt $SizeGB * 0.85GB) { throw "This Windows is $([math]::Round($pick.ImageSize / 1GB)) GB, too big for a $SizeGB GB disk. Use -KeepOutside for game folders, or a larger -SizeGB." }
        }
        $letter = [char[]](90..71) | Where-Object { -not (Test-Path "${_}:\") } | Select-Object -First 1
        Write-Stage "Creating a $SizeGB GB disk and applying $($pick.ImageName). This takes a while..."
        Invoke-DiskPart @(
            "create vdisk file=`"$base`" maximum=$($SizeGB * 1024) type=expandable",
            'attach vdisk', 'create partition primary', 'format quick fs=ntfs label=Rewind', "assign letter=$letter") | Out-Null
        $attached = $true
        Invoke-Native 'dism.exe' @('/Apply-Image', "/ImageFile:$image", "/Index:$($pick.ImageIndex)", "/ApplyDir:${letter}:\") | Out-Null
        Write-Stage 'applied'
        if ($CopyThisPC) { Repair-CopiedWindows $letter }
        elseif ($Unattend) {
            New-Item -ItemType Directory -Force -Path "${letter}:\Windows\Panther" | Out-Null
            Copy-Item -LiteralPath $Unattend -Destination "${letter}:\Windows\Panther\unattend.xml"
        }
        Dismount-DiskImage -ImagePath $base | Out-Null
        $attached = $false

        Copy-Item -LiteralPath $PSCommandPath -Destination (Join-Path $root 'step0.ps1')
        $config.EntryBase = New-BootEntry 'Rewind test - SETUP' $base
        Save-Config $root $config
        Invoke-Native 'bcdedit.exe' @('/timeout', '15') | Out-Null
    }
    finally {
        if ($attached) { Dismount-DiskImage -ImagePath $base | Out-Null }
        if ($mounted) { Dismount-DiskImage -ImagePath $Iso | Out-Null }
        if ($CopyThisPC -and $image) { Remove-Item -LiteralPath $image -Force }
    }
    Write-Host "DONE. Restart and choose 'Rewind test - SETUP'. Your original Windows is still the default."
}

function Invoke-Seal {
    Assert-OriginalWindows
    $root = Find-Root; $config = Read-Config $root
    if ($config.Sealed) { throw 'Already sealed.' }
    $base = Join-Path $root 'disks\0.vhdx'
    $layer1 = Join-Path $root 'disks\1.vhdx'
    $template = Join-Path $root 'disks\template0.vhdx'

    New-ChildDisk $template $base
    New-ChildDisk $layer1 $base
    # Pretend update: one file that exists only in layer 1.
    Mount-DiskImage -ImagePath $layer1 -Access ReadWrite | Out-Null
    $access = Join-Path $root 'mnt'
    try {
        New-Item -ItemType Directory -Path $access | Out-Null
        $part = Get-Partition -DiskNumber (Get-DiskImage -ImagePath $layer1).Number | Sort-Object Size -Descending | Select-Object -First 1
        Add-PartitionAccessPath -InputObject $part -AccessPath $access
        Set-Content -LiteralPath (Join-Path $access 'REWIND-LAYER1.txt') -Value 'This file is the test update.'
        Remove-PartitionAccessPath -InputObject $part -AccessPath $access
    }
    finally { Dismount-DiskImage -ImagePath $layer1 | Out-Null }
    Remove-Item -LiteralPath $access -Force

    foreach ($s in 'a', 'b') { Copy-Safely $template (Join-Path $root "disks\$s.vhdx") }
    # Booting layer 0 again would change it and break every disk built on top of it.
    Set-ItemProperty -LiteralPath $base -Name IsReadOnly -Value $true
    Invoke-Native 'bcdedit.exe' @('/delete', $config.EntryBase) | Out-Null
    $config.EntryBase = ''
    $config.EntryA = New-BootEntry 'Rewind test - session A' (Join-Path $root 'disks\a.vhdx')
    Save-Config $root $config
    $config.EntryB = New-BootEntry 'Rewind test - session B' (Join-Path $root 'disks\b.vhdx')
    $config.Sealed = $true; $config.Expect = 'reset'; $config.ExpectSession = 'a'
    Save-Config $root $config
    Set-DefaultEntry $config.EntryA
    Write-Host "SEALED. Restart. The PC starts test session A by itself. Then run 'verify'."
}

function Switch-Session([string]$TemplateName, [string]$Expect) {
    $root = Find-Root; $config = Read-Config $root
    $current = Get-Session (Get-BootVhd)
    $other = if ($current -eq 'a') { 'b' } else { 'a' }
    if ($Expect -eq 'commit') {
        $template = Join-Path $root "disks\$TemplateName"
        if (Test-Path -LiteralPath $template) { throw 'The commit test was already done. Use reset.' }
        New-ChildDisk $template (Join-Path $root 'disks\1.vhdx')
        Write-Host 'PASS: made a child of a closed layer while that layer''s parent is open.'
        $probe = Join-Path $root 'disks\probe.vhdx'
        try { New-ChildDisk $probe (Join-Path $root 'disks\0.vhdx'); Write-Host 'INFO: a child of an OPEN layer can also be made here.' }
        catch { Write-Host 'INFO: a child of an OPEN layer cannot be made, as Microsoft says.' }
        if (Test-Path -LiteralPath $probe) { Remove-Item -LiteralPath $probe -Force }
    }
    # Stands in for whatever a customer leaves behind.
    Set-Content -LiteralPath "$env:SystemDrive\REWIND-MARKER.txt" -Value "Written in session $current"
    $time = Measure-Command { Copy-Safely (Join-Path $root "disks\$TemplateName") (Join-Path $root "disks\$other.vhdx") }
    $config.Expect = $Expect; $config.ExpectSession = $other
    Save-Config $root $config
    Set-DefaultEntry $(if ($other -eq 'a') { $config.EntryA } else { $config.EntryB })
    Write-Host ("Session {0} is fresh and is the next boot ({1:N0} ms). Restart, or pull the plug, then run 'verify'." -f $other.ToUpper(), $time.TotalMilliseconds)
}

function Invoke-Verify {
    $root = Find-Root; $config = Read-Config $root
    $current = Get-Session (Get-BootVhd)
    $hasLayer1 = Test-Path -LiteralPath "$env:SystemDrive\REWIND-LAYER1.txt"
    $tests = [ordered]@{
        "started the expected session ($($config.ExpectSession.ToUpper()))" = $current -eq $config.ExpectSession
        'changes from the last session are gone' = -not (Test-Path -LiteralPath "$env:SystemDrive\REWIND-MARKER.txt")
        $(if ($config.Expect -eq 'commit') { 'the locked-in update is present' } else { 'the test update is not present' }) = $hasLayer1 -eq ($config.Expect -eq 'commit')
        'Secure Boot is on' = (Get-SecureBoot) -eq 'On'
    }
    foreach ($t in $tests.GetEnumerator()) { Write-Host ('{0}: {1}' -f $(if ($t.Value) { 'PASS' } else { 'FAIL' }), $t.Key) }
    @($tests.Values | Where-Object { -not $_ }).Count -eq 0
}

function Invoke-Status {
    $boot = Get-BootVhd
    Write-Host "Running from: $(if ($boot) { $boot } else { 'the original Windows' })"
    Write-Host "Secure Boot:  $(Get-SecureBoot)"
    $root = Find-Root
    Read-Config $root | Format-List | Out-String | Write-Host
    Get-ChildItem -LiteralPath $root -Recurse -File -Filter *.vhdx |
        Format-Table @{ n = 'File'; e = { $_.FullName } }, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } } -AutoSize | Out-String | Write-Host
}

function Invoke-Cleanup {
    Assert-OriginalWindows
    $root = Find-Root; $config = Read-Config $root
    if (-not $Yes) {
        $answer = Read-Host "This deletes $root and everything installed in the test Windows. Type DELETE to continue"
        if ($answer -cne 'DELETE') { Write-Host 'Nothing was changed.'; return }
    }
    Remove-Snapshot $config
    Set-DefaultEntry $config.HostDefault
    foreach ($id in $config.EntryBase, $config.EntryA, $config.EntryB) {
        if (-not $id) { continue }
        try { Invoke-Native 'bcdedit.exe' @('/delete', $id) | Out-Null } catch { Write-Warning "$_" }
    }
    Invoke-Native 'bcdedit.exe' @('/timeout', "$($config.Timeout)") | Out-Null
    if ($config.Hibernate) { Invoke-Native 'powercfg.exe' @('/hibernate', 'on') | Out-Null }
    Remove-Item -LiteralPath $root -Recurse -Force
    Write-Host 'CLEANED UP. The PC starts your original Windows as before.'
}

# Dot-sourcing loads the functions without running a step (used by test-mock.ps1).
if ($MyInvocation.InvocationName -ne '.') {
    if ([Environment]::OSVersion.Platform -ne 'Win32NT') { Write-Host 'This script only works on Windows. Copy it to a shop PC and run it there.'; exit 1 }
    if (-not (Test-Admin)) { Write-Host 'Open PowerShell with "Run as administrator" and try again.'; exit 1 }
    Write-Host "Rewind test: running '$Step'..."
    $ok = $true
    try { switch ($Step) {
        'check' { $ok = Invoke-Check }
        'install' { Invoke-Install }
        'seal' { Invoke-Seal }
        'status' { Invoke-Status }
        'reset' { Switch-Session 'template0.vhdx' 'reset' }
        'commit' { Switch-Session 'template1.vhdx' 'commit' }
        'verify' { $ok = Invoke-Verify }
        'cleanup' { Invoke-Cleanup }
    } }
    catch {
        # Printed as normal output, so a failure is never silent.
        Write-Host "ERROR in '$Step': $_"
        Write-Host $_.ScriptStackTrace
        exit 1
    }
    if (-not $ok) { exit 1 }
}
