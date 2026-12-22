//! Notes on disk: one small JSON file each, so a damaged file can only ever cost one note.

use crate::note::{Content, Note};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Store {
    dir: PathBuf,
}

/// All notes, newest change first, plus how many files could not be read.
pub struct Loaded {
    pub notes: Vec<Note>,
    pub unreadable: usize,
}

/// The app used to have another name. This stays, so that older backups can still be restored.
const FORMAT: &str = "plain-notes-backup";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Backup {
    format: String,
    version: u32,
    notes: Vec<Note>,
}

pub struct Restored {
    pub added: usize,
    pub skipped: usize,
}

impl Store {
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path(&self, id: i64) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// An id no note uses yet.
    pub fn free_id(&self) -> i64 {
        let mut id = now();
        while self.path(id).exists() {
            id += 1;
        }
        id
    }

    /// `None` if there is no such note.
    pub fn load(&self, id: i64) -> io::Result<Option<Note>> {
        match fs::read(self.path(id)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn load_all(&self) -> io::Result<Loaded> {
        let mut notes = Vec::new();
        let mut unreadable = 0;
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let id = path.file_stem().and_then(|s| s.to_str()?.parse().ok());
            match id.map(|id| self.load(id)) {
                Some(Ok(Some(note))) => notes.push(note),
                _ => unreadable += 1,
            }
        }
        notes.sort_by_key(|n| std::cmp::Reverse((n.modified, n.id)));
        Ok(Loaded { notes, unreadable })
    }

    /// Saves only if something changed, so just looking at a note does not move it to the top.
    pub fn save(&self, id: i64, content: Content) -> io::Result<()> {
        match self.load(id)? {
            Some(old) if old.content == content => return Ok(()),
            None if content.is_empty() => return Ok(()),
            _ => {}
        }
        self.write(&Note { id, modified: now(), content })
    }

    pub fn delete(&self, id: i64) -> io::Result<()> {
        match fs::remove_file(self.path(id)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Writes a second file and then renames it over the first. A rename either happens or does
    /// not, so a crash or a dead battery leaves the old note or the new one, never half of one.
    fn write(&self, note: &Note) -> io::Result<()> {
        let temporary = self.dir.join(format!("{}.tmp", note.id));
        let bytes = serde_json::to_vec(note)?;
        let written = File::create(&temporary)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .and_then(|()| fs::rename(&temporary, self.path(note.id)));
        if written.is_err() {
            // Most likely the storage is full, and half a file would only make that worse.
            _ = fs::remove_file(&temporary);
        }
        written
    }

    pub fn backup(notes: Vec<Note>) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec_pretty(&Backup { format: FORMAT.into(), version: VERSION, notes })?)
    }

    /// Adds the notes in a backup that are not already here. It never changes or deletes a note:
    /// where the backup has a different version of one, both are kept.
    pub fn restore(&self, bytes: &[u8]) -> Result<Restored, String> {
        let backup: Backup = serde_json::from_slice(bytes)
            .ok()
            .filter(|b: &Backup| b.format == FORMAT)
            .ok_or("That file is not a notes backup.")?;
        if backup.version > VERSION {
            return Err("That backup is from a newer version of this app.".into());
        }
        let existing: HashSet<Content> =
            self.load_all().map_err(|e| e.to_string())?.notes.into_iter().map(|n| n.content).collect();
        let mut result = Restored { added: 0, skipped: 0 };
        for mut note in backup.notes {
            if existing.contains(&note.content) {
                result.skipped += 1;
                continue;
            }
            if self.path(note.id).exists() {
                note.id = self.free_id();
            }
            self.write(&note).map_err(|e| format!("Stopped after {} notes: {e}", result.added))?;
            result.added += 1;
        }
        Ok(result)
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Body;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A store in its own temporary directory, removed at the end of the test.
    struct Temp(Store);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("notes-test-{}-{n}", std::process::id()));
            Self(Store::open(dir).unwrap())
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.dir);
        }
    }

    fn text(s: &str) -> Content {
        Content { title: String::new(), body: Body::Text(s.into()) }
    }

    fn bodies(store: &Store) -> Vec<Content> {
        let notes = store.load_all().unwrap().notes;
        notes.into_iter().map(|n| n.content).collect()
    }

    #[test]
    fn save_load_delete() {
        let t = Temp::new();
        t.0.save(1, text("héllo 🎉")).unwrap();
        assert_eq!(t.0.load(1).unwrap().unwrap().content, text("héllo 🎉"));
        t.0.delete(1).unwrap();
        t.0.delete(1).unwrap();
        assert!(t.0.load(1).unwrap().is_none());
    }

    #[test]
    fn unchanged_notes_keep_their_date_and_empty_ones_are_not_created() {
        let t = Temp::new();
        let old = Note { id: 1, modified: 5, content: text("a") };
        t.0.write(&old).unwrap();
        t.0.save(1, text("a")).unwrap();
        assert_eq!(t.0.load(1).unwrap().unwrap(), old);
        t.0.save(1, text("b")).unwrap();
        assert!(t.0.load(1).unwrap().unwrap().modified > 5);
        t.0.save(2, text(" ")).unwrap();
        assert!(t.0.load(2).unwrap().is_none());
    }

    #[test]
    fn a_damaged_file_is_counted_and_left_alone() {
        let t = Temp::new();
        t.0.save(1, text("fine")).unwrap();
        fs::write(t.0.path(2), "{ nope").unwrap();
        let loaded = t.0.load_all().unwrap();
        assert_eq!((loaded.notes.len(), loaded.unreadable), (1, 1));
        assert!(t.0.save(2, text("x")).is_err());
        assert_eq!(fs::read(t.0.path(2)).unwrap(), b"{ nope");
    }

    #[test]
    fn backup_round_trip() {
        let (a, b) = (Temp::new(), Temp::new());
        a.0.save(1, text("one")).unwrap();
        a.0.save(2, text("two")).unwrap();
        a.0.save(3, Content { title: "l".into(), body: text("x\n[x] y").body.toggled() }).unwrap();
        let notes = a.0.load_all().unwrap().notes;
        let bytes = Store::backup(notes.clone()).unwrap();

        assert_eq!(b.0.restore(&bytes).unwrap().added, 3);
        assert_eq!(b.0.load_all().unwrap().notes, notes);
        let again = b.0.restore(&bytes).unwrap();
        assert_eq!((again.added, again.skipped), (0, 3));
    }

    #[test]
    fn restore_never_overwrites() {
        let t = Temp::new();
        t.0.save(1, text("old")).unwrap();
        let bytes = Store::backup(t.0.load_all().unwrap().notes).unwrap();
        t.0.save(1, text("new")).unwrap();
        assert_eq!(t.0.restore(&bytes).unwrap().added, 1);
        assert_eq!(t.0.load(1).unwrap().unwrap().content, text("new"));
        assert!(bodies(&t.0).contains(&text("old")));
    }

    #[test]
    fn restore_rejects_other_files() {
        let t = Temp::new();
        assert!(t.0.restore(b"hello").is_err());
        assert!(t.0.restore(br#"{"format":"x","version":1,"notes":[]}"#).is_err());
        let newer = format!(r#"{{"format":"{FORMAT}","version":2,"notes":[]}}"#);
        assert!(t.0.restore(newer.as_bytes()).is_err());
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let t = Temp::new();
        // A folder with the note's name makes the final rename fail.
        fs::create_dir_all(t.0.path(1).join("in the way")).unwrap();
        let note = Note { id: 1, modified: 0, content: Content::empty(false) };
        assert!(t.0.write(&note).is_err());
        assert_eq!(fs::read_dir(&t.0.dir).unwrap().count(), 1);
    }
}
