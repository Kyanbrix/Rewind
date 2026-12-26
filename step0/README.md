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

Restart and choose **Rewind test - SETUP**. If Windows restarts during its setup, choose **Rewind test - SETUP** again each time, because the menu goes back to your original Windows after 15 seconds. Finish the Windows setup, then install the graphics driver and the game launchers. Put large games on the PC's own disk (it shows up as another drive, such as `D:`), in a `Games` folder.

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
| Virtual machine: reset | | |
| Virtual machine: update | | |
| Real PC: reset | | |
| Valorant | | |
| League of Legends | | |
| Crossfire PH | | |
| Roblox | | |
| Dota 2 | | |
| CS2 | | |
| Large story game | | |
