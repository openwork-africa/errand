use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::agent;
use crate::converse::Converse;
use crate::transcript;

pub const AGENTS_DIR: &str = "agents";
pub const INBOX_DIR: &str = "inbox";
pub const OUT_DIR: &str = "out";

type Workers = Arc<Mutex<HashMap<PathBuf, Sender<PathBuf>>>>;

/// The learn part — how the agent learns of changes. The scanner only files
/// changes (a new inbox file is a change); the dispatcher routes each to its
/// transaction's own worker. Different transactions run in parallel; one
/// transaction's files keep their order.
pub fn spawn(root: PathBuf, converse: Converse) {
    let (changes, rx) = channel::<PathBuf>();
    thread::spawn(move || scan_loop(root, changes));
    thread::spawn(move || dispatch_loop(rx, converse));
}

/// Every 250ms: files on disk but not yet queued are changes — enqueue them.
/// Files already queued stay queued until a worker deletes them.
fn scan_loop(root: PathBuf, changes: Sender<PathBuf>) {
    let mut queued: HashSet<PathBuf> = HashSet::new();
    loop {
        for file in pending_files(&root) {
            if queued.insert(file.clone()) {
                let _ = changes.send(file);
            }
        }
        queued.retain(|f| f.exists());
        thread::sleep(Duration::from_millis(250));
    }
}

/// Route each change to its transaction's worker, spawning one on demand.
/// The send happens under the map lock so a worker can never exit with a
/// change already in flight to it.
fn dispatch_loop(rx: Receiver<PathBuf>, converse: Converse) {
    let workers: Workers = Arc::new(Mutex::new(HashMap::new()));
    for file in rx {
        let Some(tx_dir) = file.parent().and_then(Path::parent).map(Path::to_path_buf)
        else {
            continue;
        };
        workers
            .lock()
            .unwrap()
            .entry(tx_dir.clone())
            .or_insert_with(|| {
                let (tx, rx) = channel();
                let workers = workers.clone();
                let converse = converse.clone();
                thread::spawn(move || work_tx(tx_dir, rx, converse, workers));
                tx
            })
            .send(file)
            .ok();
    }
}

/// One worker per transaction: owns its history, drains its queue in order.
/// When the queue has been quiet it removes itself — under the same lock the
/// dispatcher sends under, after one last drain, so no change is orphaned.
fn work_tx(tx_dir: PathBuf, rx: Receiver<PathBuf>, converse: Converse, workers: Workers) {
    let mut messages = transcript::load_state(&tx_dir);
    loop {
        let file = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(file) => file,
            Err(_) => {
                let mut map = workers.lock().unwrap();
                match rx.try_recv() {
                    Ok(file) => {
                        drop(map);
                        file
                    }
                    Err(_) => {
                        map.remove(&tx_dir);
                        return;
                    }
                }
            }
        };
        process(&tx_dir, &file, &converse, &mut messages);
    }
}

/// Every `agents/<handle>/<tx>/inbox` file on disk, in order.
fn pending_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(users) = fs::read_dir(root) else {
        return files;
    };
    for user in users.flatten() {
        let Ok(txs) = fs::read_dir(user.path()) else {
            continue;
        };
        for tx in txs.flatten() {
            let inbox = tx.path().join(INBOX_DIR);
            if let Ok(entries) = fs::read_dir(&inbox) {
                files.extend(entries.flatten().map(|e| e.path()));
            }
        }
    }
    files.sort();
    files
}

/// One filed message → one exchange (agent::chat pushes, runs, archives);
/// the reply lands in out/<same-name>.json next to its question.
fn process(tx_dir: &Path, file: &Path, converse: &Converse, messages: &mut Value) {
    let started = Instant::now();
    let waited = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .map(|d| d.as_millis());
    let body: Value = fs::read_to_string(file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({}));
    let text = body["message"].as_str().unwrap_or_default();
    let mut out = match agent::chat(converse, messages, text, tx_dir) {
        Ok(turn) => json!({ "reply": turn.reply, "thoughts": turn.thoughts }),
        Err(e) => json!({ "error": e }),
    };
    let took = started.elapsed().as_millis();
    out["ms"] = json!(took);
    eprintln!(
        "{}ms {} (waited {}ms)",
        took,
        file.display(),
        waited.unwrap_or(0)
    );
    let _ = transcript::save_state(tx_dir, messages);
    if let Some(name) = file.file_name() {
        let out_dir = tx_dir.join(OUT_DIR);
        let _ = fs::create_dir_all(&out_dir);
        let _ = fs::write(out_dir.join(name), out.to_string());
    }
    let _ = fs::remove_file(file);
}
