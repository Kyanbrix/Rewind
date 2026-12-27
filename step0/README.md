# Step 0: does this work on a shop PC?

This test decides whether Rewind gets built. It works on Windows 10 (version 2004 or later) and Windows 11, 64-bit, Pro or higher.

**Do not run `install` on a shop PC until the virtual machine test has passed.** `check` is safe at any time: it changes nothing.

It keeps your current Windows and files, but it does change the boot menu. Back up anything you can't lose first.

## 1. Check the PC (safe, changes nothing)

Copy `step0.ps1` to the PC, for example to `C:\Users\Public`. Open PowerShell with **Run as administrator**:

```powershell
Set-ExecutionPolicy -Scope Process Bypass
C:\Users\Public\step0.ps1 check
```

Every line should say `OK`. `STOP` means the test can't run on that PC yet. `WARN` on Secure Boot or TPM means Valorant and League may not start.

## 2. Install the test Windows

Use an ISO of the **same** Windows version as the PC: Windows 10 for a Windows 10 PC, Windows 11 for a Windows 11 PC.

```powershell
C:\Users\Public\step0.ps1 install -Iso C:\Path\To\Windows.iso
```

Or copy the Windows that is already on the PC, without an ISO. `-KeepOutside` names the folders that are never wiped:

```powershell
C:\Users\Public\step0.ps1 install -CopyThisPC -KeepOutside Games
```

The copy took about 30 minutes in the virtual machine. It includes your programs. Restart, choose **Rewind test - SETUP**, start the three games named below, then continue with step 3.

With an ISO, restart and choose **Rewind test - SETUP**. If Windows restarts during its setup, choose **Rewind test - SETUP** again each time, because the menu goes back to your original Windows after 15 seconds. Finish the Windows setup, then install the graphics driver and the game launchers. Put large games on the PC's own disk (it shows up as another drive, such as `D:`), in a `Games` folder.

**Start Valorant, League and Crossfire PH now.** If one refuses to run, write down the error code and stop here.

## 3. Lock it

Restart and choose your **original Windows**. Then:

```powershell
C:\RewindTest\step0.ps1 seal
```

Restart. The PC starts test session A by itself.

## 4. Test the reset

In the test session, find the drive that has the `RewindTest` folder (here `D:`):

```powershell
D:\RewindTest\step0.ps1 verify
```

Play each game: Valorant, League, Crossfire PH, Roblox, Dota 2, CS2 and one large story game. Leave some files on the desktop. Then:

```powershell
D:\RewindTest\step0.ps1 reset
```

Restart, or hold the power button. The desktop files must be gone, and `verify` must show only `PASS`. Do this a few times.

## 5. Test an update

```powershell
D:\RewindTest\step0.ps1 commit
```

Restart and run `verify` again.

## 6. Remove everything

Restart, choose your **original Windows**, and run:

```powershell
C:\RewindTest\step0.ps1 cleanup
```

This deletes the test Windows and everything installed inside it. It restores the original boot default, menu time and hibernation setting.

## Results

| | Windows 10 | Windows 11 |
|---|---|---|
| Virtual machine: reset | Pass, 21 of 21 restarts | Not proven, the copy was not finished |
| Virtual machine: power cut | Pass after a fix, see below | Not tested |
| Virtual machine: update | Pass, 1 try | Not tested |
| Virtual machine: cleanup | Pass, 1 try | Not tested |
| Real PC: reset | | |
| Valorant | | |
| League of Legends | | |
| Crossfire PH | | |
| Roblox | | |
| Dota 2 | | |
| CS2 | | |
| Large story game | | |

Windows 10 22H2 (build 19045), Secure Boot on, no TPM, `-CopyThisPC -KeepOutside Games -SizeGB 40`, 26 December 2026.

### Power cuts

| Script | Power cut | Clean session | Used session again | Original Windows |
|---|---|---|---|---|
| First version, no flush | 0 to 1.5 s after a reset | 0 of 3 | 3 | 0 |
| Flush of the EFI partition only | 0 to 0.3 s after a reset | 0 of 2 | 2 | 0 |
| Flush of the EFI partition only | 75 s after a reset | 1 of 1 | 0 | 0 |
| Current: boot settings and EFI partition | 0 to 3 s after a reset | 13 of 13 | 0 | 0 |
| Current | 9 to 19 s after the restart command | 6 of 6 | 0 | 0 |
| Current | While resets were running | 7 of 8 | 1 | 0 |

The last used session had its power cut 2 seconds after the first reset command, probably before that reset had finished.

A virtual machine keeps every write that reached its disk. A real SSD can lose some, so repeat a few power cuts on a real PC.

### Time and space

- Copy: 6 s snapshot, 20 min 35 s capture, 9 min 13 s apply, for 21.4 GB in use. Preparing a reset: 63 to 161 ms.
- The running session's disk takes its full size (40 GB here) on the real disk. A normal restart gives the space back. A power cut does not, so two sessions can take 80 GB until the next normal restart.
- With 20 GB free for a 40 GB session, Windows stopped with `VHD_BOOT_HOST_VOLUME_NOT_ENOUGH_SPACE`, restarted and stopped again. It did not go to the original Windows by itself. On the blue Recovery page, F9 opens the boot menu, where the original Windows can be chosen. One try.

### Permissions of C:\

- The copy made in the tests above gave normal users no rights on `C:\` itself, because the capture went through a link and took the permissions of that link. Apps of a normal account failed in odd ways, for example Copilot did not start.
- The script now copies the permissions of `C:\` to the new disk. A full copy with this version has not been run on Windows yet.

### Restore points

- Windows in the copy made its restore points on the real disk, because System Restore names its drive by volume. In one day of tests this left 7 of them, and together with two others they took 6.2 GB of at most 20 GB. This was seen with `rewind.exe`, whose copy is made the same way.
- The script now turns System Restore off in the copy. The change was tried on a saved copy of the registry, not yet in a full copy of Windows.
