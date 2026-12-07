//! Saved conversations, per document and page (specs/conversation.md CV-14..18).
//! Reads xochitl's `.metadata` files (never writes them) to find the open document and page,
//! and keeps conversations under our own directory. Paths are passed in, so tests use a temp dir.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// CV-15: which page a conversation belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageKey {
    /// xochitl's document ID (the `.metadata` file name).
    pub doc: String,
    /// 0-based, as xochitl stores it.
    pub page: u32,
    pub name: String,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    deleted: bool,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default, rename = "lastOpened")]
    last_opened: String,
    #[serde(rename = "lastOpenedPage")]
    last_opened_page: Option<u32>,
    #[serde(default, rename = "visibleName")]
    visible_name: String,
}

/// Document IDs become directory names: only plain UUID characters.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// CV-15: the open document is the one opened last (`lastOpened`, ms); file times only break
/// ties (cloud sync can rewrite any document's metadata, so newest-file alone can be wrong).
pub fn current_page(xochitl: &Path) -> Option<PageKey> {
    // The open document's file is rewritten when it's opened or a page turns, so it's among the
    // newest files: parse only those (all ~2,500 took 220 ms on the tablet).
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(xochitl)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "metadata"))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path()))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut best: Option<((u64, std::time::SystemTime), PageKey)> = None;
    for (mtime, path) in files.into_iter().take(NEWEST) {
        let Some(doc) = path.file_stem().and_then(|s| s.to_str()).filter(|s| safe_id(s)) else { continue };
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(m) = serde_json::from_str::<Metadata>(&text) else { continue };
        let Some(page) = m.last_opened_page else { continue };
        if m.deleted || m.kind != "DocumentType" {
            continue;
        }
        let rank = (m.last_opened.parse::<u64>().unwrap_or(0), mtime);
        if best.as_ref().is_none_or(|(r, _)| rank > *r) {
            best = Some((rank, PageKey { doc: doc.to_string(), page, name: m.visible_name.replace('+', " ") }));
        }
    }
    best.map(|(_, k)| k)
}

/// How many of the newest `.metadata` files are looked at.
const NEWEST: usize = 20;

/// CV-15b: what xochitl's journal says about the open document.
#[derive(Debug, Clone, PartialEq)]
pub enum JournalDoc {
    /// Nothing opened or closed by the running xochitl: the journal can't tell.
    Unknown,
    /// The last document opened was closed again (library or home screen).
    Closed,
    /// `doc` open since `since` (Unix seconds); `first_page` is the page ID xochitl loaded first,
    /// which is the page it opened on (then come its neighbours).
    Open { doc: String, since: f64, first_page: Option<String> },
}

/// Read `journalctl -b -u xochitl -o short-unix` output. Only lines from the running xochitl
/// (the last process ID seen) count: a restarted xochitl starts with nothing open.
/// Opening a document doesn't rewrite its `.metadata` (only closing and page turns do), so the
/// metadata alone can't tell which document was opened last (bug found 2026-12-07).
pub fn journal_doc(text: &str) -> JournalDoc {
    let mut state = JournalDoc::Unknown;
    let mut pid = "";
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(ts), Some(_host), Some(proc_)) = (f.next(), f.next(), f.next()) else { continue };
        if proc_ != pid {
            pid = proc_;
            state = JournalDoc::Unknown;
        }
        let ts: f64 = ts.parse().unwrap_or(0.0);
        if let Some(id) = after(line, "EntityOpen::open: EntityId{", '}') {
            state = JournalDoc::Open { doc: id.to_string(), since: ts, first_page: None };
        } else if let Some(id) = after(line, "-> worker on ", ' ') {
            if line.contains("now exiting") && matches!(&state, JournalDoc::Open { doc, .. } if doc == id) {
                state = JournalDoc::Closed;
            }
        } else if let Some(id) = after(line, "loaded pageId=", ',').map(|p| p.split(' ').next().unwrap_or(p)) {
            if let JournalDoc::Open { since, first_page: fp @ None, .. } = &mut state {
                if ts - *since < 10.0 {
                    *fp = Some(id.to_string());
                }
            }
        }
    }
    state
}

/// The text between `start` and the next `end` (or the end of the line).
fn after<'a>(line: &'a str, start: &str, end: char) -> Option<&'a str> {
    let rest = &line[line.find(start)? + start.len()..];
    Some(&rest[..rest.find(end).unwrap_or(rest.len())])
}

/// CV-15b: the open document from the journal, its page from its `.metadata`. A document opens
/// on its stored `lastOpenedPage`, and page turns rewrite it; if the file is older than the open,
/// the page xochitl loaded first is used (they should agree). Falls back to `current_page` when
/// the journal can't tell; `Closed` means no document is open.
pub fn current_page_from(xochitl: &Path, journal: &str) -> Option<PageKey> {
    match journal_doc(journal) {
        JournalDoc::Unknown => current_page(xochitl),
        JournalDoc::Closed => None,
        JournalDoc::Open { doc, since, first_page } => {
            if !safe_id(&doc) {
                return None;
            }
            let path = xochitl.join(format!("{doc}.metadata"));
            let m: Metadata = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            let written = std::fs::metadata(&path).and_then(|m| m.modified()).ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64());
            let loaded = first_page.and_then(|p| page_index(xochitl, &doc, &p));
            let page = if written < since { loaded.or(m.last_opened_page) } else { m.last_opened_page.or(loaded) }?;
            Some(PageKey { doc, page, name: m.visible_name.replace('+', " ") })
        }
    }
}

/// A page ID's index in the document's `.content` (`cPages.pages[].id`, or the older `pages` list).
fn page_index(xochitl: &Path, doc: &str, page_id: &str) -> Option<u32> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(xochitl.join(format!("{doc}.content"))).ok()?).ok()?;
    let ids: Vec<&str> = match v.pointer("/cPages/pages").and_then(|p| p.as_array()) {
        Some(pages) => pages.iter().filter_map(|p| p.get("id").and_then(|i| i.as_str())).collect(),
        None => v.get("pages")?.as_array()?.iter().filter_map(|p| p.as_str()).collect(),
    };
    ids.iter().position(|i| *i == page_id).map(|i| i as u32)
}

/// One saved question and answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedExchange {
    /// None for a first question (the page itself); otherwise how it goes back to the model.
    pub question: Option<String>,
    pub answer: String,
    /// Unix seconds.
    pub time: u64,
    pub model: String,
    /// Image files in the page's directory that went with this question.
    #[serde(default)]
    pub images: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub version: u32,
    pub document: String,
    pub name: String,
    /// 1-based, for people reading the files.
    pub page: u32,
    pub exchanges: Vec<SavedExchange>,
}

/// CV-14: `<root>/<doc>/page-<n>/` (n 1-based).
pub fn page_dir(root: &Path, key: &PageKey) -> PathBuf {
    root.join(&key.doc).join(format!("page-{}", key.page + 1))
}

pub fn load(root: &Path, key: &PageKey) -> Option<Conversation> {
    let text = std::fs::read_to_string(page_dir(root, key).join("conversation.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write the conversation and any new images. The JSON is replaced atomically (written to a
/// temporary file, then renamed), so a crash never leaves half a file.
pub fn save(root: &Path, key: &PageKey, conv: &Conversation, images: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    let dir = page_dir(root, key);
    std::fs::create_dir_all(&dir)?;
    for (name, png) in images {
        if safe_id(name.trim_end_matches(".png")) {
            std::fs::write(dir.join(name), png)?;
        }
    }
    let tmp = dir.join("conversation.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(conv).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, dir.join("conversation.json"))
}

/// CV-17: delete the page's conversation (and the document's folder, if that was its last page).
pub fn clear(root: &Path, key: &PageKey) -> std::io::Result<()> {
    let dir = page_dir(root, key);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    let _ = std::fs::remove_dir(root.join(&key.doc)); // only succeeds if empty
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rm1-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn meta(dir: &Path, id: &str, opened: u64, page: u32, extra: &str) {
        let text = format!(
            "{{\n \"deleted\": false,\n \"lastOpened\": \"{opened}\",\n \"lastOpenedPage\": {page},\n \
             \"type\": \"DocumentType\",\n \"visibleName\": \"Concurrent+Programming\"{extra}\n}}"
        );
        std::fs::write(dir.join(format!("{id}.metadata")), text).unwrap();
    }

    /// The shape of real files from the tablet (fw 3.28), names changed.
    #[test]
    fn cv15_open_document_is_the_last_opened() {
        let d = tmp("current");
        meta(&d, "78ee01e4-fe7d-44af-8628-b9c797930ca9", 1796602471038, 48, "");
        meta(&d, "a5c8c70d-06e0-4538-832e-c47579f8efd8", 1796608885822, 26, "");
        // Written later (a sync), but opened earlier: not the open document.
        meta(&d, "32a64aea-bab3-432e-857d-28e1cecd72dd", 1796608545041, 58, "");
        // Folders, deleted documents and odd names never count.
        std::fs::write(d.join("f0000000-0000-0000-0000-000000000000.metadata"),
            "{\"lastOpened\": \"1896608885822\", \"lastOpenedPage\": 1, \"type\": \"CollectionType\"}").unwrap();
        std::fs::write(d.join("deadbeef-0000-0000-0000-000000000000.metadata"),
            "{\"deleted\": true, \"lastOpened\": \"1996608885822\", \"lastOpenedPage\": 3, \"type\": \"DocumentType\"}").unwrap();
        std::fs::write(d.join("..%2fetc.metadata"),
            "{\"lastOpened\": \"1996608885822\", \"lastOpenedPage\": 3, \"type\": \"DocumentType\"}").unwrap();
        std::fs::write(d.join("broken.metadata"), "{not json").unwrap();
        let k = current_page(&d).unwrap();
        assert_eq!(k, PageKey { doc: "a5c8c70d-06e0-4538-832e-c47579f8efd8".into(), page: 26, name: "Concurrent Programming".into() });
        assert_eq!(current_page(&d.join("missing")), None);
    }

    /// Real journal lines from the tablet (2026-12-07), shortened: the paper was closed, then the
    /// book opened on index 48 without a page turn. The metadata says the paper; the journal says
    /// the book.
    const JOURNAL: &str = "\
1796610866.901611 reMarkable xochitl[202]: 02:34:26.901 rm.library.ext.open      EntityOpen::open: EntityId{11111111-0000-0000-0000-000000000000} (open x)
1796619904.551000 reMarkable xochitl[2422]: 05:05:04.551 rm.library.ext.open      EntityOpen::open: EntityId{0a30284b-e859-45da-b6b1-228efe104145} (open /home/runner/x)
1796619905.100000 reMarkable xochitl[2422]: 05:05:05.100 rm.docworker                 loaded pageId=f1e73c01-0000-0000-0000-000000000000 - no file found (loadLines x)
1796620010.025000 reMarkable xochitl[2422]: 05:06:50.025 rm.docworker              -> worker on 0a30284b-e859-45da-b6b1-228efe104145 now exiting (run x)
1796620019.480000 reMarkable xochitl[2422]: 05:06:59.480 rm.library.ext.open      EntityOpen::open: EntityId{78ee01e4-fe7d-44af-8628-b9c797930ca9} (open x)
1796620020.100000 reMarkable xochitl[2422]: 05:07:00.100 rm.docworker                 loaded pageId=fc9efd07-a17c-4eed-be2a-ad8251a4566c, version=6 (loadLines x)
1796620020.200000 reMarkable xochitl[2422]: 05:07:00.200 rm.docworker                 loaded pageId=ffd7cb73-126c-46e4-8ec2-95587d2a68ea - no file found (loadLines x)
1796620045.000000 reMarkable xochitl[2422]: 05:07:25.000 rm.sys.timer             Type::Normal timer calendarUpdateTimer timed out
";

    #[test]
    fn cv15b_journal_tells_the_open_document() {
        let book = "78ee01e4-fe7d-44af-8628-b9c797930ca9";
        assert_eq!(journal_doc(JOURNAL), JournalDoc::Open {
            doc: book.into(), since: 1796620019.48, first_page: Some("fc9efd07-a17c-4eed-be2a-ad8251a4566c".into()) });
        let closed = format!("{JOURNAL}1796625000.0 reMarkable xochitl[2422]: 06:28:59.868 rm.docworker              -> worker on {book} now exiting (run x)\n");
        assert_eq!(journal_doc(&closed), JournalDoc::Closed);
        // A restarted xochitl has opened nothing yet.
        let restarted = format!("{JOURNAL}1796626000.0 reMarkable xochitl[5000]: 06:45:00.000 rm.sys.timer x\n");
        assert_eq!(journal_doc(&restarted), JournalDoc::Unknown);
        assert_eq!(journal_doc(""), JournalDoc::Unknown);
    }

    #[test]
    fn cv15b_page_from_metadata_or_first_load() {
        let d = tmp("journal");
        let book = "78ee01e4-fe7d-44af-8628-b9c797930ca9";
        // The paper's file is newer and was opened later: the old method picks it.
        meta(&d, book, 1796620025309, 12, "");
        meta(&d, "0a30284b-e859-45da-b6b1-228efe104145", 1796629910643, 0, "");
        std::fs::write(d.join(format!("{book}.content")), r#"{"cPages": {"pages": [
            {"id": "99c40382-33a6-4478-ae3b-422a39578e17"}, {"id": "fc9efd07-a17c-4eed-be2a-ad8251a4566c"},
            {"id": "ffd7cb73-126c-46e4-8ec2-95587d2a68ea"}]}}"#).unwrap();
        assert_eq!(current_page(&d).unwrap().doc, "0a30284b-e859-45da-b6b1-228efe104145");
        // Metadata written after the open (a page turn): its page counts.
        let k = current_page_from(&d, JOURNAL).unwrap();
        assert_eq!((k.doc.as_str(), k.page), (book, 12));
        // Metadata older than the open (no turn yet): the first page loaded counts (index 1).
        let old = JOURNAL.replace("1796620019.480000", "4796620019.480000").replace("1796620020.100000", "4796620020.100000");
        let k = current_page_from(&d, &old).unwrap();
        assert_eq!((k.doc.as_str(), k.page), (book, 1));
        assert_eq!(current_page_from(&d, "1.0 h xochitl[1]: x EntityOpen::open: EntityId{../../etc} (x)\n"), None);
    }

    #[test]
    fn cv14_save_load_clear() {
        let root = tmp("save");
        let key = PageKey { doc: "a5c8c70d-06e0-4538-832e-c47579f8efd8".into(), page: 26, name: "Book".into() };
        assert_eq!(load(&root, &key), None);
        let mut conv = Conversation { version: 1, document: key.doc.clone(), name: "Book".into(), page: 27, exchanges: vec![
            SavedExchange { question: None, answer: "Marked: x.\nAnswer.".into(), time: 1, model: "m".into(), images: vec!["q1-page.png".into()] },
        ]};
        save(&root, &key, &conv, &[("q1-page.png".into(), b"PNG".to_vec())]).unwrap();
        let dir = root.join(&key.doc).join("page-27");
        assert_eq!(std::fs::read(dir.join("q1-page.png")).unwrap(), b"PNG");
        assert_eq!(load(&root, &key), Some(conv.clone()));
        conv.exchanges.push(SavedExchange { question: Some("[q]".into()), answer: "Two.".into(), time: 2, model: "m".into(), images: vec![] });
        save(&root, &key, &conv, &[("../evil.png".into(), b"x".to_vec())]).unwrap();
        assert_eq!(load(&root, &key).unwrap().exchanges.len(), 2);
        assert!(!root.join(&key.doc).join("evil.png").exists(), "image names can't leave the folder");
        // Another page of the same document is separate.
        let other = PageKey { page: 3, ..key.clone() };
        assert_eq!(load(&root, &other), None);
        clear(&root, &key).unwrap();
        assert_eq!(load(&root, &key), None);
        assert!(!root.join(&key.doc).exists(), "empty document folder removed");
        clear(&root, &key).unwrap(); // clearing twice is fine
    }
}
