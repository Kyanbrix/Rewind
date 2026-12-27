//! How big the page file gets. It lies on the real disk, because Windows cannot keep it inside a
//! disk it starts from, and is the same file that the original Windows uses. No Windows calls.

use crate::checks::GB;

const MB: u64 = 1 << 20;

/// In bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub min: u64,
    pub max: u64,
}

/// `C:\pagefile.sys 1024 4096` in the settings of Windows. Without sizes, or with 0, Windows
/// chooses them. The drive `?` is any drive.
struct Setting {
    drive: char,
    range: Option<Range>,
}

fn read(line: &str) -> Option<Setting> {
    let line = line.trim().trim_start_matches(r"\??\");
    let mut start = line.chars();
    let drive = start.next()?.to_ascii_uppercase();
    if start.next() != Some(':') {
        return None;
    }
    let mut last = line.rsplit(' ').map(str::parse::<u64>);
    let range = match (last.next(), last.next()) {
        (Some(Ok(max)), Some(Ok(min))) if max > 0 => Some(Range {
            min: min * MB,
            max: max * MB,
        }),
        _ => None,
    };
    Some(Setting { drive, range })
}

/// Together with the memory about 24 GB. Windows itself would take up to three times the memory.
fn sensible(memory: u64) -> Range {
    let memory = memory.div_ceil(GB);
    Range {
        min: 2 * GB,
        max: 24u64.saturating_sub(memory).max(8) * GB,
    }
}

/// For the copied Windows. `settings` are those of the original Windows on `drive`, where the owner
/// can have asked for more.
pub fn for_copy(settings: &[String], drive: char, memory: u64) -> Range {
    let own = settings.iter().filter_map(|line| read(line));
    let own = own.filter(|s| s.drive == drive).filter_map(|s| s.range);
    let sensible = sensible(memory);
    own.filter(|range| range.max > sensible.max)
        .max_by_key(|range| range.max)
        .unwrap_or(sensible)
}

/// `real` is a drive such as `Y:`.
pub fn setting(real: &str, range: Range) -> String {
    format!(r"{real}\pagefile.sys {} {}", range.min / MB, range.max / MB)
}

/// The most that the page files of the running Windows take on a disk of `size` bytes.
pub fn limit(
    settings: &[String],
    is_on_disk: impl Fn(char) -> bool,
    memory: u64,
    size: u64,
) -> u64 {
    // https://learn.microsoft.com/troubleshoot/windows-client/performance/introduction-to-the-page-file
    let chosen_by_windows = (3 * memory).max(4 * GB).min(size / 8);
    let settings = settings.iter().filter_map(|line| read(line));
    settings
        .filter(|s| s.drive == '?' || is_on_disk(s.drive))
        .map(|s| s.range.map_or(chosen_by_windows, |range| range.max))
        .sum()
}

/// The drive that must have its letter at the start of Windows.
pub fn letter(settings: &[String]) -> Option<char> {
    let mut drives = settings.iter().filter_map(|line| read(line));
    drives
        .find(|s| !['?', 'C'].contains(&s.drive))
        .map(|s| s.drive)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    #[test]
    fn grows_to_24_gb_with_the_memory() {
        let most = |memory: u64| for_copy(&[], 'C', memory).max / GB;
        // A bit less than 8 GB, because the graphics chip takes some.
        assert_eq!(most(8 * GB - 600 * MB), 16);
        assert_eq!([4, 16, 32].map(|m| most(m * GB)), [20, 8, 8]);
        let text = setting("Y:", for_copy(&[], 'C', 8 * GB));
        assert_eq!(text, r"Y:\pagefile.sys 2048 16384");
    }

    #[test]
    fn a_larger_setting_of_the_owner_is_kept() {
        let of = |line| for_copy(&lines(&[line]), 'C', 8 * GB);
        let own = Range {
            min: 4 * GB,
            max: 32 * GB,
        };
        assert_eq!(of(r"c:\pagefile.sys 4096 32768"), own);
        let ours = sensible(8 * GB);
        assert_eq!(of(r"C:\pagefile.sys 1024 4096"), ours);
        assert_eq!(of(r"C:\pagefile.sys 0 0"), ours);
        assert_eq!(of(r"?:\pagefile.sys"), ours);
        // That drive can be frozen later.
        assert_eq!(of(r"D:\pagefile.sys 4096 32768"), ours);
    }

    #[test]
    fn counts_what_is_on_the_real_disk() {
        let of = |all: &[&str], memory| {
            limit(&lines(all), |drive| drive == 'Y', memory * GB, 240 * GB) / GB
        };
        assert_eq!(of(&[r"Y:\pagefile.sys 2048 16384"], 8), 16);
        assert_eq!(of(&[r"D:\pagefile.sys 2048 16384"], 8), 0);
        assert_eq!(of(&[], 8), 0);
        for by_windows in [r"?:\pagefile.sys", r"Y:\pagefile.sys 0 0"] {
            assert_eq!(of(&[by_windows], 5), 15);
            assert_eq!(of(&[by_windows], 16), 30);
        }
    }

    #[test]
    fn knows_the_letter_it_needs() {
        assert_eq!(letter(&lines(&[r"y:\pagefile.sys 1 2"])), Some('Y'));
        assert_eq!(letter(&lines(&[r"?:\pagefile.sys"])), None);
        assert_eq!(letter(&lines(&["", "nonsense"])), None);
    }
}
