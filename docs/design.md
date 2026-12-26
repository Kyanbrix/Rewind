# Rewind: a reboot-to-restore tool for the shop PCs (Rust)

## Context

The diskless server is dropped. This is a new project: a Deep Freeze-style tool for fewer than 10 Windows PCs, each with its own disk. Customers can change anything on Windows, and a reboot brings it back to clean. The reason for building it is to avoid license costs. Valorant, League, Crossfire PH, Roblox, Dota 2, CS2 and large story games must keep working.

**Done means:** after any reboot, crash or power cut, the PC comes back clean by itself. The owner can unlock it, update it, lock it again, and undo a bad update.

## Approach

**Boot Windows from a virtual disk file (VHDX) and throw away the changes layer on each reboot.** Windows does the disk work. We write no kernel driver.

Why not the others:
- **Own disk driver (how Deep Freeze-style tools usually work):** must be signed through Microsoft, a bug can crash or corrupt every PC, and Riot's Vanguard is known to block drivers it doesn't trust.
- **Windows Unified Write Filter:** built in, but only on Enterprise, Education and IoT Enterprise. It is the fallback if the approach below fails.

```
Physical disk (NTFS)
├─ existing Windows            untouched, kept as the rescue system
├─ Games\                      kept across reboots
└─ Rewind\
   ├─ layers\0.vhdx            clean Windows, never written again
   ├─ layers\1.vhdx …          one per locked-in update (child of the one before)
   ├─ templates\N.vhdx         empty child of layer N, a very small file
   ├─ sessions\a.vhdx, b.vhdx  what customers use, thrown away
   └─ state.json
```

**Reset:** while the PC runs from session A, the service replaces B with a copy of the empty template and makes B the next boot. The next boot does the reverse. The reset is already prepared before the customer leaves, so pulling the plug doesn't avoid it.

**Why copy a template:** Microsoft says a child disk can't be created while its parent is open, which it always is when Windows runs from it. So templates are made only while their layer is closed.

## Rules the service follows at boot

| Mode | Booted from | Action |
|---|---|---|
| Frozen(n) | unused session | Mark it used, refresh the other session, make it the default |
| Frozen(n) | session already marked used | Refresh the other, make it the default, reboot (stop after 3 in a row and show an error) |
| Maintenance(n) | layer n | Nothing, changes are kept |
| Maintenance(n) | a session | Make layer n the default, reboot |
| Commit(n) | layer n | Make the unused session the default, reboot |
| Commit(n) | a session | Mark it used, create template n, save Frozen(n), then follow the "already used" row |

- The "used" mark is a registry value inside the session, so it disappears with the session.
- Files are written to a temporary name, flushed, then renamed. `state.json` is saved before the boot default changes.
- Never write to a file in the disk chain that is currently booted.

**Commands** (administrator only): `setup`, `status`, `thaw`, `freeze`, `discard`, `rollback`, `repair`, `uninstall`.
- `thaw` makes a new layer from the current template and boots into it.
- `freeze` locks it in, with one extra automatic reboot.
- `rollback` goes back to the previous layer's template.

## Project

New folder `/home/kyanbrix/RustroverProjects/Rewind`, its own git repo. `Diskless` is left as it is.

- `src/state.rs`: the table above as a pure function, `(state, facts) -> actions`. No Windows calls, so it is tested on Linux.
- `src/ops.rs`: a `Platform` trait and the code that runs the actions, plus a fake for tests.
- `src/store.rs`: paths and the safe save of `state.json`.
- `src/win/vhd.rs` (`CreateVirtualDisk`), `bcd.rs` (wraps `bcdedit`), `service.rs`, `setup.rs`
- `src/main.rs`: commands
- `tests/power_loss.rs`, `vm/` (QEMU scripts), `docs/owner-guide.md`

Crates: `windows`, `windows-service`, `clap`, `serde`, `serde_json`, `anyhow`, `tracing`. Build for `x86_64-pc-windows-msvc` (already installed) using `cargo-xwin`.

## Steps

**0. Prove it by hand before writing the tool. This is a go/no-go gate.**
- In a VM with Secure Boot on: boot from a child VHDX, reset it by copying the template, and create a child of a closed layer while that layer's parent is open.
- On **one real shop PC**: run every game listed above, Valorant, League and Crossfire PH first. I found no report of Vanguard working or failing on VHDX boot.
- If Vanguard refuses, stop and decide together (Unified Write Filter, or leaving some PCs unprotected).

**1. Core logic.** Write `state.rs`, `store.rs` and `ops.rs` test-first. `power_loss.rs` stops after every single action in every flow, "reboots", and checks that the PC still starts and ends up clean.

**2. Windows parts.** `vhd.rs`, `bcd.rs`, the boot service, then `status`, `thaw`, `freeze`, `discard`, `rollback`, `repair`.

**3. `setup` and `uninstall`.** Setup runs from the existing Windows and erases nothing:
- Check: 64-bit Windows 10 (version 2004 or later) or Windows 11, Pro or higher, UEFI, NTFS, BitLocker off, and enough free space. Windows needs room to expand the VHDX to full size or it fails with bug check 0x136.
- Back up the boot configuration with `bcdedit /export`.
- Turn off hibernation and Fast Startup on the existing Windows (`powercfg /hibernate off`). Otherwise a normal shutdown leaves its NTFS volume half-asleep, and Rewind writing to that volume can corrupt it. `uninstall` puts the setting back.
- Create `0.vhdx`, apply `install.wim` with DISM, add boot entries with `bcdboot` and `bcdedit`, and install the service.
- `uninstall` restores the original boot default.

**4. Pilot.** One PC for a normal shop week, then the rest. Write the owner guide.

**Later, not in this version:** tray icon, controlling all PCs from one screen, copying one image to every PC, merging old layers.

## Windows 10 and 11

Both are supported and both go through the full step 0 proof and VM verification. Each PC keeps its own version: a Windows 10 PC gets a Windows 10 layer, a Windows 11 PC gets a Windows 11 layer.

- Large yearly Windows 10 upgrades are reported not to install inside a VHDX. Monthly updates are a separate matter and are tested in `thaw`.
- Riot is reported to be tightening TPM and Secure Boot rules for Windows 10 players through 2027, so turn both on for Windows 10 PCs too.

## Limits to know

- Customers must use a **standard Windows account**. Unlike Deep Freeze, someone with administrator rights could delete the Rewind files. Set a BIOS password and turn off USB boot.
- The Games folder is kept, so customers can also damage it. Game settings saved inside Windows are wiped.
- Windows and Vanguard updates made while frozen are lost, so do them in `thaw`. Setup turns off automatic Windows Update downloads while frozen.
- Hibernation and BitLocker don't work with this kind of boot.
- Windows is installed fresh inside the VHDX, so drivers and launchers need installing once per PC.

## Needed from you

1. **Windows edition on the shop PCs** (Settings > System > About). Home is reported not to support this boot method. Enterprise or Education would make Unified Write Filter the simpler choice.
2. A Windows 11 ISO from Microsoft, saved on this computer.
3. `sudo apt install clang lld swtpm`
4. One shop PC for the step 0 game test, with at least 150 GB free.

## Verification

- `cargo test` on Linux: every row of the table, and a power cut after every action.
- `cargo xwin build --release --target x86_64-pc-windows-msvc`, then in the VM:
  - Add files, install a program and change settings; reboot; all of it is gone and a file in `Games` is still there.
  - Kill the VM at random moments for 100 boots, including during `thaw` and `freeze`. It must start and be clean every time.
  - `thaw`, install a program, `freeze`: the program survives reboots. `rollback` removes it.
  - `uninstall`: the original Windows boots as before.
- Real PC: repeat the reset test and play a full match of each online game.
