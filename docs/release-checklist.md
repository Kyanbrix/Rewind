# Checklist before Rewind goes on a shop PC

Decided by the owner on 27 December 2026: careful testing comes first, there is no rush, and faults come before features.

## Rules

1. **No new features** until part A is done. Only fixes, tests and texts. Drives and folders stay switched off and are not part of the first release.
2. **One build passes everything.** Results of older builds show that a fix works, but they do not count for the release. If the code changes, part A starts again for the new build. The lead may accept an older result only for a part that the change cannot touch, and writes the reason here.
3. **A fault stops the release.** Find the cause first, then fix it, add a test that fails without the fix, and repeat the failed test 3 times on Windows.
4. **Every result has evidence:** build hash, date, number of runs, a log or picture, and what was not checked. "Passed" without a number of runs does not count.
5. **The release candidate is the `way-out` build**, because the menu is part of the release. It runs with small sessions if their own block (freeze, 10 power cuts, lost writes, slow disk) passes first; then all of part A runs in that mode only. If the block fails, part A runs with full-size sessions, and the space a 256 GB disk needs is checked again before part B.
6. Every power-cut row records the size of each layer and the free space of the real disk before and after.
7. `C:\Games` is checked in every test.
8. An open fault may stay only if the owner knows it in plain words and accepts it.

## A. On the Windows 10 test PC, all with the same build

| # | Test | Needed | Result |
|---|---|---|---|
| A1 | All tests on Linux, the full power-cut simulation, code checks | all pass | |
| A2 | Windows test program, as administrator and as SYSTEM | 0 failed | |
| A3 | New setup from a normal Windows, up to FROZEN | 2 of 2 | |
| A4 | Restart to clean: files, settings, programs and accounts of a customer are gone | 10 of 10 | |
| A5 | Thaw, install something, freeze, restart; the change is there | 5 of 5 | |
| A6 | Power cuts in normal use, while starting and just after | 30 of 30 clean | |
| A7 | Power cuts during freeze, among them 5 at the risky moment (0 to 4 s after Windows starts to shut down) | 15 of 15, no large file left | |
| A8 | Two and three power cuts in a row during a freeze: the first at the risky moment, each later one during the extra start of the layer. A cut that misses it does not count | 3 of 3 each | |
| A9 | Power cuts during a thaw and while THAWED | 6 of 6 | |
| A10 | Whole way through the window: standard account, normal administrator, UAC off, built-in Administrator | 2 of 2 each | |
| A11 | Wrong password, waiting time, clock changed forward and back | all as described | |
| A12 | Way out: Windows cannot start, menu, forgotten password from FROZEN and THAWED | 3 of 3 each | |
| A13 | Full disk and nearly full disk: still starts, right advice | 3 of 3 | |
| A14 | Freeze, thaw and start on a slow disk | 3 of 3 | |
| A15 | Windows Update while THAWED, then freeze; update waiting while FROZEN | 2 of 2 | |
| A16 | Memory and CPU of Rewind while idle, within the limits in `team.md` | measured | |
| A17 | 24 hours without a restart: memory, handles and files do not grow (as `team.md` asks). Then 50 restarts: no lost space | 1 run each | |
| A18 | Repair, and uninstall back to the normal Windows with `C:\Games` kept | 2 of 2 | |
| A19 | "Undo last update" and "Delete changes", also with a power cut during each | 3 of 3 each | |
| A20 | Power cut during setup, uninstall and repair: the normal Windows still starts, nothing is lost, it can be done again | 3 of 3 each | |
| A21 | Shut down and switch on again, and sleep, FROZEN and THAWED | 3 of 3 each | |
| A22 | Update from the build before to this one, with the first and the second freeze | 2 of 2 | |
| A23 | What `C:\Games` loses in a power cut while FROZEN, compared with a normal Windows | 10 cuts | |
| A24 | Restore points, page file and permissions of C:\ after setup and after 10 restarts | 1 run | |
| A25 | Accounts without a password: setup, menu, original Windows | 2 of 2 | |

## B. On one shop PC, no customers

| # | Test | Result |
|---|---|---|
| B1 | A copy of everything important on that PC exists | |
| B2 | Free space, Windows version, account type and slider, UEFI, Secure Boot, BitLocker, memory and type of SSD checked | |
| B3 | Setup, FROZEN, restart to clean, freeze and thaw | |
| B4 | Every game starts and plays one full match: Valorant, League, Crossfire PH, Roblox, Dota 2, CS2, one large story game | |
| B4b | Speed: start time of Windows and loading time of two games, 3 times each, before setup and FROZEN. SSD or hard disk noted. A memory write cache, as in Shadow Defender, is only considered if FROZEN is clearly slower | |
| B5 | A game update while THAWED, still there after the freeze | |
| B6 | The plug pulled 10 times: 5 in normal use, 2 while starting, 3 during a freeze. Part A cannot show how a real SSD behaves, so this row carries much weight | |
| B7 | Uninstall once and set up again | |

## C. The same PC with customers

One week without a fault that the owner had to repair. Then the other PCs, one at a time, and not more than one on the first day.

## Open faults

| Fault | Since | State |
|---|---|---|
| 40 GB file after a power cut during a freeze | next12 | fixed in next14, repeats running |
| Owner locked out with UAC off or as built-in Administrator | next13 and older | fixed in next14, one run each |
| A nearly full layer that was not closed cleanly is not noticed | next13 | small, known |
| Some starts in the VM take 43 to 63 s, at the VM's own logo | next12 | cause unknown, check on a real PC |
| Limit for restore points rises from 5 % to 10 % during setup | next12 | cause unknown |
| Customers with administrator rights can remove Rewind | design | waits for the owner's decision |
