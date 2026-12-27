//! Notices when something else changed a file that Rewind made. The note is next to the file. It
//! finds accidents and simple malware, not an administrator who changes the note too.

use blake2::{Blake2b512, Digest};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

pub fn note_of(file: &Path) -> PathBuf {
    file.with_extension("sum")
}

pub fn digest(file: &Path) -> io::Result<String> {
    let mut file = File::open(file)?;
    let (mut hash, mut buffer) = (Blake2b512::new(), vec![0; 256 << 10]);
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(size) => hash.update(&buffer[..size]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `file` is what `original` was when Rewind made it. False if anything is missing.
pub fn is_like(file: &Path, original: &Path) -> bool {
    let Ok(noted) = fs::read_to_string(note_of(original)) else {
        return false;
    };
    digest(file).is_ok_and(|now| now == noted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_every_change() {
        let folder = std::env::temp_dir().join(format!("rewind-seal-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (template, session) = (
            folder.join("template-0.vhdx"),
            folder.join("session-a.vhdx"),
        );
        let content = vec![7; 600 << 10];
        fs::write(&template, &content).unwrap();
        assert!(!is_like(&template, &template), "there is no note yet");
        let note = note_of(&template);
        assert_eq!(note.file_name().unwrap(), "template-0.sum");
        fs::write(&note, digest(&template).unwrap()).unwrap();
        fs::copy(&template, &session).unwrap();
        assert!(is_like(&template, &template) && is_like(&session, &template));

        let mut changed = content.clone();
        changed[500 << 10] = 8;
        for other in [&changed[..], &content[1..], &[]] {
            fs::write(&session, other).unwrap();
            assert!(!is_like(&session, &template));
        }
        fs::remove_file(&session).unwrap();
        assert!(!is_like(&session, &template));
        fs::write(&note, "").unwrap();
        assert!(!is_like(&template, &template), "a note that is cut off");
        fs::remove_dir_all(&folder).unwrap();
    }
}
