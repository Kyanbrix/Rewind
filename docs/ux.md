# Rewind screens

Owned by the UX designer. Sizes are logical pixels at 100 % scale. Copy in quotes is exact.
Drawn examples: `/tmp/claude-1000/s/657057592010/scratchpad/ux/screens.png` and `tray.png`.

**Rules**
1. The first thing seen on every screen, before and after sign-in, is **FROZEN** or **THAWED**.
2. No padlock anywhere, not even in the program icon. "Lock", "unlock" and "protected" are not used on screen.
3. "Freeze" and "thaw" are only for the PC. For the app, the words are "sign in" and "sign out".
4. Amber, the drop and the stripes are used only for THAWED. Blue and the snowflake only for FROZEN. The one exception is the symbol inside the "Thaw PC" and "Freeze PC" buttons.
5. Short sentences, one idea each. Say "PC", "restart", "changes", "customers".

## 1. State at a glance

The left sidebar goes away. It only has room for a 56 px word. A band across the full width takes its place.

```
┌──────────────────────────────────────────────────────────┐
│  ❄      THIS PC                                          │ band, 176 high
│ ❄❄❄     FROZEN                                           │ color of the state NOW
│  ❄      Customers can use this PC.                       │
├──────────────────────────────────────────────────────────┤
│ After restart  [❄ FROZEN]  All changes since … wiped.    │ strip, 48 high
├──────────────────────────────────────────────────────────┤ chip has the color of the NEXT state
│ page                                                     │ scrolls if needed
├──────────────────────────────────────────────────────────┤
│ Check again   More options             Sign out of Rewind│ footer, 52 high
└──────────────────────────────────────────────────────────┘
```

| | Large band | Small band |
|---|---|---|
| Used when | Window at least 520 high, on Home and Sign in | Window under 520 high, and always on all other pages |
| Height | 176 | 124 |
| Symbol | 120, at x 28, centered above the stripes | 84, same |
| Text starts at | x 172 | x 136 |
| "THIS PC" | bold 16, baseline y 34 | not shown |
| State word | bold **84**, baseline y 106 | bold **64**, baseline y 60 |
| Line under it | bold 20, baseline y 138 | bold 18, baseline y 92 |

If a word is too wide, shrink only that word until it fits. Never wrap it.

**Slim band**, for all pages except Home, Sign in and Restarting when the window is under 520 high (1366 x 768 at 150 %): 64 high, symbol 40 at x 28, word bold 40 at x 84, and the line under the word moves to the right of it, regular 16, on the same baseline, 16 px after the word. THAWED keeps its stripes, 8 px high.

**Buttons of a page:** on every page except Home and Sign in, the page's own buttons ("Cancel", "Back", "Next", "Save new password", "Restart and thaw" …) are in the footer, on the left, first "Cancel" or "Back", then the main one. The footer is then 64 high. "Sign out of Rewind" stays on the right. So buttons never cover the page and are always visible.

**THAWED only:** the bottom 14 px of the band is a stripe of slanted INK and amber bars (20 px bar, 20 px gap, leaning right by 14 px). FROZEN has a plain edge. This makes the two different in shape as well as color.

**Strip:** background `#E9EEF2`. "After restart" regular 16 `#445160` at x 28. Chip at x 136: 32 high, corner 4, symbol 20, word bold 17. Then the sentence, regular 16, 14 px after the chip. If the sentence does not fit, the strip grows to two lines.

### States

| State | Word | Symbol | Band | Line under the word |
|---|---|---|---|---|
| Frozen | FROZEN | snowflake | `#0A4F8F`, white text | "Customers can use this PC." |
| Thawed | THAWED | water drop | `#FFC20E`, INK text, stripes | "Do not let customers use this PC." |
| Finishing | SAVING | two round arrows | `#4A5663`, white | "Do not switch off this PC." |
| Not installed | NOT SET UP | ring with a bar across the middle | `#4A5663`, white | "Rewind is not set up on this PC." |
| Setup did not finish (`protection` Problem, `booted` Original, and `problem` starts with "The setup of Rewind did not finish") | NOT SET UP | ring with a bar across the middle | `#4A5663`, white | "Setup did not finish. This PC is not protected." |
| Original | ORIGINAL | PC screen on a stand, outline | `#4A5663`, white | "This is the original Windows. Not for customers." |
| Original, nobody asked for it (`protection` Problem, `booted` Original) | ORIGINAL | triangle with "!" | `#B3201F`, white | "This PC is not protected. Do not let customers use it." |
| Problem | PROBLEM | triangle with "!" | `#B3201F`, white | "Do not let customers use this PC." |
| Status failed | UNKNOWN | "?" in a disc | `#4A5663`, white | "Do not let customers use this PC yet." |
| Checking | CHECKING | two round arrows | `#4A5663`, white | "Please wait." |
| Restarting | RESTARTING | two round arrows | `#4A5663`, white | "Do not switch off this PC." |

Never write "NOT FROZEN": from far away it reads as FROZEN.
"PROBLEM" in the first 2 minutes after Windows starts is shown as CHECKING with "Rewind is getting ready.", because the service needs a moment at every start. After 2 minutes, show PROBLEM. If `problem` starts with "The next clean start is not ready yet", after 5 minutes, because closing a virtual disk can take 3 minutes on Windows 10. While CHECKING, look again every 5 seconds. This wait does not apply to the original Windows, nor if `problem` contains "The disk is too full.": both are shown at once.

### Do this soon

`warning` is something to do soon, such as a disk that is filling up. The PC is still protected, so the band does not change. Home shows a box with an INK bar under the heading, or under the red `problem` box: "Do this soon" and the text as it is. While FROZEN, the heading is then only "Ready for customers." The tray tip is the state, the first sentence of `warning`, and "Please tell the staff."

If `problem` contains "The disk is too full.", a restart can make it worse: the main button is "Check again": "After you have made room.", and "Restart PC" comes last, with "Only after you have made room." The strip says UNKNOWN, "Windows may not start. Make room first." If `problem` says "The space for the thawed changes is not reserved. There is no room", "Delete changes" is the main button ("Everything since the last thaw is lost. Then make room and thaw again."), and "Freeze PC" comes next ("Use this to keep the changes."). If it says "The next restart may not be clean. The changes could not be locked in, and there is no room", "Check again" leads too, and "Restart PC" comes second. Every question that leads to a restart then starts with "The disk is too full. After a restart Windows may not start. Make room first." In the original Windows see "Disk too full in the original Windows".

If setup refuses and names a smaller size, the page says "A size of 57 GB fits. It is chosen below now." and that size is filled in.

### Not protected

If the PC starts the original Windows and nobody asked for it, the tray opens the window by itself, once after every sign-in and for every user. No password and no Windows question comes first, or a customer could press "No" and nobody would see the warning.

- Box with a red bar: the text of `problem`. If there is none: "The Windows for customers did not start. This is the original Windows."
- Main button "Restart PC": "Try this first." It asks as usual and needs no password.
- "Repair Rewind": "Use this if the warning comes back after a restart. Windows asks for an administrator, then Rewind asks for the owner password." It opens Rewind as administrator with the Sign in page. Home there has "Restart PC" and "Repair Rewind" first.
- Tray: the Problem icon, "NOT PROTECTED. Do not let customers use this PC."

**Disk too full in the original Windows** (`problem` contains "The disk is too full.", or `warning` does when somebody asked for the original Windows). A restart would fail, so none is offered:
- Box with a red bar: the text from that sentence on. What comes before it advises a restart.
- Main button "Check again": "After you have made room." As soon as there is room, the page is the normal one with "Restart PC".
- "Delete changes", if the next start is a thawed layer: "This makes room, but everything since the last thaw is lost." Without administrator rights, Windows asks for them, then Rewind asks for the owner password. The question says: "This makes room on the disk. If there is enough then, the PC restarts now and is FROZEN."
- Strip: UNKNOWN, "Windows may not start. Make room first."

**Damaged changes** (`problem` contains "The changes since the last thaw are damaged.", found by a freeze): "Delete changes" is the main button: "Everything since the last thaw is lost. The version before it is still there." No restart is offered. While the thawed Windows still runs, there is also "Freeze PC": "Checks the changes again. Copy your own files to another drive first." Strip: UNKNOWN, "Windows may not start. Delete the changes first."

A start of the original Windows that somebody asked for keeps the grey band.

### After restart

The chip shows the state for `next_boot`: Session is FROZEN, Layer is THAWED, Original is ORIGINAL.

| Now | Chip | Sentence |
|---|---|---|
| Frozen | FROZEN | "All changes since the last start are wiped." |
| Thawed | THAWED | "Stays THAWED. All changes are kept." |
| Finishing | FROZEN | "The PC restarts by itself. Your changes are kept." |
| Not installed | NOT SET UP | "Nothing is wiped." |
| Original | FROZEN | "The Windows for customers starts." |
| Original | THAWED | "The Windows for customers starts. Changes are kept." |
| Problem | FROZEN | "Rewind tries to start FROZEN." |
| Problem | THAWED | "Changes are kept after that." |
| Problem | ORIGINAL | "The original Windows starts." |
| Restarting after "Thaw PC" | THAWED | "Changes are kept after that." |
| Restarting after any other freeze action | FROZEN | "Customers can use it after that." |
| Restarting to the original Windows | ORIGINAL | "The original Windows starts." |
| `next_boot` missing | UNKNOWN | "Rewind cannot tell what happens." |
| Status failed, checking | no strip | |

### Symbols

One solid color each. In a unit square, exact points are in `ux/symbols.py` next to the pictures.
- **Snowflake:** 6 arms, length 0.45, width 0.10, round ends, first arm straight up. Each arm has two side branches from 0.24, length 0.17, width 0.08, at 45°.
- **Drop:** circle radius 0.33 at (0.5, 0.64), with straight sides that touch it and meet at (0.5, 0.02). Solid, no shine.
A sun is not used for THAWED: at 16 px it looks like the snowflake.

**Program and window icon:** two white triangles pointing left (rewind sign ◀◀) on an INK disc with a white 1 px edge, for dark taskbars. It must not show a state, or the taskbar would seem to say FROZEN when the PC is THAWED.

## 2. Tray icon

Draw each size (16, 20, 24, 32) on its own. Do not shrink a big picture. The outside shapes differ, so color is not needed to tell them apart. A 1 px outer edge keeps them visible on light and dark taskbars.

| State | Icon | Tooltip |
|---|---|---|
| Frozen | Blue square, corner 2, white 1 px edge, white snowflake. At 16 and 20: 6 plain arms, width 0.145, no branches | "FROZEN. Files saved on this PC are wiped at restart." |
| Thawed | Amber disc, INK 1 px edge, INK drop, 70 % of the size | "THAWED. Changes are kept. For staff only." |
| Problem | Red triangle, white 1 px edge, white "!" | "Please tell the staff: this PC needs a check." |
| Finishing | Slate disc, white 1 px edge, three white dots | "Please wait. Do not switch off this PC. It restarts by itself." |
| Checking, first 2 minutes of a problem (5 minutes for "The next clean start is not ready yet"), status failed for less than 60 seconds | Same slate disc | "Rewind is checking this PC." |
| Status failed or without an answer for 60 seconds, counted from the start of Windows or the last good answer | White disc, slate 1 px edge, slate "?" | "UNKNOWN. Do not let customers use this PC. Restart it. If this comes back, tell the owner." |
| Original | Same slate disc | "Original Windows. For staff only." |

- The icon never blinks or moves. FROZEN never shows a message by itself.
- **Click (left or right), Enter or Space** opens the same small menu:
  1. State line, not clickable: "This PC is FROZEN" / "This PC is THAWED" / "This PC restarts by itself" / "This PC needs a check" / "Checking this PC" / "Rewind cannot check this PC" / "Original Windows"
  2. Separator
  3. "Open Rewind (staff only)" starts the full window. Windows asks for the administrator first, then Rewind asks for the owner password. If the user says no to Windows, show nothing.
- **Shift + double-click with the left button** opens Rewind directly, as in Deep Freeze: Windows asks for the administrator, then the Sign in page, then Home. While Shift is held, a single click shows no menu, so the menu cannot get in the way of the double-click. The menu item stays, for owners who do not know the shortcut.
- If Rewind is already open, bring that window to the front instead of opening a second one.
- There is no Exit item. No freeze, thaw or restart in the menu.
- **Reminder while THAWED:** a Windows notification when a user signs in, and again every 30 minutes.
  Title "This PC is THAWED". Text "Do not let customers use it. When you finish, open Rewind and choose Freeze PC." Clicking it does the same as "Open Rewind (staff only)".
- Check the state every 30 seconds, and when the menu opens. A check without an answer after 20 seconds counts as failed, and after 60 seconds it is ended. After Finishing, the icon stays "Saving" for 10 minutes without an answer, because the words for UNKNOWN ask for a restart, which is wrong then. The reason of a failure is only shown in the window, because customers can see the tray.
- Windows hides new tray icons behind the "^" arrow. Then nobody sees the state. If setup cannot turn this off, show this note once on Home, while THAWED only: "To always see the state by the clock, drag the Rewind icon out of the ^ menu. Then freeze this PC." Link "Close this message".

### Notices about a full disk
The service writes a notice, and the tray program shows it at the bottom right of the screen in use, above everything else. It never takes the keyboard, also not when somebody clicks it, and it has no taskbar button. Width 460, white, a band of 60 with the warning triangle and the title (bold 21), then the text of the service (16).

| Kind | Title | Band | Closes |
|---|---|---|---|
| For customers: tell the staff | "Please tell the staff" | INK | By itself after 20 seconds, or with "Close" |
| Restart | "This PC restarts in 57 seconds", then "This PC restarts now" | Red | Not by the customer. By itself 60 seconds after the time, if no restart came |
| While THAWED | "The disk is almost full" | INK | With "Close" |

- The warning sound of Windows plays when a notice opens, and again 30 and 10 seconds before a restart.
- All of them close as soon as the service takes the notice back.
- A program in exclusive full screen can cover the notice. The sound still plays.
- If somebody has ended the tray program, nobody sees a notice.

## 3. Password

### Which page opens first
| `Status` | First page |
|---|---|
| Not installed, `password_set` false | Setup. No sign-in, because there is no password yet |
| `password_set` true | Sign in |
| Installed, `password_set` false | "No password" help, below |
| Status failed | UNKNOWN band, the failure message, "Check again". No actions |

### Sign in
The band and strip are always visible here and keep updating.
```
[ large band ]
[ strip ]
 Owner password                                bold 21
 [ ••••••••                    ] [ Show ]      field 360 x 46, text 20; button 86 x 46
 Caps Lock is on.                              only when true
 [ Sign in ]                                   main button, 140 x 46
------------------------------------------------------------
 Check again                          Forgot password?
```
- The cursor is in the field when the window opens, and again after every wrong try. Enter signs in. Tab order: field, Show, Sign in, Check again, Forgot password.
- "Show" changes to "Hide" and shows the letters. It goes back to hidden after each try and when the window loses focus. Its spoken name is "Show password" / "Hide password".
- An empty field: "Type the owner password." Do not count it as a try and do not run anything.
- While checking: the button reads "Checking…" and does nothing. The field stays as it is.
- Messages appear between the field and the button, bold 16. The space (24 px) is always reserved so that the button never moves.

| Case | Message | Color |
|---|---|---|
| Caps Lock on | "Caps Lock is on." with a small "!" triangle | INK |
| Wrong | "Wrong password. Try again." Select all the text | `#B3201F` |
| Wrong and Caps Lock on | "Wrong password. Caps Lock is on." | `#B3201F` |
| Must wait | "Too many wrong tries. Wait 0:30, then try again." Counts down each second | `#B3201F` |
| Wait is over | "You can try again now." Cursor goes back in the field, which is empty | INK |
| Other failure | the message from `rewind.exe`, with "Show details for support" | `#B3201F` |

- The wait: read the number in "Wait N seconds" from the `rewind.exe` message. The field and "Sign in" are off during the wait. "Forgot password?" still works. A link "Open as Windows administrator" under the message opens Rewind again with administrator rights, where wrong tries by customers do not count. The owner password is still asked. The countdown is only a display; `rewind.exe` decides.
- Keep the password only in memory while signed in, because each command needs it. Wipe it at sign-out and when the window closes.

### Sign out
- Footer link on every page after sign-in: **"Sign out of Rewind"**. It goes to the Sign in page. No question is asked.
- After 5 minutes without a key, click or mouse move in the window, sign out. The Sign in page then shows, above "Owner password", regular 16: "You were signed out after 5 minutes without use. This did not change the PC."
- Never sign out while a command runs or the PC restarts. The 5 minutes start again when the command ends.
- A confirmation page that was open is cancelled.

### Forgot password
A page in the same window. Small band, strip, then:

> **Forgot the owner password?** (bold 21)
> "Nobody can read the old password. You can set a new one from the original Windows on this PC. Games, updates and the state of the PC do not change."
> "In the original Windows, open Rewind and choose “Set a new password”."
> "If the button does not work: hold the Shift key and choose Restart in the Start menu. Then choose “Use another operating system” and “Original Windows (owner only)”." (regular 15, `#445160`)
>
> [ Back ] [ Restart to the original Windows ]

- The button asks first (section 5, "Restart to the original Windows"). Then it runs `rewind.exe original` as Windows administrator, without the owner password.
- If the owner says no to Windows, the page stays and shows nothing. If the command fails, a box with a red bar on this page says so.
- The Shift + Restart text needs a test on a real PC, because setup turns off the start menu for choosing Windows. It is in one place in the code.

**On a PC with a start menu** (`start_menu` in `status`) the original Windows has a password of its own, and `rewind.exe original` refuses without the owner password. There the page has another button and other steps. After the first paragraph:

> While FROZEN, bold: "The PC restarts. Everything done on it since it started is lost, also open work." Otherwise, bold: "The PC restarts. Work that you did not save is lost."
> 1. "A menu appears for 10 seconds. Choose “Original Windows (owner only)” there."
> 2. "Sign in with the password for the original Windows. It is not the password of Rewind."
> 3. "Open Rewind there and choose “Set a new password”."
>
> "Is that password lost too? Rewind has no way around it, so keep it on paper, away from this PC."
>
> [ Back ] [ Restart and show the menu ]

- The button asks first (section 5). Then it runs `rewind.exe menu --json`, without a password and without administrator rights.
- A normal restart shows no menu, because the service chooses the next start after each good start of Windows. So never write "restart and choose in the menu". The button does not say "start menu", because that is something else in Windows.
- Shift + Restart and switching the PC off are not on this page: nobody has tested them, and nobody should learn to cut the power.
- If `rewind.exe` refuses, the box with the red bar on this page says why. The words of `rewind.exe` that are not plain are replaced, and are then under "Show details for support":

The owner’s guide gets the emergency way (a start that is interrupted brings the menu) only after it has worked in a test on Windows. The window never describes it.

| Reason | Text |
|---|---|
| The PC saves changes | "This PC is saving changes. Wait until you see FROZEN, then try again." |
| Another start is waiting | "Windows has to finish something first, such as an update. Restart this PC from the Start menu, then try again." |
| An account of the original Windows is open | "Customers could use the original Windows, so the menu is not shown." Then which account, from `rewind.exe`, and "Only somebody who knows the owner password can change that. For an emergency, see the owner’s guide." |
| Setup did not close the original Windows | "Setup did not finish, and customers could use the original Windows. So the menu is not shown. Only somebody who knows the owner password can change that. For an emergency, see the owner’s guide." |
| Windows started less than a minute ago | From `rewind.exe`: "Windows has just started. Try again in N seconds." |
| The next start is not ready | From `rewind.exe`: "The next start is not ready yet. Try again in a minute." |

**In the original Windows** the Sign in page has the main button "Sign in" and, below it, a plain button "Set a new password". The footer link "Forgot password?" is not shown here. It opens the same form as "Create a password" with the title "Set a new owner password" and the button "Save new password", and runs `password reset`. Afterwards the owner is signed in, with the message "Done. The new password is saved."

**Installed but no password:** title "No owner password on this PC", text "Set one from the original Windows on this PC.", then the same button and the same text about Shift + Restart. On a PC with a start menu: the sentence about lost work, the button from above, and then the steps, so that the button is visible in a small window too.

### Create password (during setup)
**Layout of all password forms:** labels on the left (x 28, 190 wide, bold 17), fields at x 218 (360 x 46), 10 px between rows, "Show" beside the first field only. "At least 6 characters." is to the right of the last field, 12 px after it. One line for messages (24 px, always reserved) is under the last field.

Setup has short steps: "Step 1 of 2: What to keep" (drives, folders and size) and "Step 2 of 2: Owner password", and up to two more for the original Windows, see below. The number of steps comes from `rewind.exe accounts --json`; before its answer the title is only "Step 1: What to keep", and "Next" after the owner password waits for it. Each step has "Back" and "Next". Then the confirmation.

> Step 2 of 2: Owner password (bold 21)
> "Rewind asks for this password each time you open it. Write it on paper and keep it away from this PC."
> "New password" [field 360 x 46] [ Show ]
> "At least 6 characters." (regular 15, `#445160`)
> "Same password again" [field 360 x 46]
> [ Back ] [ Next ]

- "Show" works for both fields.
- Check only when "Next" or Enter is used. The cursor goes to the wrong field:
  - "Use at least 6 characters."
  - "The two passwords are not the same."
- Caps Lock hint as above. Enter in the first field goes to the second.

### The original Windows
Customers must not get into the original Windows, so setup gives its accounts without a password one that the owner chooses. An older `rewind.exe` does not ask, and then these pages do not appear.

**Step 3: "Password for the original Windows"** (`ask_new`)
- "The original Windows stays on this PC for repairs. This password keeps customers out of it. The Windows for customers does not change." "It becomes the Windows password of Shop there. The original Windows no longer signs in Shop by itself."
- Bold: "Write this password and the Rewind password on paper. Keep them away from the PCs."
- Typed twice. The Rewind password is refused: "Not the Rewind password: if you forget it, you need this one."

**Step 4: "Check that you can sign in"** (`ask_current`)
- "After setup, nobody gets into the original Windows without a password. So Rewind checks first that yours works." One administrator is enough. With more than one, the owner chooses whose password he knows.
- Link "I only know my PIN": how to set a new password, for a local account with `net user "Owner" *`, for a Microsoft account at account.microsoft.com. What can be lost comes before the command. "Back" keeps everything that was typed, "Check again" reads the accounts again.

**Refusals.** Setup checks both passwords before it changes anything. The page with the refused password opens again with the text of `rewind.exe` in a box with a red bar. If the password itself is wrong, it is selected.

**Setup cannot start yet** (`problem`, or no answer): the reason and "Check again". There is no "Next".

**Removing Rewind** (`original_password_set`): before the question, the page "Password for the original Windows" with "Back", "Next" and "I do not know it". Without the password, the question has a second box: "You did not type the password for the original Windows. Without it, the accounts keep the password that they have now. If you do not know that one either, set a new one in Windows first, while you are signed in. Otherwise nobody can sign in to them after this."
Removing an unfinished setup never asks for it. The window that ran the setup still knows it and sends it. Otherwise the message says which accounts keep the password.

**On the sign-in screen of the original Windows** (written by `rewind.exe`): this is the original Windows, not for customers, restart the PC, and call the owner if it comes back.

### Change password (in More options)
Title "Change owner password". Fields "Old password", "New password" with "At least 6 characters.", "Same password again". Buttons "Back" and "Save new password".
Wrong old password: "The old password is wrong." in the message line, with the cursor in that field. The wait works as above. Success: go to Home with "Done. Use the new password next time."

## 4. Main screen

```
 Finished installing and updating? Freeze this PC.        bold 21
 [ ❄ Freeze PC   ]  Saves your changes. The PC restarts   280 x 54, bold 20, symbol 22
                    by itself, then customers can use it. regular 16, INK
 [ Delete changes ] Undo everything since you thawed …    280 x 43, bold 17
------------------------------------------------------------
 Check again   More options            Sign out of Rewind
```
Only the first button is filled (INK, white text). All others are white with a border. The row of facts (Windows, Secure Boot, free space) moves to More options.

| State | Heading | Buttons, first one filled: "label" and text beside it |
|---|---|---|
| Frozen | "Ready for customers. You do not need to do anything." | "Thaw PC": "To install or update games and Windows. The PC restarts. After that, changes are kept." |
| | | "Undo last update", if `can_roll_back`: "Use this if the last update causes problems." |
| Thawed | "Finished installing and updating? Freeze this PC." | "Freeze PC": "Saves your changes. The PC restarts by itself, then customers can use it." |
| | | "Delete changes": "Undo everything since you thawed this PC, then freeze it." |
| Finishing | "Saving your changes. This can take a few minutes." | None. Text: "Do not switch off this PC. It restarts by itself, maybe more than once. When you see FROZEN, customers can use it." |
| Original | "Restart to go back to the Windows for customers." | "Restart PC": "Use this when you are done here." |
| | | "Repair Rewind": "Use this if the Windows for customers does not start." |
| | | "Delete changes" and "Undo last update", if they apply |
| Problem | the `problem` text, in a box with a red bar | "Restart PC": "Try this first." Then "Delete changes" and "Undo last update", if they apply |
| Status failed | the failure message | "Check again" as the filled button, "Show details for support" |

- Problem, below the buttons: "Still a problem after a restart? Choose More options, then “Start the original Windows”, and use “Repair Rewind” there."
- "Restart PC" is a normal Windows restart and needs no `rewind.exe` command. Only in the original Windows, with administrator rights, `rewind.exe restart` does it, so that Windows does not show its boot menu for 10 seconds. If that does not work, Windows restarts the PC as usual. It still asks first (section 5). If this cannot be built now, leave the button out and write "Restart this PC from the Start menu." in its place.
- The text beside a button uses all the width up to the page edge.
- SAVING and CHECKING have no "More options" link.
- With only one row, do not fill the empty space with anything.

### Not set up
Heading: "Step 1 of 2: What to keep". No second heading above it. The form and its texts stay, with these changes:
- "Size of the protected disk" becomes "Space for Windows and programs".
- The last sentence of the intro becomes: "After setup, files on the desktop and in Documents are wiped at every restart."
- Main button: "Next". It sits at the right of the footer, where it is always visible.

**Step 1 of setup** has the slim band and three parts: "Other drives", "Folders with their own setting" and "Space for Windows and programs". Three drives must fit at 880 x 580 without scrolling. Intro: "After setup, everything on drive C: is wiped at every restart, also the desktop and Documents."
- Drives and folders use the same rows as the page below. "Change" switches between Always THAWED (default) and FROZEN at once, without a question. Folders have "Remove".
- No drives: "No other drive can be frozen on this PC now. Drives that are not listed are never wiped."

### Setup did not finish
Shown when `rewind.exe` stopped during setup, also when the window is opened later. Small band, no strip, and nothing else is offered: no "Set a new password", no "More options".
- Box with a red bar: "Setup did not finish. This PC still runs the original Windows." and "First remove what setup left behind. After that, you can start setup again."
- No password field at first. Windows has asked for an administrator already. `rewind.exe` decides if that is enough, for example not when files of a frozen drive were moved. Only when it refuses (exit code 3), the page shows "Owner password that you chose for setup" with the cursor in it and "Type the owner password."
- "Show details for support": what the crashed command left, or `problem`. The command names in `problem` are never shown as the main text.
- One filled button: "Remove the unfinished setup" (`uninstall --yes`). It asks nothing more. Then the first step of setup opens with "What setup left behind is removed. You can start setup again."

If setup stopped before it changed anything, the first step of setup opens at once with "Rewind stopped unexpectedly. This PC still runs the original Windows. You can start setup again." Any other command that ends without an answer says "Rewind stopped unexpectedly and did not say if it finished." and the state that was read again after it.

### Drives and folders
Opened with a button on Home. The text beside it says which drives are not wiped while the PC is FROZEN: "Drive D: is always THAWED. Its files are not wiped." Otherwise: "Choose what is wiped at a restart and what stays."

- Said once, above the list: "Always THAWED is never wiped. Right for a games drive. FROZEN goes back to how it was at every restart. Game updates on it are lost too." While the PC is THAWED: "This PC is THAWED now, and so are all drives and folders. These settings work again after you freeze it."
- One row per drive: letter, name, size, free space, a chip with FROZEN (blue, snowflake) or Always THAWED (amber, drop), and "Change". C: is first: "Windows. Always follows this PC." A drive that cannot be frozen has no button, and "Cannot be frozen:" with the reason after its size.
- Then "Folders with their own setting" with "Add a folder" beside it, and one row per folder: path, size, chip, "Change" and "Remove" side by side. A folder on C: has only "Remove", because C: is wiped anyway; "Change" appears there only while it is being added, to try again. While it is being removed it has "Keep". Two folders must fit at 880 x 580 without scrolling.
- Under a row, only when it applies: "After the next restart: FROZEN", the `note` from `rewind.exe` (what is going on, or what to do next), "Drive D: has the same setting, so this changes nothing now.", and the last refusal in red. Refusals are never shown as a general error.
- Moving files goes on after the command ends. Do not say "Done"; the note says how far it is.
- When old files can be deleted: "The files are moved. The old files still use 214 GB. Delete them when you have checked that everything works." and the button "Delete the old files".
- "Old copies" at the bottom, only when there are any: "Rewind kept these files from earlier. They take space." One row per copy: original path, size, "Delete". While an older version needs it: "Needed for Undo last update" and no button. Question: "Delete this old copy?", lost: "The old copy of C:\Riot Games (41 GB), with all files in it. You cannot undo this.", text "The folder that you use now stays as it is.", button "Delete copy" (red).
- Changes that move files need a THAWED PC. Otherwise a page "Thaw this PC first" offers "Thaw PC". This is checked before a folder is chosen. "Remove" of a moved folder whose drive is FROZEN shows at once: "Drive D: is FROZEN. Set it to Always THAWED and restart the PC first."
- "Add a folder": the owner chooses the folder first. It gets the only setting that differs from its drive. If there is none, the reason is shown at once: "Drive E: is FROZEN or changing. A folder on it can have its own setting only while E: is Always THAWED." Only then a page says that Windows asks for an administrator. Rewind opens again, asks for the owner password, and then asks about that folder. If the owner says no to Windows, nothing is shown.

### More options
Small band, then rows like on Home, all with a border, never filled:

| Row | Shown when | Text beside it |
|---|---|---|
| "Change password" | always | "Change the owner password." |
| "Start the original Windows" | not in the original Windows | "To repair or remove Rewind, or to set a new password." |
| "Repair Rewind" | original Windows | "Use this if the Windows for customers does not start." |
| "Remove Rewind" | original Windows | "Customers' changes will not be wiped any more." |

`rewind.exe` refuses `repair` and `uninstall` anywhere else, so do not offer them there.
Under the rows, "About this PC" (bold 17), then one line, regular 16: "Windows 11 Pro 24H2 · Secure Boot on · 212 GB free · 2 saved updates". It may wrap.

## 5. Confirmations and progress

Layout: small band and strip, title bold 25, optional box with a red bar, text regular 17. Buttons in the footer.
"Cancel" is first and has the focus, so Enter by accident changes nothing. Esc cancels. The second button repeats the action and is INK, or red `#B3201F` if it cannot be undone. The box is only for losses; remove the blue "Nothing will be lost." box.
**While a confirmation is open the strip shows the state after that action**, so the owner sees the result before saying yes.

| Action | Title | Box "This will be lost" | Text | Button |
|---|---|---|---|---|
| Setup | "Set up Rewind now?" | | "Rewind copies this Windows. This can take an hour or more. Do not use this PC or switch it off. It restarts when it is done, and then it is FROZEN." Then the choices again: "Always THAWED, never wiped:" and "Also FROZEN, wiped at every restart:". Without a folder to keep: "You did not choose a folder on drive C: to keep. Game updates on drive C: will be wiped at every restart." | "Start setup" |
| Thaw | "Thaw this PC?" | "Everything done on this PC since it started, also open work." | "The PC restarts now and is THAWED. Changes are kept until you freeze it. Do not let customers use it during that time." | "Restart and thaw" |
| Freeze | "Save changes and freeze this PC?" | | "Close all programs first. The PC restarts by itself, maybe more than once. Do not switch it off. When you see FROZEN, customers can use it." | "Restart and freeze" |
| Delete changes | "Delete the changes and freeze this PC?" | "Everything you installed or changed since you thawed this PC. You cannot undo this." | "The PC restarts now and is FROZEN." | "Delete changes" (red) |
| Undo last update | "Undo the last update?" | "Everything you installed or changed the last time this PC was THAWED. You cannot undo this." Only if a drive or folder is FROZEN, add: "FROZEN drives and folders also go back to how they were before that update, but never to before you last set them to FROZEN." | "The PC restarts now and is FROZEN, as it was before that update." | "Undo update" (red) |
| Restart PC | "Restart this PC now?" | | "Close all programs first." | "Restart" |
| Original | "Start the original Windows?" | "Everything done on this PC since it started, also open work." Only when FROZEN | "The PC restarts one time into the original Windows. Changes there are kept, so it is not for customers. To come back, restart the PC." | "Restart" |
| Restart to the original Windows (forgotten password) | "Restart to the original Windows?" | As above, only when FROZEN | "Windows asks for an administrator first. Then the PC restarts one time into the original Windows. Open Rewind there and choose “Set a new password”." | "Restart" |
| Restart and show the menu (forgotten password, PC with a start menu) | "Restart and show the menu?" | As above, only when FROZEN | "Close all programs first. After the restart you have 10 seconds to choose “Original Windows (owner only)” in the menu." | "Restart" |
| Freeze a drive or folder, first time | "Freeze drive D:?" | | "Rewind first copies all its files into its own storage and checks them. This can take hours. You can keep working, but leave the PC on. This page says when to restart. The original files stay until you delete them here." Then "After the next restart, it goes back to how it was at every restart. Game updates on it are lost too." | "Freeze" |
| Freeze again | the same | | only the second text | "Freeze" |
| Always thaw | "Always thaw drive D:?" | | "After the next restart, it is never wiped. Changes made before that restart can still be wiped." | "Always thaw" |
| Delete the old files | "Delete the old files of drive D:?" | "The original files from before the move (214 GB). You cannot undo this." | "The files that you use now stay. Open some of them first and check that they work." | "Delete old files" (red) |
| Remove a folder from the list | "Remove this folder from the list?" | | The path, "The files are not deleted." and what happens to the folder then | "Remove from list" |
| Repair | "Repair Rewind?" | | "This rebuilds the parts that start the Windows for customers. Your saved updates stay. The PC restarts when it is done." | "Start repair" |
| Remove | "Remove Rewind from this PC?" | "The Windows for customers, with all programs, updates and files in it. You cannot undo this." | "The original Windows stays, and so do the folders you chose to keep. After this, changes by customers are not wiped any more." | "Remove Rewind" (red) |

If "Thaw PC" is pressed in FROZEN and the owner says yes, no other question follows. One question per action.

### While it works
Small band with the state now. The strip shows the state after the action. No footer.

| Action | Title |
|---|---|
| Setup | "Setting up Rewind" |
| Thaw | "Preparing to thaw" |
| Freeze | "Saving changes" |
| Delete changes | "Deleting changes" |
| Undo last update | "Undoing the last update" |
| Original | "Preparing the original Windows" |
| Repair | "Repairing Rewind" |
| Remove | "Removing Rewind" |

Then the moving bar, the last line from `rewind.exe` (bold 17), "Working for 2 min 05 s" and "Do not switch off this PC. Keep this window open."
If the owner tries to close the window, a box above that text: "Rewind is still working. You can close this window when it is done."

### After it
- **Restart follows** (`will_restart`): RESTARTING in the large band. Page text: "This PC restarts now." For Freeze add "When you see FROZEN, customers can use it." For Thaw add "When you see THAWED, install and update what you need. Then open Rewind and choose Freeze PC." Use these texts, not the message from `rewind.exe`.
- **No restart after 2 minutes:** "The PC has not restarted yet. Close all programs, then restart it from the Start menu." Button "Check again".
- **Done without a restart:** box with an INK bar on Home: "Done." and the message from `rewind.exe`. After Remove, the setup page.
- **"Freeze PC" refused because files are half moved:** not an error. Box with an INK bar on Home: "Restart this PC first", the message, and the button "Restart PC", which asks as usual.
- **Failed:** box with a red bar on Home: "“Freeze PC” did not work." (the button's words), the message, then **"This PC is still THAWED."** with the state just checked, then "Show details for support" and "Close this message". The band already shows the state; saying it here removes the doubt.

## 6. Checks before it is finished
- Text contrast is at least 4.5:1: white on blue 8.3, INK on amber 10.2, white on slate 7.5, white on red 6.7, `#445160` on `#E9EEF2` 6.9. Borders `#6F7D8A` on white 4.2.
- Everything works with Tab, Shift+Tab, Enter, Space and Esc, and the 3 px focus ring is always visible. On amber or in the band there is nothing to focus.
- Each control has a spoken name. The band is read as one sentence: "This PC is FROZEN. After restart: FROZEN."
- Mouse presses in the first half second after a page or state has changed do nothing. "Start setup" is where "Next" was, so a double-click could start it otherwise.
- The window opens in the middle of the screen without the taskbar. If it does not fit there, it is smaller, also below 780 x 420, so that the last row is always visible.
- At 880 x 580, 880 x 440 (1366 x 768 at 150 %) and 780 x 420, Home and Sign in need no scrolling for the first button, and the state word is never cut.
- Shrink a picture of FROZEN and THAWED to 110 px wide and turn it gray. They must still be easy to tell apart.

### Not yet tested on Windows
- Notices about a full disk: over a borderless and an exclusive full-screen program, the sound, and the memory of the tray program with a notice. In Wine they worked and did not take the keyboard.
- All pages for the original Windows, with the real `rewind.exe`: the steps, the refusals, removing Rewind with and without the password.
- "Forgot password?" on a PC with a start menu: the whole way with `rewind.exe menu`, from FROZEN and THAWED and as a normal account, and each refusal.
- The help for owners who only know their PIN: every step of it, for local and Microsoft accounts, on Windows 10 and 11.
- The text on the sign-in screen of the original Windows.
- `rewind.exe restart` from "Restart PC" in the original Windows, and the names in the boot menu.
- The pages for a full disk, damaged changes and a restart that may not be clean, with a real case.
