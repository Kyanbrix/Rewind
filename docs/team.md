# Who owns what

| Owner | Files |
|---|---|
| Core engineer | `crates/core/` |
| Windows engineer | `crates/rewind/` |
| UI engineer | `crates/ui/` |
| Test and debug engineer | `step0/`, `vm/`, the running VM |
| Lead | `docs/`, root `Cargo.toml`, `types.rs`, `platform.rs`, `status.rs` |

Shared interfaces: `crates/core/src/{types,platform,status}.rs`. Do not change them. If one is wrong, say so in your report.

## Commands of `rewind.exe` (administrator only, except `status`)

| Command | Meaning |
|---|---|
| `status` | Show the current state |
| `setup [--size-gb N] [--keep-outside FOLDER]... --yes` | Copy this PC's Windows into Rewind |
| `thaw` | Keep changes from the next start |
| `freeze` | Lock changes in |
| `discard` | Drop the current thawed changes |
| `rollback` | Go back to the layer before |
| `repair` | From the original Windows: rebuild sessions and boot entries |
| `uninstall --yes` | Remove Rewind and restore the original boot settings |
| `original` | Restart once into the original Windows (the boot menu is hidden) |
| `service` | Used by Windows only |

All accept `--json`: `status` prints one `Status`; the others print one `Outcome` as the last line. Exit code 0 is success. Commands that need a restart do it themselves unless `--no-restart` is given.

## Owner password

Every command except `status` and `service` needs the owner password. `rewind.exe` enforces it, not the UI.

- With `--password-stdin` the first line of stdin is the password. It is never a command-line argument, never logged, never printed. Without the flag, `rewind.exe` asks for it in the console without showing it.
- `setup` needs a new password (at least 6 characters) and saves it before protection starts.
- `password check` returns `ok: true` or `ok: false`. `password change` reads the old password on line 1 and the new one on line 2.
- Stored as an Argon2id hash with a random salt in the `Rewind` folder on the real disk, so a reset does not undo it. Only administrators and SYSTEM can read it.
- After 5 wrong tries, wait 30 seconds, doubling up to 15 minutes. The counter is on the real disk too, so a restart does not clear it.
- Forgotten password: only from the original Windows, as administrator, with `password reset`, which reads the new password on line 1. It refuses to run in a session.
- `Status.password_set` says whether one exists.

## Words

The two states are always called **FROZEN** (a restart wipes changes) and **THAWED** (changes are kept).

## Tray icon

`rewind-ui.exe --tray` runs without administrator rights for every user and shows FROZEN or THAWED by the clock. It only reads `status`. Opening the full window starts the elevated `rewind-ui.exe`, which asks for the password. Setup registers the tray to start at sign-in.

## Opening the app (replaces the elevation rule under "Tray icon")

**Shift + double-click** on the tray icon (either Shift key) opens Rewind straight at the password screen, as in Deep Freeze. The right-click menu item does the same. A plain click or double-click never opens the password screen.

Inside FROZEN or THAWED Windows, the owner types **only the owner password**. There is no Windows administrator prompt, even in a customer's standard account:

- `rewind-ui.exe` runs without elevation and runs `rewind.exe` as usual.
- When `rewind.exe` is not administrator, it forwards the command to the Rewind service through a local named pipe. The service checks the owner password and does the work.
- Only these are accepted through the pipe: `password check`, `password change`, `thaw`, `freeze`, `discard`, `rollback`, `original`. The service checks the password again for every one of them.
- The pipe refuses network clients, accepts one small fixed-format message, limits its size and waiting time, and never accepts paths or free text to run. The client checks that the pipe belongs to the service (SYSTEM) before sending a password.
- The wait after wrong tries is counted by the service.

In the original Windows, or when Rewind is not installed, `setup`, `repair`, `uninstall` and `password reset` still need Windows administrator rights, so the UI restarts itself elevated there.

## Memory and CPU (top priority)

Some shop PCs have 8 GB of memory and run heavy games. Limits are for the Windows release build, measured as private working set and private bytes, both reported:

| Part | Runs | Memory limit | Idle CPU |
|---|---|---|---|
| Service (`rewind.exe service`) | always | 5 MB | 0 % |
| Tray (`rewind-ui.exe --tray`) | always | 5 MB | 0 % |
| Window (`rewind-ui.exe`) | only while open | 40 MB | 0 % |

- Closing the window ends its process. The tray never loads egui, fonts or window buffers.
- Nothing polls quickly: wait on events where Windows offers them, otherwise 30 seconds or slower. The window redraws only on input or a real change.
- Argon2 may use about 19 MB for a moment during a password check; it must be given back at once.
- No growth: memory after 24 hours of status checks and wrong passwords stays within the limit.
- Do not hide usage by trimming the working set (`EmptyWorkingSet`). Use less instead.
- Changes customers make go to the session file on disk, never to a RAM disk.
- No change may weaken the reset, the password or the pipe checks to save memory.

## Forgotten password (adds to "Owner password")

`original` also works without the owner password when `rewind.exe` runs elevated as a Windows administrator. This gives nothing away: an administrator can already change the boot entries with `bcdedit`. Through the service pipe, `original` still always needs the owner password, so a customer's standard account cannot use it.

The "Forgot password?" page therefore has one button, **"Restart to the original Windows"**. It runs `original` elevated (Windows asks for the administrator), and the owner then uses "Set a new password" there. Shift + Restart is only the written fallback.

Setup makes the tray icon always visible instead of hidden behind "^", on Windows 10 and 11, for existing and new accounts, as far as Windows allows.

## Other drives (D:, E:, ...)

The owner chooses for every other fixed NTFS drive: **FROZEN** or **Always THAWED**. The choice is in setup and later in the app under "Drives".

- Default is Always THAWED, which is also right for a games drive: a FROZEN games drive loses game updates at every restart. The UI says so next to the choice.
- Thawing the PC thaws every drive. Always THAWED drives are never touched by reset, discard or rollback.
- USB, network, CD, non-NTFS and BitLocker drives cannot be frozen; the reason is shown. A drive holding the Rewind folder of this PC cannot be frozen.

**How:** the files of a FROZEN drive live in `X:\Rewind\drive\base.vhdx`. The service attaches a throwaway child of it under the usual letter; the real volume loses its letter. The child is never the running Windows disk, so the service can replace it at every start and needs no A/B pair.

**First time a drive is frozen** its files are moved into the virtual disk:
- Needs free space of at least the used space plus 10 GB, otherwise it is refused before anything changes.
- Only while the PC is THAWED (or during setup). The drive may be in use while it is copied: the next restart compares again, copies what changed, and switches. If a file is still in use then, the originals stay in use and the owner is told.
- Copy everything (names, permissions, links, times), verify it, switch over, and delete the originals only after two restarts (one to switch, one to prove it) **and the owner confirms the deletion**. Losing power at any point leaves the original files complete.
- After that, switching between FROZEN and Always THAWED copies nothing and takes effect at the next restart.

**If a frozen drive cannot be attached:** Status is PROBLEM and names the drive. Never show the real volume in its place.
**Uninstall** moves the files back first, checks the space before starting, and never deletes a virtual disk whose files were not returned and verified.

| Command | Meaning |
|---|---|
| `setup ... [--freeze-drive X]...` | Freeze these drives too |
| `drives set X frozen\|thawed` | Change one drive. Needs the owner password; allowed through the pipe |
| `drives clean X` | Delete the old originals after a successful move. Needs the owner password; allowed through the pipe |

The pipe takes the drive as a single letter A-Z, never a path.

## Folders

The owner can give single folders the opposite setting of their drive, in setup and later on the same page as the drives ("Drives and folders"):

| Folder is on | Choice | Method |
|---|---|---|
| A drive that is Always THAWED | **FROZEN**: goes back to how it was at every restart | Its files move into a virtual disk, mounted at the same folder path, with a throwaway child, exactly like a frozen drive |
| C: | **Always THAWED**: never wiped | Outside the Windows virtual disk, as `--keep-outside` does today; now also editable after setup |

- A frozen folder follows every rule of a frozen drive: copy, verify, switch, originals kept until the owner confirms deletion, PROBLEM if it cannot be attached, files returned at uninstall. Free space needed: the size of the folder plus 10 GB.
- A frozen place (drive or folder) is one concept in the code, with one state machine. Do not build a second one.
- First-time changes only while the PC is THAWED. Later switches take effect at the next restart.
- Refuse, with a plain reason: `\Windows`, `\Program Files*`, `\ProgramData`, `\Users` itself and whole user profiles, `\Rewind`, a drive root (that is the drive setting), a folder inside or around another listed folder, a path containing links, a folder in use. At most 16 folders.
- If a drive's setting changes so that a folder's setting becomes the same as its drive, keep the folder listed and say that it now follows the drive. Never move or delete files because of it.
- `Status.folders` lists each folder with an id, path, size, mode, next mode, whether it is prepared, and why it cannot be changed. The size is measured when a folder is added or on request, not at every `status` (memory and CPU limits).

| Command | Meaning |
|---|---|
| `setup ... [--freeze-folder PATH]...` | Freeze these folders too. `--keep-outside` stays |
| `folders add PATH frozen\|thawed` | List a folder and set it |
| `folders set ID frozen\|thawed` | Change a listed folder |
| `folders remove ID` | Take it off the list; its files stay as they are now, on the drive. Needs the PC THAWED and a restart; refused while its drive is FROZEN |
| `folders clean ID` | Delete the old originals after a successful move |

All need the owner password. All except `folders add` work through the pipe with an id. `folders add` carries a path, so it is **not** accepted through the pipe: it needs an elevated Windows administrator as well as the owner password. It still opens each part of the path without following links.

## Decisions after the Windows review

- **Lockout:** wrong tries are counted separately for the pipe and for an elevated administrator. A customer typing wrong passwords can then make the pipe wait, but never blocks the owner, who opens Rewind as Windows administrator and enters the owner password there. Both counters keep the same waiting times and survive restarts.
- **Mount folder of a frozen folder:** the service keeps it open so that it cannot be removed or renamed, and checks it at start and at every `status`. If it was replaced, Status is PROBLEM and names the folder.
- **Letter of a frozen drive:** removed from the real volume and checked again at every start.
- **Keep-outside folders on a frozen drive or on any drive other than C:** refused in the first version. The UI says so.
- **Page file:** before a drive is frozen, make sure no page file is on it, and that the PC still has a working one elsewhere. Otherwise refuse with the reason.
- **Hard links** inside a drive or folder must stay hard links after the move, or the move is refused. Contents are compared after copying.
- **Order of delivery:** Windows freezing first, then drives, then folders. A later part never delays testing of an earlier one.
- **Always THAWED folders on C: can also be added and changed after setup**, because the owner asked for every setting to stay editable. Only while the PC is THAWED. The files are copied to the real disk, compared, and the folder in the thawed layer is then replaced by a link; it becomes final with "Freeze PC". Power loss at any point leaves the files complete. If it happens between the two renames, the folder's path is missing until the service finishes the swap at the next start. "Delete changes" or "Undo last update" brings the older folder inside Windows back and never deletes the files outside. Removing such a folder copies its files back into the thawed layer first, and is refused if they do not fit. Delivered with the folders feature, after drives.
- **Add a folder** asks for the owner password again in the administrator window. Accepted: passing it between windows would open a new way to attack it.

### Where Always THAWED folders on C: live when added after setup

- Every added folder gets a new location, `C:\Rewind\outside\<number>`. A number is never used twice, and nothing is ever copied over an existing copy, also not over the same folder in the original Windows. Folders chosen in setup stay where they are. They can be taken off the list too; Rewind never deletes or moves their files in the original Windows.
- A copy that no visible folder uses is an **old copy**. It can be deleted only when no remaining layer links to it and the owner confirms. A copy that was never shown, because the move was cancelled, is deleted without asking. While an older layer still needs it, it is listed with "Needed for Undo last update" and cannot be deleted.
- `Status.old_copies` lists id, original path, size, and whether an older layer needs it. Command: `folders delete-copy ID`, with the owner password, allowed through the pipe.
- **Permissions:** the copy keeps those of the original folder, so games can still update from a customer's account, while `C:\Rewind` itself stays closed to customers. They must not be able to list, rename or replace `outside\<number>`.
- **Uninstall never deletes these files.** It moves copies in use and old copies to `C:\Files kept by Rewind\<number> <folder name>`, and tells the owner where they are. It overwrites nothing in the original Windows.
- **Adding a frozen folder** needs its drive to be Always THAWED. Always THAWED folders exist only on C:.
- **Undo last update** takes a frozen drive or folder back to how it was in that version of Windows, but never to before it was last set to FROZEN.
- **Freeze PC** is refused while a folder on C: is half moved. The message says to restart first.

## All Windows disks live in one folder

The Windows boot manager starts a child disk only if its parent is in the **same folder** (seen on Windows 10 build 19045: status 0xC03A000D with `..\layers\0.vhdx`, starts with `.\0.vhdx`). So every layer, template and session is in `Rewind\disks\`: `layer-N.vhdx`, `template-N.vhdx`, `session-a.vhdx`, `session-b.vhdx`. A disk is never moved to another folder, and temporary files for them are made in the same folder. Setup and `repair` read the stored parent path of every child and refuse to finish if it is not a plain file name in this folder.

## When the PC starts the original Windows by itself

If the boot manager cannot start Rewind's disks, it starts the original Windows **without any message**, and that Windows is not protected. So:

- Setup also registers the tray in the original Windows. Uninstall removes it.
- If the original Windows was started without the `original` command, Rewind opens a window at sign-in for every user: "ORIGINAL. This PC is not protected. Do not let customers use it." It names the boot manager's reason if it can be read, and offers "Restart PC" and "Repair Rewind".
- The owner's guide says: give the original Windows account a password and no automatic sign-in, so that customers cannot use it.

## Disk space warning

`Status.warning` tells the owner about something that will become a problem, such as a real disk that fills up: GB needed and GB free. The PC still counts as FROZEN or THAWED. When the next start would no longer fit, it becomes `protection: Problem` instead. The window shows the warning below the band, and the tray shows it only to staff wording: "Please tell the staff: this PC needs a check."

The window recognises these texts, so do not change them without the UI: `problem` starting with "The disk is too full.", `problem` starting with "The next restart may not be clean. The changes could not be locked in, and there is no room", and setup's refusal containing "A smaller disk fits: --size-gb N". The suggested size will become the smallest sensible one, because the size may count twice after a power cut.

## The original Windows after setup

Customers must not get into the original Windows. Setup changes it only there, after the copy: enabled local accounts without a password get one that the owner chooses, and automatic sign-in is turned off. It must differ from the Rewind password, because a forgotten Rewind password is reset from the original Windows. The sign-in screen there tells staff to restart the PC. The copy stays as the PC was, with no stored password. Setup checks first that the owner can sign in as an administrator, and uninstall puts it back.

## Disk space

Sessions use `VirtualDiskExpandOnMount` = 4 through their own template (`small-N`), layers keep 1. This stays switched off until it has passed on real Windows, together with the watch (20, 12 and 4 GB), the reserve and a way out when Windows cannot start.

## A way out when Windows cannot start

The service sets the next start as a one-time start (`bootsequence`) at each good start. A start that fails uses it up, so the next one shows a text menu for 10 seconds: "Start for customers" and "Original Windows (owner only)". Rule: the one-time start is missing or the same as the default, except for `original`. Write order: remove the one-time start, menu list, default, set the one-time start. A cut in between gives the menu for 10 seconds. If the default is not in the list, Windows marks and starts the first line, so the next clean session is always first. Setting the one-time start first was rejected: after two power cuts it can need room for three full disks. Every fault then ends in a menu, not in a wrong start. Seen working once on Windows 10 with a full disk; `advancedoptions` and `optionsedit` off keep F8 and F10 from opening anything (Windows 10 Pro, Secure Boot on, each key tried once). A key press can stop the countdown, so the marked line is always the customers' entry. Esc opens the firmware settings, so the owner sets a BIOS password. Power cuts and Windows 11 are still to be tested. It is switched on only together with the passwords for the original Windows.

## Power-cut tests

Before each build that goes to the test engineer, run the full power-cut sweep (about 40 seconds): `cargo test -p rewind-core -- --ignored`. The daily run is `cargo test -p rewind-core`.

## Page file

Windows cannot keep it inside the disk it starts from, so it lies on the real disk and is the same file that the original Windows uses. The real disk must have its letter at every start, also at the second start of the same disk (THAWED), but customers must not see it. Its largest size is limited, and the room it can still take counts in the space rule, in `status` and in the disk watch.

## Forgotten password on a PC with the start menu

`rewind original` needs the owner password there. The way back is the button on "Forgot password?": it restarts into the start menu without a password. The owner chooses "Original Windows (owner only)", signs in with its own password and sets a new Rewind password. Not while SAVING, at most once a minute, and only if every account of the original has a password.

## Owner's guide

`docs/owner-guide.md` is the guide for the owner, in plain words. No window that points to it goes to the owner before its "Emergency" part holds a step that has worked in a test on Windows.

## Windows 11 is on hold

On 27 December 2026 the owner decided to skip Windows 11 for now, because most shop PCs run Windows 10. It is not tested, so `setup` refuses it from next13 on, also without `--yes` (which only checks). next12 and older still accept it, so never run their setup on Windows 11. The code for it stays, and everything except setup keeps working on any build. Before the refusal is taken out: the whole test list on a Windows 11 VM.

## Limits for administrator accounts

All shop PCs use administrator accounts.

- An elevated program can hold the command lock, and then every command says that another one is still running. With UAC off, or as the built-in Administrator, every program is elevated. Rewind cannot prevent this: such a program could also stop the service. A restart ends it in FROZEN.
- A program without elevation cannot open the lock, as long as the service created it first. The service does that before anybody signs in. In the original Windows there is no service, but customers do not use it.
- Whatever the service creates for others to use needs its rights written down (`crates/rewind/src/win/security.rs`). In next13 the default of SYSTEM shut out elevated administrators: read in the VM, they had only the rights to look and to wait, but Rewind asks for all.
- Every build is tested in a session with UAC off and as the built-in Administrator.

## A layer that was not closed cleanly

If the power goes after a freeze has answered but before Windows has shut down (13 s and 18 s in the VM, next12), the layer keeps its full size for good and the disk fills up. Decisions of 27 December 2026:

- `closed_cleanly(layer)`: if it answers no, core starts the layer once more, lets it restart by itself, and locks it in after that. An error or "unknown" locks it in as before. Measured in the VM: such a layer shrinks at its next clean stop (2 of 2), and later sessions do not report the old cut. The Windows part is in the source for next13.
- "Not closed cleanly" means that 1 GB or more at the end of the file is unused. It was right for all 9 files that were saved: 2 MB unused in each of the 4 good ones, more than 39 GB in the 5 readings of bad ones. The mark for an open log in the header is written to `rewind.log` but decides nothing, because it is gone once Windows has opened the layer again.
- Accepted gap: a bad layer that is nearly full passes as closed. Little space is lost then, but its unclean stop is locked in, and every session reports it.
- Small sessions (`sessions_grow`) do not change this: only sessions grow with their content, and layers still take their full size.
- The two fixes for the limit on automatic restarts (safe session set as the default first; going back to THAWED starts the count again) stay in any case.
- No text may tell the owner to delete games when Rewind's own file is the cause.
- Every power-cut result includes the size of each layer and the free space. "Clean" means also: no layer at its full size, and the free space is back.
- Never attach a locked layer for writing. It can break every layer built on it.
- The program lies inside each layer, and the session that locks a layer in still runs the version before it. So the first freeze after an update of Rewind is finished by the old version, without the fixes of the new one. Test results for a freeze count only from the second freeze after an update, or after a new setup.

## Priority from 27 December 2026

The owner wants careful testing before the first shop PC, without a deadline. Faults come before features. `docs/release-checklist.md` holds the rules, the tests with the number of runs, and the open faults. It decides when Rewind may go on a shop PC.
