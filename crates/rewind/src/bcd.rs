//! Boot entries, through bcdedit.exe. Its words are translated in other languages, so only
//! GUIDs, `vhd=` values and names that Rewind chose itself are read from its output.

use anyhow::{Context, Result, bail};
use rewind_core::types::Session;

pub const SESSION_A: &str = "Rewind session A";
pub const SESSION_B: &str = "Rewind session B";
/// Exists only while a layer is being changed. Starting a locked layer would break every disk built on it.
pub const CHANGES: &str = "Rewind changes";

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
        self.lines.iter().any(|l| l.trim_end().ends_with(name))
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
}

impl<R: Fn(&[&str]) -> Result<String>> Bcd<R> {
    pub fn new(run: R) -> Self {
        Self { run }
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
        let answer = self.run(&["/copy", "{current}", "/d", name])?;
        let id = first_guid(&answer).with_context(|| format!("No boot entry id in: {answer}"))?;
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

    pub fn set_default(&self, id: &str) -> Result<()> {
        self.run(&["/default", id])?;
        let now = self.default()?.id;
        if !now.eq_ignore_ascii_case(id) {
            bail!("The boot default is {now}, not {id}, after changing it.");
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
        let id = bcd.ensure(SESSION_A, FILE_A).unwrap();
        // An entry from a setup that lost power before it was pointed at its disk.
        bcd.run(&["/copy", "{current}", "/d", SESSION_B]).unwrap();
        bcd.set_default(&id).unwrap();
        bcd.restore("{99999999-9999-9999-9999-999999999999}", ORIGINAL)
            .unwrap();
        assert_eq!(fake.borrow().default, ORIGINAL);
        assert_eq!(fake.borrow().entries.keys().collect::<Vec<_>>(), [ORIGINAL]);
    }
}
