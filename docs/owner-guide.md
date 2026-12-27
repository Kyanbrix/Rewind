# Rewind: guide for the shop owner

> **Draft, 27 December 2026.** Rewind is not ready for shop PCs yet. Lines marked **(not tested yet)** may still change.

## What the colours mean

| You see | Meaning | Customers? |
|---|---|---|
| **FROZEN**, blue snowflake | Everything is wiped at the next restart, except always-kept folders such as `C:\Games` | Yes |
| **THAWED**, yellow drop | Changes are kept. Use it to install and update. | No |
| **SAVING** or "Please wait" | The PC is locking in your changes and restarts by itself. Do not switch it off. | No |
| **CHECKING** | Windows has just started. Wait a moment. | Wait |
| **PROBLEM** | Open Rewind and read what to do | No |
| **ORIGINAL**, red | This Windows is not protected. Restart the PC from Rewind. | No |

To open Rewind, hold Shift and double-click its icon next to the clock. Then type the owner password.

## Every day

- A restart cleans the PC. Restart it between customers.
- Work that a customer wants to keep must go online or on a USB stick.
- After a power cut, the PC starts clean by itself.
- A file saved in `C:\Games` in the last half minute before a power cut can be lost. Windows does this without Rewind too.

## Install or update something

1. Open Rewind and choose **Thaw PC**. The PC restarts.
2. Check that it says **THAWED**. Install or update.
3. Restart once if Windows asks for it.
4. Open Rewind and choose **Freeze PC**. The PC restarts by itself, more than once. It can take several minutes.
5. **Wait until it says FROZEN** before a customer uses it.

If the power goes out just after step 4, the PC may still be THAWED. Your changes are kept. Choose **Freeze PC** again.

## Update Rewind itself (not tested yet)

The first freeze after an update is still finished by the old version. Keep the power on until the PC says **FROZEN**, and do not update during bad weather or when a power cut is likely.

## Two passwords

| Password | Opens |
|---|---|
| **Rewind password** | Rewind: freeze, thaw, settings |
| **Original Windows password** | The original Windows, for repairs and for a forgotten Rewind password |

- They must be different. Write both on paper, and keep it away from the PCs.
- Forgot the Rewind password? Click **Forgot password?** in Rewind and follow the steps. **(not tested yet)**
- If both are lost, Rewind has no way around that.

## The menu when the PC starts (not tested yet)

It appears for 10 seconds after a start that failed. Staff should do nothing, or press **Enter** if it waits. The marked line is always the Windows for customers. If the same PC shows it again and again, the staff should call you.

## The original Windows

- Only for repairs. Never let a customer use it.
- Always leave it with **Restart PC** in Rewind, not from the Start menu. Rewind then checks that every account there has a password.
- Never remove a password there.

## Disk space

- Rewind says when a disk gets too full, and how many GB to delete.
- If a warning tells a customer that the PC restarts soon, let it restart.

## Do this once on every PC

1. Set a BIOS password.
2. Turn off starting from USB in the BIOS. Rewind cannot do this for you. Without it, anyone with a USB stick can get around Rewind.
3. Customers should not use an administrator account. An administrator can remove any protection, including Rewind. **(How Rewind helps with this is not decided yet.)**

## Emergency

This part is empty until the steps have been proved on a real Windows.
