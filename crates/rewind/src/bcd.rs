//! Boot entries, through bcdedit.exe. Its words are translated in other languages, so only
//! GUIDs, `vhd=` values and names that Rewind chose itself are read from its output.

use anyhow::{Context, Result, bail};
use rewind_core::types::Session;
use serde::{Deserialize, Serialize};

pub const SESSION_A: &str = "Rewind session A";
pub const SESSION_B: &str = "Rewind session B";
/// Exists only while a layer is being changed. Starting a locked layer would break every disk built on it.
pub const CHANGES: &str = "Rewind changes";

/// The same entries on a PC with a menu, in words for the people who see it.
const SHOWN: [(&str, &str); 3] = [
    (SESSION_A, "Start for customers (A)"),
    (SESSION_B, "Start for customers (B)"),
    (CHANGES, "Keep changes (owner only)"),
];
pub const SHOWN_ORIGINAL: &str = "Original Windows (owner only)";
const MENU_SECONDS: u32 = 10;

fn shown(name: &str) -> &str {
    let entry = SHOWN.iter().find(|(own, _)| *own == name);
    entry.map_or(name, |(_, shown)| shown)
}

/// What setup changes to get a menu, as it was before.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Menu {
    pub list: Vec<String>,
    /// Such as the memory test, which anyone could start.
    pub tools: Vec<String>,
    /// Of the original Windows.
    pub name: Option<String>,
    /// Keys that open Safe Mode and more, as bcdedit shows them, in the language of Windows.
    pub keys: [Option<String>; 2],
}

const KEYS: [&str; 2] = ["advancedoptions", "optionsedit"];
const GLOBAL: &str = "{globalsettings}";
const MANAGER: &str = "{bootmgr}";

pub fn session_name(session: Session) -> &'static str {
    match session {
        Session::A => SESSION_A,
        Session::B => SESSION_B,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vhd {
    /// `C:` or `\Device\HarddiskVolume3`.
    pub volume: String,
    /// `\Rewind\disks\session-a.vhdx`
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub id: String,
    /// From `device` and `osdevice`.
    pub vhds: Vec<Vhd>,
    lines: Vec<String>,
}

impl Entry {
    fn is_named(&self, name: &str) -> bool {
        let names = [name, shown(name)];
        let ends = |line: &String| names.iter().any(|name| line.trim_end().ends_with(name));
        self.lines.iter().any(ends)
    }

    fn is_ours(&self) -> bool {
        [SESSION_A, SESSION_B, CHANGES]
            .iter()
            .any(|n| self.is_named(n))
            || self
                .vhds
                .iter()
                .any(|v| v.path.to_ascii_lowercase().starts_with(r"\rewind\"))
    }

    fn starts(&self, target: &Vhd) -> bool {
        self.vhds.len() >= 2
            && self.vhds.iter().all(|v| {
                let same_drive =
                    !v.volume.ends_with(':') || v.volume.eq_ignore_ascii_case(&target.volume);
                same_drive && v.path.eq_ignore_ascii_case(&target.path)
            })
    }
}

/// `C:\Rewind\x.vhdx` -> volume `C:`, path `\Rewind\x.vhdx`.
pub fn vhd_of(file: &str) -> Result<Vhd> {
    match file.split_at_checked(2) {
        Some((volume, path)) if volume.ends_with(':') && path.starts_with('\\') => Ok(Vhd {
            volume: volume.into(),
            path: path.into(),
        }),
        _ => bail!("Not a full path with a drive letter: {file}"),
    }
}

fn is_guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub fn first_guid(text: &str) -> Option<String> {
    text.match_indices('{').find_map(|(i, _)| {
        let inside = text[i + 1..].split('}').next()?;
        is_guid(inside).then(|| format!("{{{inside}}}"))
    })
}

fn vhd_in(line: &str) -> Option<Vhd> {
    let (_, rest) = line.split_once("vhd=[")?;
    let (volume, path) = rest.split_once(']')?;
    let path = path.split(',').next()?.trim();
    Some(Vhd {
        volume: volume.into(),
        path: path.into(),
    })
}

/// Reads the output of `bcdedit /enum ... /v`.
pub fn parse(text: &str) -> Vec<Entry> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines
        .split(|l| l.is_empty())
        .filter_map(|block| {
            Some(Entry {
                id: block.iter().find_map(|l| first_guid(l))?,
                vhds: block.iter().filter_map(|l| vhd_in(l)).collect(),
                lines: block.iter().map(|l| l.to_string()).collect(),
            })
        })
        .collect()
}

fn timeout_in(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|l| l.strip_prefix("timeout")?.trim().parse().ok())
}

/// The value called `name`. bcdedit does not translate these names.
fn value_in(text: &str, name: &str) -> Option<String> {
    let mut values = text.lines().filter_map(|l| l.strip_prefix(name));
    let value = values.find(|rest| rest.starts_with(char::is_whitespace))?;
    Some(value.trim().to_string())
}

/// A value with several ids, one per line. All lines after the first start with spaces.
fn list_in(text: &str, name: &str) -> Vec<String> {
    let mut lines = text.lines().skip_while(|line| {
        let rest = line.strip_prefix(name);
        !rest.is_some_and(|rest| rest.starts_with(char::is_whitespace))
    });
    let first = lines.next();
    let more = lines.take_while(|line| line.starts_with(char::is_whitespace));
    first
        .into_iter()
        .chain(more)
        .filter_map(first_guid)
        .collect()
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn all_same(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

/// Whether bcdedit changes the boot settings with these arguments.
pub fn is_change(args: &[&str]) -> bool {
    !matches!(args.first(), None | Some(&"/enum" | &"/export"))
}

/// The volume that holds the boot settings, such as `\Device\HarddiskVolume1`, from the output of
/// `bcdedit /enum {bootmgr} /v`.
pub fn boot_volume(text: &str) -> Option<&str> {
    let (_, volume) = text.lines().find_map(|l| l.split_once("partition="))?;
    Some(volume.trim())
}

/// `R` runs bcdedit with these arguments and returns what it printed.
pub struct Bcd<R> {
    run: R,
    /// The original Windows, on a PC with a menu.
    menu: Option<String>,
}

impl<R: Fn(&[&str]) -> Result<String>> Bcd<R> {
    pub fn new(run: R) -> Self {
        Self { run, menu: None }
    }

    pub fn with_menu(self, original: &str) -> Self {
        Self {
            menu: Some(original.into()),
            ..self
        }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        (self.run)(args)
    }

    fn entry(&self, id: &str) -> Result<Entry> {
        let text = self.run(&["/enum", id, "/v"])?;
        parse(&text)
            .into_iter()
            .next()
            .with_context(|| format!("No boot entry in the answer for {id}: {text}"))
    }

    fn loaders(&self) -> Result<Vec<Entry>> {
        Ok(parse(&self.run(&["/enum", "osloader", "/v"])?))
    }

    pub fn current(&self) -> Result<Entry> {
        self.entry("{current}")
    }

    pub fn default(&self) -> Result<Entry> {
        self.entry("{default}")
    }

    /// Whether the default starts this disk. Without a default, bcdedit fails.
    pub fn default_starts(&self, file: &str) -> Result<bool> {
        let target = vhd_of(file)?;
        Ok(self.default().is_ok_and(|entry| entry.starts(&target)))
    }

    pub fn timeout(&self) -> Result<Option<u32>> {
        Ok(timeout_in(&self.run(&["/enum", "{bootmgr}"])?))
    }

    pub fn set_timeout(&self, seconds: Option<u32>) -> Result<()> {
        match seconds {
            Some(s) => self.run(&["/timeout", &s.to_string()]).map(drop),
            None if self.timeout()?.is_some() => self
                .run(&["/deletevalue", "{bootmgr}", "timeout"])
                .map(drop),
            None => Ok(()),
        }
    }

    pub fn export(&self, file: &str) -> Result<()> {
        self.run(&["/export", file]).map(drop)
    }

    /// Makes sure the entry called `name` exists and starts `file`. Returns its id.
    pub fn ensure(&self, name: &str, file: &str) -> Result<String> {
        let target = vhd_of(file)?;
        if let Some(entry) = self.loaders()?.into_iter().find(|e| e.is_named(name)) {
            if !entry.starts(&target) {
                self.point(&entry.id, &target)?;
            }
            return Ok(entry.id);
        }
        let list = match self.menu {
            Some(_) => self.list("displayorder")?,
            None => vec![],
        };
        let name = if self.menu.is_some() {
            shown(name)
        } else {
            name
        };
        let answer = self.run(&["/copy", "{current}", "/d", name])?;
        let id = first_guid(&answer).with_context(|| format!("No boot entry id in: {answer}"))?;
        // Windows also puts it into the menu, where its disk may not be ready yet.
        if !list.is_empty() {
            self.show(&list)?;
        }
        if let Err(e) = self.point(&id, &target) {
            // Never leave an entry behind that still starts another disk.
            self.run(&["/delete", &id])
                .context("Could not remove the unfinished boot entry")?;
            return Err(e);
        }
        Ok(id)
    }

    fn point(&self, id: &str, target: &Vhd) -> Result<()> {
        let value = format!("vhd=[{}]{}", target.volume, target.path);
        for (name, value) in [
            ("device", value.as_str()),
            ("osdevice", &value),
            // The copy names the original Windows' recovery system, which would repair the wrong Windows.
            ("recoveryenabled", "No"),
            // Pulling the plug is normal here and must not stop the next start.
            ("bootstatuspolicy", "IgnoreAllFailures"),
        ] {
            self.run(&["/set", id, name, value])?;
        }
        if self.menu.is_some() {
            // The other menu needs a Windows that starts.
            self.run(&["/set", id, "bootmenupolicy", "Legacy"])?;
        }
        for name in ["recoverysequence", "safeboot"] {
            // Fails when there is nothing to remove.
            let _ = self.run(&["/deletevalue", id, name]);
        }
        if !self.entry(id)?.starts(target) {
            bail!(
                "The boot entry {id} does not start {} after changing it.",
                target.path
            );
        }
        Ok(())
    }

    /// On a PC with a menu, `id` also starts once without it. A start that fails uses that up, and
    /// the one after it shows the menu.
    ///
    /// The order matters for a power cut between two writes. Without a start chosen, the menu comes,
    /// and both entries it can start are safe. If `id` were chosen first, it could start once and
    /// take its full size, and the start after that would be the old default, without room for it.
    pub fn set_default(&self, id: &str) -> Result<()> {
        let Some(original) = &self.menu else {
            return self.change_default(id);
        };
        let mut list = vec![id.to_string()];
        if !same(id, original) {
            list.push(original.clone());
        }
        let once = self.list("bootsequence")?;
        let is_shown = all_same(&self.list("displayorder")?, &list);
        let is_default = self.default().is_ok_and(|entry| same(&entry.id, id));
        if is_shown && is_default && all_same(&once, &list[..1]) {
            return Ok(());
        }
        if !(is_shown && is_default) && !once.is_empty() {
            self.run(&["/deletevalue", MANAGER, "bootsequence"])?;
        }
        // Before the default: Windows marks the first line if the default is not in the list.
        if !is_shown {
            self.show(&list)?;
        }
        if !is_default {
            self.change_default(id)?;
        }
        self.start_once(id)
    }

    /// The next start shows the menu. After `set_default`, which chooses what it starts by itself.
    /// A power cut in between is a start with the menu, or one without it.
    pub fn show_menu_next(&self) -> Result<()> {
        if self.timeout()? != Some(MENU_SECONDS) {
            self.set_timeout(Some(MENU_SECONDS))?;
        }
        if !self.list("bootsequence")?.is_empty() {
            self.run(&["/deletevalue", MANAGER, "bootsequence"])?;
        }
        Ok(())
    }

    fn change_default(&self, id: &str) -> Result<()> {
        self.run(&["/default", id])?;
        let now = self.default()?.id;
        if !same(&now, id) {
            bail!("The boot default is {now}, not {id}, after changing it.");
        }
        Ok(())
    }

    fn show(&self, list: &[String]) -> Result<()> {
        let list = list.iter().map(String::as_str);
        let args: Vec<_> = ["/displayorder"].into_iter().chain(list).collect();
        self.run(&args).map(drop)
    }

    fn list(&self, name: &str) -> Result<Vec<String>> {
        Ok(list_in(&self.run(&["/enum", MANAGER, "/v"])?, name))
    }

    /// Whether something else than Rewind chose what starts next, such as a Windows update.
    pub fn next_is_taken(&self) -> Result<bool> {
        let next = self.list("bootsequence")?;
        let default = self.default()?.id;
        Ok(next.first().is_some_and(|id| !same(id, &default)))
    }

    pub fn read_menu(&self, original: &str) -> Result<Menu> {
        let global = self.run(&["/enum", GLOBAL, "/v"])?;
        Ok(Menu {
            list: self.list("displayorder")?,
            tools: self.list("toolsdisplayorder")?,
            name: value_in(&self.run(&["/enum", original, "/v"])?, "description"),
            keys: KEYS.map(|key| value_in(&global, key)),
        })
    }

    /// Everything about the menu that never changes. [`Self::set_default`] does the rest.
    pub fn prepare_menu(&self, original: &str) -> Result<()> {
        self.run(&["/set", original, "description", SHOWN_ORIGINAL])?;
        for key in KEYS {
            self.run(&["/set", GLOBAL, key, "false"])?;
        }
        if !self.list("toolsdisplayorder")?.is_empty() {
            self.run(&["/deletevalue", MANAGER, "toolsdisplayorder"])?;
        }
        self.set_timeout(Some(MENU_SECONDS))
    }

    /// Puts back what `prepare_menu` and `set_default` changed. Can be repeated.
    pub fn restore_menu(&self, menu: &Menu, original: &str) -> Result<()> {
        if menu.list.is_empty() || self.show(&menu.list).is_err() {
            // An entry can be gone since then.
            self.show(&[original.to_string()])?;
        }
        if !menu.tools.is_empty() {
            let tools = menu.tools.iter().map(String::as_str);
            let args: Vec<_> = ["/toolsdisplayorder"].into_iter().chain(tools).collect();
            self.run(&args)?;
        }
        if let Some(name) = &menu.name {
            self.run(&["/set", original, "description", name])?;
        }
        let global = self.run(&["/enum", GLOBAL, "/v"])?;
        for (key, before) in KEYS.iter().zip(&menu.keys) {
            let now = value_in(&global, key);
            if now == *before {
                continue;
            }
            // Setup turned it off, so another word than now means that it was on.
            match before {
                None => self.run(&["/deletevalue", GLOBAL, key])?,
                Some(_) => self.run(&["/set", GLOBAL, key, "true"])?,
            };
        }
        if !self.list("bootsequence")?.is_empty() {
            self.run(&["/deletevalue", MANAGER, "bootsequence"])?;
        }
        Ok(())
    }

    /// Starts this entry once, at the next restart. The default stays.
    pub fn start_once(&self, id: &str) -> Result<()> {
        self.run(&["/bootsequence", id]).map(drop)
    }

    /// Removes the entry that starts the changing layer in `file`, if it is there.
    pub fn remove_changes(&self, file: &str) -> Result<()> {
        let target = vhd_of(file)?;
        let default = self.default()?.id;
        for entry in self.loaders()? {
            if !entry.is_named(CHANGES) || !entry.starts(&target) {
                continue;
            }
            if entry.id == default {
                bail!(
                    "{} is still the boot default, so it was not removed.",
                    target.path
                );
            }
            self.run(&["/delete", &entry.id])?;
        }
        Ok(())
    }

    /// Removes the entry for a changing layer, unless the PC starts or started from it.
    pub fn remove_unused_changes(&self) -> Result<()> {
        // `{current}` must keep existing while Windows runs from it: commands ask for it.
        let keep = [self.default()?.id, self.current()?.id];
        for entry in self.loaders()? {
            if entry.is_named(CHANGES) && !keep.contains(&entry.id) {
                self.run(&["/delete", &entry.id])?;
            }
        }
        Ok(())
    }

    /// Setup adds its first entry at its very end.
    pub fn has_ours(&self) -> Result<bool> {
        Ok(self.loaders()?.iter().any(Entry::is_ours))
    }

    /// Makes `wanted` the default again, or `fallback` if it is gone, then removes all Rewind entries.
    pub fn restore(&self, wanted: &str, fallback: &str) -> Result<()> {
        if self.set_default(wanted).is_err() {
            self.set_default(fallback)
                .context("The original Windows could not be made the boot default")?;
        }
        for entry in self.loaders()? {
            if entry.is_ours() && entry.id != wanted && entry.id != fallback {
                self.run(&["/delete", &entry.id])?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_which_commands_must_reach_the_disk() {
        for args in [
            vec!["/enum", "{current}", "/v"],
            vec!["/export", "file"],
            vec![],
        ] {
            assert!(!is_change(&args), "{args:?}");
        }
        for args in [
            "/default",
            "/set",
            "/copy",
            "/delete",
            "/deletevalue",
            "/timeout",
            "/bootsequence",
        ] {
            assert!(is_change(&[args, "x"]), "{args}");
        }
    }

    #[test]
    fn finds_the_volume_of_the_boot_manager() {
        let text = "Windows-Start-Manager\r\n---------------------\r\n\
                    Bezeichner              {9dea862c-5cdd-4e70-acc1-f32b344d4795}\r\n\
                    device                  partition=\\Device\\HarddiskVolume1\r\n\
                    path                    \\EFI\\Microsoft\\Boot\\bootmgfw.efi\r\n";
        assert_eq!(boot_volume(text), Some(r"\Device\HarddiskVolume1"));
        assert_eq!(boot_volume("device   partition=S:"), Some("S:"));
        assert_eq!(boot_volume("device   unknown"), None);
    }
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    const ORIGINAL: &str = "{11111111-1111-1111-1111-111111111111}";
    const FILE_A: &str = r"C:\Rewind\disks\session-a.vhdx";

    const GERMAN: &str = "\r\n\
Windows-Startladeprogramm\r\n\
-------------------------\r\n\
Bezeichner              {b2721d73-1db4-4c62-bf78-c548a880142d}\r\n\
device                  vhd=[D:]\\Rewind\\disks\\session-a.vhdx,locate=custom:12000002\r\n\
path                    \\Windows\\system32\\winload.efi\r\n\
description             Rewind session A\r\n\
osdevice                vhd=[D:]\\Rewind\\disks\\session-a.vhdx,locate=custom:22000002\r\n\
resumeobject            {11111111-2222-3333-4444-555555555555}\r\n\
\r\n\
Windows-Startladeprogramm\r\n\
-------------------------\r\n\
Bezeichner              {22222222-2222-2222-2222-222222222222}\r\n\
device                  partition=\\Device\\HarddiskVolume3\r\n";

    #[test]
    fn parses_another_language() {
        let entries = parse(GERMAN);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "{b2721d73-1db4-4c62-bf78-c548a880142d}");
        let vhd = Vhd {
            volume: "D:".into(),
            path: r"\Rewind\disks\session-a.vhdx".into(),
        };
        assert_eq!(entries[0].vhds, [vhd.clone(), vhd.clone()]);
        assert!(entries[0].starts(&vhd) && entries[0].is_ours());
        assert!(entries[1].vhds.is_empty() && !entries[1].is_ours());
    }

    #[test]
    fn a_volume_without_a_letter() {
        let v =
            vhd_in(r"device   vhd=[\Device\HarddiskVolume3]\Rewind\disks\layer-1.vhdx").unwrap();
        assert_eq!(v.volume, r"\Device\HarddiskVolume3");
        assert_eq!(v.path, r"\Rewind\disks\layer-1.vhdx");
    }

    #[test]
    fn guids() {
        assert_eq!(first_guid("{current} {bootmgr}"), None);
        assert_eq!(
            first_guid(&format!("Der Eintrag {{x}} wurde nach {ORIGINAL} kopiert.")),
            Some(ORIGINAL.into())
        );
        assert_eq!(first_guid("{unfinished"), None);
    }

    #[test]
    fn timeouts() {
        assert_eq!(
            timeout_in("default  {x}\r\ntimeout                 30\r\n"),
            Some(30)
        );
        assert_eq!(timeout_in("default  {x}"), None);
    }

    #[test]
    fn paths_need_a_letter() {
        assert!(vhd_of(r"\\?\Volume{x}\Rewind").is_err());
        assert!(vhd_of("C:").is_err());
        assert_eq!(
            vhd_of(FILE_A).unwrap().path,
            r"\Rewind\disks\session-a.vhdx"
        );
    }

    /// A small stand-in for bcdedit.exe.
    struct Fake {
        entries: BTreeMap<String, BTreeMap<String, String>>,
        default: String,
        current: String,
        list: Vec<String>,
        once: Vec<String>,
        tools: Vec<String>,
        global: BTreeMap<String, bool>,
        timeout: u32,
        next: u32,
        fail_on: Option<&'static str>,
    }

    impl Fake {
        fn new() -> RefCell<Self> {
            let original = [
                ("description", "Windows 11"),
                ("device", "partition=C:"),
                ("osdevice", "partition=C:"),
            ];
            let original = original.map(|(k, v)| (k.to_string(), v.to_string())).into();
            RefCell::new(Fake {
                entries: [(ORIGINAL.to_string(), original)].into(),
                default: ORIGINAL.into(),
                current: ORIGINAL.into(),
                list: vec![ORIGINAL.into()],
                once: vec![],
                tools: vec![],
                global: BTreeMap::new(),
                timeout: 30,
                next: 0,
                fail_on: None,
            })
        }

        fn show(&self, id: &str) -> Result<String> {
            let entry = self.entries.get(id).context("no such entry")?;
            let values: String = entry
                .iter()
                .map(|(k, v)| format!("{k:<24}{v}\r\n"))
                .collect();
            Ok(format!(
                "\r\nTitle\r\n-----\r\nidentifier              {id}\r\n{values}"
            ))
        }

        fn run(&mut self, args: &[&str]) -> Result<String> {
            if self.fail_on.is_some_and(|f| args.contains(&f)) {
                bail!("bcdedit failed");
            }
            match args {
                ["/enum", "{bootmgr}", "/v"] => {
                    let list = |name: &str, ids: &[String]| match ids {
                        [] => String::new(),
                        ids => format!("{name:<24}{}\r\n", ids.join(&format!("\r\n{:24}", ""))),
                    };
                    Ok([
                        "\r\nManager\r\n-------\r\n".into(),
                        list("default", std::slice::from_ref(&self.default)),
                        list("displayorder", &self.list),
                        list("bootsequence", &self.once),
                        list("toolsdisplayorder", &self.tools),
                    ]
                    .concat())
                }
                ["/enum", "{globalsettings}", "/v"] => {
                    let value = |(key, on): (&String, &bool)| {
                        format!("{key:<24}{}\r\n", if *on { "Ja" } else { "Nein" })
                    };
                    Ok(self.global.iter().map(value).collect())
                }
                ["/set", "{globalsettings}", key, value] => {
                    self.global.insert(key.to_string(), *value == "true");
                    Ok(String::new())
                }
                ["/deletevalue", "{globalsettings}", key] => {
                    self.global.remove(*key).context("nothing to delete")?;
                    Ok(String::new())
                }
                ["/deletevalue", "{bootmgr}", name] => {
                    let list = match *name {
                        "bootsequence" => &mut self.once,
                        "toolsdisplayorder" => &mut self.tools,
                        _ => bail!("nothing to delete"),
                    };
                    list.clear();
                    Ok(String::new())
                }
                ["/enum", "{bootmgr}"] => {
                    Ok(format!("timeout                 {}\r\n", self.timeout))
                }
                ["/timeout", seconds] => {
                    self.timeout = seconds.parse()?;
                    Ok(String::new())
                }
                [
                    name @ ("/displayorder" | "/bootsequence" | "/toolsdisplayorder"),
                    ids @ ..,
                ] => {
                    let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
                    if *name != "/toolsdisplayorder"
                        && !ids.iter().all(|id| self.entries.contains_key(id))
                    {
                        bail!("no such entry");
                    }
                    match *name {
                        "/displayorder" => self.list = ids,
                        "/bootsequence" => self.once = ids,
                        _ => self.tools = ids,
                    }
                    Ok(String::new())
                }
                ["/enum", "osloader", "/v"] => {
                    self.entries.keys().map(|id| self.show(id)).collect()
                }
                ["/enum", "{current}", "/v"] => self.show(&self.current),
                ["/enum", "{default}", "/v"] => self.show(&self.default),
                ["/enum", id, "/v"] => self.show(id),
                ["/copy", "{current}", "/d", name] => {
                    self.next += 1;
                    let id = format!("{{00000000-0000-0000-0000-{:012}}}", self.next);
                    let mut entry = self.entries[ORIGINAL].clone();
                    entry.insert("description".into(), name.to_string());
                    self.entries.insert(id.clone(), entry);
                    self.list.push(id.clone());
                    Ok(format!("The entry was successfully copied to {id}.\r\n"))
                }
                ["/set", id, name, value] => {
                    self.entries
                        .get_mut(*id)
                        .context("no such entry")?
                        .insert(name.to_string(), value.to_string());
                    Ok(String::new())
                }
                ["/deletevalue", ..] => bail!("nothing to delete"),
                ["/default", id] if self.entries.contains_key(*id) => {
                    self.default = id.to_string();
                    Ok(String::new())
                }
                ["/delete", id] => self
                    .entries
                    .remove(*id)
                    .map(|_| String::new())
                    .context("no such entry"),
                _ => bail!("unexpected: {args:?}"),
            }
        }
    }

    #[test]
    fn ensure_creates_once_and_repoints() {
        let fake = Fake::new();
        let bcd = Bcd::new(|args: &[&str]| fake.borrow_mut().run(args));
        let id = bcd.ensure(SESSION_A, FILE_A).unwrap();
        assert_eq!(bcd.ensure(SESSION_A, FILE_A).unwrap(), id);
        assert_eq!(
            bcd.ensure(SESSION_A, r"D:\Rewind\disks\session-a.vhdx")
                .unwrap(),
            id
        );
        assert_eq!(fake.borrow().entries.len(), 2);
        assert_eq!(
            fake.borrow().entries[&id]["osdevice"],
            r"vhd=[D:]\Rewind\disks\session-a.vhdx"
        );
        assert_eq!(fake.borrow().default, ORIGINAL);
    }

    #[test]
    fn a_failed_entry_is_removed() {
        for step in ["/set", "osdevice", "recoveryenabled"] {
            let fake = Fake::new();
            fake.borrow_mut().fail_on = Some(step);
            let bcd = Bcd::new(|args: &[&str]| fake.borrow_mut().run(args));
            assert!(bcd.ensure(SESSION_A, FILE_A).is_err());
            assert_eq!(fake.borrow().entries.len(), 1, "{step}");
        }
    }

    #[test]
    fn the_changes_entry_is_kept_while_it_is_the_default() {
        let fake = Fake::new();
        let bcd = Bcd::new(|args: &[&str]| fake.borrow_mut().run(args));
        let file = r"C:\Rewind\disks\layer-1.vhdx";
        let id = bcd.ensure(CHANGES, file).unwrap();
        bcd.set_default(&id).unwrap();
        assert!(bcd.remove_changes(file).is_err());
        bcd.set_default(ORIGINAL).unwrap();
        bcd.remove_changes(r"C:\Rewind\disks\layer-2.vhdx").unwrap();
        assert_eq!(fake.borrow().entries.len(), 2);
        bcd.remove_changes(file).unwrap();
        assert_eq!(fake.borrow().entries.len(), 1);
    }

    #[test]
    fn an_unused_changes_entry_is_removed() {
        let fake = Fake::new();
        let bcd = Bcd::new(|args: &[&str]| fake.borrow_mut().run(args));
        let id = bcd
            .ensure(CHANGES, r"C:\Rewind\disks\layer-1.vhdx")
            .unwrap();
        bcd.set_default(&id).unwrap();
        bcd.remove_unused_changes().unwrap();
        fake.borrow_mut().current = id.clone();
        bcd.set_default(ORIGINAL).unwrap();
        bcd.remove_unused_changes().unwrap();
        assert!(fake.borrow().entries.contains_key(&id));
        fake.borrow_mut().current = ORIGINAL.into();
        bcd.remove_unused_changes().unwrap();
        assert_eq!(fake.borrow().entries.len(), 1);
    }

    #[test]
    fn restore_leaves_only_the_original() {
        let fake = Fake::new();
        let bcd = Bcd::new(|args: &[&str]| fake.borrow_mut().run(args));
        assert!(!bcd.has_ours().unwrap());
        let id = bcd.ensure(SESSION_A, FILE_A).unwrap();
        assert!(bcd.has_ours().unwrap());
        // An entry from a setup that lost power before it was pointed at its disk.
        bcd.run(&["/copy", "{current}", "/d", SESSION_B]).unwrap();
        bcd.set_default(&id).unwrap();
        bcd.restore("{99999999-9999-9999-9999-999999999999}", ORIGINAL)
            .unwrap();
        assert_eq!(fake.borrow().default, ORIGINAL);
        assert_eq!(fake.borrow().entries.keys().collect::<Vec<_>>(), [ORIGINAL]);
    }

    #[test]
    fn a_menu_and_back() {
        let fake = Fake::new();
        let tool = "{b2721d73-1db4-4c62-bf78-c548a880142d}";
        {
            let mut fake = fake.borrow_mut();
            fake.tools = vec![tool.into()];
            fake.global.insert("optionsedit".into(), true);
        }
        let run = |args: &[&str]| fake.borrow_mut().run(args);
        let name = |id: &str| fake.borrow().entries[id].get("description").cloned();
        let before = (name(ORIGINAL), fake.borrow().global.clone());
        let saved = Bcd::new(run).read_menu(ORIGINAL).unwrap();
        assert_eq!(saved.list, [ORIGINAL]);
        assert_eq!(saved.keys, [None, Some("Ja".into())]);

        let bcd = Bcd::new(run).with_menu(ORIGINAL);
        bcd.prepare_menu(ORIGINAL).unwrap();
        assert!(fake.borrow().tools.is_empty());
        let a = bcd.ensure(SESSION_A, FILE_A).unwrap();
        assert_eq!(name(&a).unwrap(), "Start for customers (A)");
        // Not before its disk is ready.
        assert_eq!(fake.borrow().list, [ORIGINAL]);
        assert_eq!(bcd.ensure(SESSION_A, FILE_A).unwrap(), a);
        bcd.set_default(&a).unwrap();
        assert!(bcd.has_ours().unwrap() && !bcd.next_is_taken().unwrap());
        {
            let fake = fake.borrow();
            assert_eq!(fake.list, [a.clone(), ORIGINAL.into()]);
            assert_eq!((&fake.once[0], &fake.default), (&a, &a));
        }
        bcd.start_once(ORIGINAL).unwrap();
        assert!(bcd.next_is_taken().unwrap());
        bcd.set_default(ORIGINAL).unwrap();
        assert_eq!(fake.borrow().list, [ORIGINAL]);
        bcd.set_default(&a).unwrap();

        // The second time after a power cut.
        for _ in 0..2 {
            bcd.restore(ORIGINAL, ORIGINAL).unwrap();
            bcd.restore_menu(&saved, ORIGINAL).unwrap();
        }
        let after = (name(ORIGINAL), fake.borrow().global.clone());
        assert_eq!(after, before);
        let fake = fake.borrow();
        assert_eq!(
            (&fake.list[..], &fake.tools[..]),
            (&[ORIGINAL.into()][..], &[tool.into()][..])
        );
        assert!(fake.once.is_empty() && fake.entries.len() == 1);
    }

    /// Cuts the power after any write.
    #[test]
    fn the_menu_still_starts_the_windows_for_customers() {
        // Somebody changed the time, so there are two writes.
        for cut in 0..=2 {
            let fake = Fake::new();
            let left = std::cell::Cell::new(100);
            let run = |args: &[&str]| {
                if is_change(args) {
                    if left.get() == 0 {
                        bail!("cut");
                    }
                    left.set(left.get() - 1);
                }
                fake.borrow_mut().run(args)
            };
            let bcd = Bcd::new(run).with_menu(ORIGINAL);
            let a = bcd.ensure(SESSION_A, FILE_A).unwrap();
            bcd.set_default(&a).unwrap();
            assert_eq!(fake.borrow().once, std::slice::from_ref(&a));
            left.set(cut);
            assert_eq!(bcd.show_menu_next().is_ok(), cut == 2);
            assert_eq!(fake.borrow().default, a);
            assert_eq!(fake.borrow().list, [a.clone(), ORIGINAL.into()]);
            assert_eq!(fake.borrow().once.is_empty(), cut == 2);
            left.set(100);
            bcd.show_menu_next().unwrap();
            assert!(!bcd.next_is_taken().unwrap(), "it can be asked for twice");
            // The next good start hides the menu again.
            bcd.set_default(&a).unwrap();
            assert_eq!(fake.borrow().once, [a]);
            assert_eq!(fake.borrow().timeout, MENU_SECONDS);
        }
    }

    #[test]
    fn notices_and_repairs_another_default() {
        const FILE_B: &str = r"C:\Rewind\disks\session-b.vhdx";
        for has_menu in [false, true] {
            let fake = Fake::new();
            let bcd = Bcd::new(|args: &[&str]| fake.borrow_mut().run(args));
            let bcd = if has_menu {
                bcd.with_menu(ORIGINAL)
            } else {
                bcd
            };
            let b = bcd.ensure(SESSION_B, FILE_B).unwrap();
            let damage: [&dyn Fn(); 3] = [
                &|| fake.borrow_mut().default = ORIGINAL.into(),
                &|| fake.borrow_mut().default = "{gone}".into(),
                &|| {
                    let device = ("device".to_string(), "partition=C:".to_string());
                    let mut fake = fake.borrow_mut();
                    fake.entries.get_mut(&b).unwrap().extend([device]);
                },
            ];
            for break_it in damage {
                break_it();
                assert!(!bcd.default_starts(FILE_B).unwrap());
                let id = bcd.ensure(SESSION_B, FILE_B).unwrap();
                bcd.set_default(&id).unwrap();
                assert!(bcd.default_starts(FILE_B).unwrap());
                assert!(!bcd.default_starts(FILE_A).unwrap());
            }
        }
    }

    #[test]
    fn the_default_changes_in_a_safe_order() {
        for cut in 0..=4 {
            let fake = Fake::new();
            let left = std::cell::Cell::new(100);
            let run = |args: &[&str]| {
                if is_change(args) {
                    if left.get() == 0 {
                        bail!("cut");
                    }
                    left.set(left.get() - 1);
                }
                fake.borrow_mut().run(args)
            };
            let bcd = Bcd::new(run).with_menu(ORIGINAL);
            let a = bcd.ensure(SESSION_A, FILE_A).unwrap();
            let b = bcd
                .ensure(SESSION_B, r"C:\Rewind\disks\session-b.vhdx")
                .unwrap();
            bcd.set_default(&a).unwrap();
            left.set(cut);
            assert_eq!(bcd.set_default(&b).is_ok(), cut == 4);
            let fake = fake.borrow();
            let marked = match fake.list.contains(&fake.default) {
                true => &fake.default,
                false => &fake.list[0],
            };
            let next = (fake.once.first(), &fake.default, marked);
            let wanted = match cut {
                0 => (Some(&a), &a, &a),
                1 => (None, &a, &a),
                2 => (None, &a, &b),
                3 => (None, &b, &b),
                _ => (Some(&b), &b, &b),
            };
            assert_eq!(next, wanted, "{cut}");
        }
    }

    #[test]
    fn only_what_is_different_is_written() {
        let fake = Fake::new();
        let changes = RefCell::new(vec![]);
        let run = |args: &[&str]| {
            if is_change(args) {
                changes.borrow_mut().push(args[0].to_string());
            }
            fake.borrow_mut().run(args)
        };
        let bcd = Bcd::new(run).with_menu(ORIGINAL);
        let a = bcd.ensure(SESSION_A, FILE_A).unwrap();
        bcd.set_default(&a).unwrap();
        changes.borrow_mut().clear();
        bcd.set_default(&a).unwrap();
        assert!(changes.borrow().is_empty());
        // Windows used it up at its start.
        fake.borrow_mut().once.clear();
        bcd.set_default(&a).unwrap();
        assert_eq!(*changes.borrow(), ["/bootsequence"]);
    }

    #[test]
    fn lists_and_values_in_another_language() {
        let text = format!(
            "Windows-Start-Manager\r\n---------------------\r\n\
             Bezeichner              {{9dea862c-5cdd-4e70-acc1-f32b344d4795}}\r\n\
             displayorder            {ORIGINAL}\r\n{:24}{ORIGINAL}\r\n\
             toolsdisplayorder       {ORIGINAL}\r\n\
             timeout                 30\r\n",
            ""
        );
        assert_eq!(list_in(&text, "displayorder").len(), 2);
        assert_eq!(list_in(&text, "toolsdisplayorder").len(), 1);
        assert!(list_in(&text, "bootsequence").is_empty());
        assert_eq!(value_in(&text, "timeout"), Some("30".into()));
        assert_eq!(value_in("optionsedits  Ja", "optionsedit"), None);
    }
}
