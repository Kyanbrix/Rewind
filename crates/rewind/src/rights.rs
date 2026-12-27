//! Compares the rights of files as text, in the language of Windows for it (SDDL). No Windows calls.

use anyhow::{Result, ensure};

/// The same text for the same rights.
pub fn plain(rights: &str) -> String {
    let (rest, labels) = match rights.rfind("S:") {
        // An empty list of labels means the same as none.
        Some(at) if has_label(&rights[at..]) => rights.split_at(at),
        Some(at) => (&rights[..at], ""),
        None => (rights, ""),
    };
    // These flags only tell how the rights came about.
    let plain = |text: &str, list| {
        text.replace(&format!("{list}:PAI"), &format!("{list}:P"))
            .replace(&format!("{list}:AI"), &format!("{list}:"))
    };
    plain(rest, "D") + &plain(labels, "S")
}

/// The list of labels can start with flags, such as `S:P(ML;OINPIO;NW;;;HI)` at the root of C:.
pub fn has_label(rights: &str) -> bool {
    rights.contains("(ML;")
}

/// `name` is what got the rights.
pub fn check(name: &str, now: &str, wanted: &str) -> Result<()> {
    ensure!(
        plain(now) == plain(wanted),
        "{name} has the rights {now} and not {wanted}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: &str = "O:BAG:SYD:(A;OICI;FA;;;SY)";

    fn is_same(now: &str, wanted: &str) -> bool {
        check("a", now, wanted).is_ok()
    }

    #[test]
    fn an_empty_label_list_is_the_same_as_none() {
        for list in ["S:NO_ACCESS_CONTROL", "S:", "S:P", "S:PAI", "S:AI"] {
            let empty = format!("{NONE}{list}");
            assert!(is_same(&empty, NONE) && is_same(NONE, &empty), "{list}");
            assert!(!has_label(&empty) && !has_label(NONE));
        }
    }

    /// As Windows 10 has them.
    #[test]
    fn knows_the_label_of_drive_c() {
        const C: &str = "O:S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464\
            G:S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464\
            D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)\
            S:P(ML;OINPIO;NW;;;HI)";
        assert!(has_label(C));
        assert!(is_same(C, &C.replace("D:PAI", "D:P")));
        assert!(is_same(&C.replace("S:P(", "S:PAI("), C));
        let without = &C[..C.rfind("S:").unwrap()];
        assert!(!has_label(without) && !is_same(without, C));
        assert!(!is_same(&C.replace(";HI)", ";ME)"), C));
    }

    #[test]
    fn a_real_difference_is_found() {
        let low = format!("{NONE}S:(ML;;NW;;;LW)");
        assert!(has_label(&low));
        let empty = format!("{NONE}S:NO_ACCESS_CONTROL");
        for other in [
            &low,
            "O:BAG:SYD:(A;OICI;FA;;;SY)(A;;FR;;;BU)",
            "O:BUG:SYD:(A;OICI;FA;;;SY)",
            "O:BAG:SYD:NO_ACCESS_CONTROL",
            "O:BAG:SYD:",
        ] {
            for ours in [NONE, &empty] {
                assert!(!is_same(ours, other) && !is_same(other, ours), "{other}");
            }
        }
    }
}
