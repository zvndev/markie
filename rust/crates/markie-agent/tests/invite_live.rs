//! `markie_cloud_invite` end to end against a scratch Markie server: the Node
//! MCP, through the Markie RS adapter, to a real Rust `Bridge`, to
//! `cloud::invite`, to the server's share route, and back. The app's native
//! "Share" prompt is the one piece stood in for: the handler records what it
//! would have asked and answers Share.
//!
//! Ignored by default, because it needs the scratch servers and Node:
//!
//!   S=<scratch dir>
//!   rust/scripts/screen/scene/servers.sh start $S     # console mail only
//!   node rust/scripts/screen/scene/seed.mjs $S
//!   MARKIE_INVITE_SEED=$S/seed.json \
//!   MARKIE_RS_MCP_SERVER=<a checkout whose mcp/ has markie_cloud_invite>/mcp/markie-mcp.mjs \
//!     cargo test -p markie-agent --test invite_live -- --ignored
//!
//! It invites only success@simulator.amazonses.com and the seed's own scratch
//! accounts, so no mail leaves the Mac. Never point it at Markie Cloud.
#![cfg(unix)]

use markie_agent::{
    bridge::Bridge,
    cloud::{self, Document},
};
use markie_cloud::{
    CloudClient,
    http::Transport,
    origin::Trust,
    sharing::SharesClient,
    sync::SyncRecord,
    tokens::{MemoryTokenStore, set_token},
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const SIM: &str = "success@simulator.amazonses.com";

#[test]
#[ignore = "needs the scratch servers; see the file header"]
fn invite_reaches_the_scratch_server_through_the_mcp_and_the_rust_bridge() {
    let seed: Value = serde_json::from_str(
        &std::fs::read_to_string(std::env::var("MARKIE_INVITE_SEED").expect("MARKIE_INVITE_SEED")).unwrap(),
    )
    .unwrap();
    let origin = seed["primary"].as_str().unwrap().to_string();
    assert!(origin.starts_with("http://localhost:"), "scratch servers only");
    let bob = seed["bob"]["email"].as_str().unwrap().to_string();

    let store = Arc::new(MemoryTokenStore::new());
    set_token(store.as_ref(), &origin, seed["alice"]["token"].as_str()).unwrap();
    let client = CloudClient::new(&origin, Arc::new(std::sync::RwLock::new(Trust::new([], true))), store, Transport::new()).unwrap();
    let runtime = Arc::new(tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap());

    // sockaddr_un is small on macOS: keep the scratch home short.
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let home = scratch.path().canonicalize().unwrap();
    let docs = home.join("Documents");
    std::fs::create_dir_all(&docs).unwrap();
    let synced = docs.join("Invite e2e.md");
    let local = docs.join("Local only.md");
    std::fs::write(&synced, "# Invite e2e\n\nScratch.\n").unwrap();
    std::fs::write(&local, "# Local\n").unwrap();

    // Put one file in Cloud the way an agent does, with cloud_sync's code.
    let doc = Document::resolve(synced.to_str().unwrap(), &home).unwrap();
    let (record, reply) = runtime.block_on(cloud::sync(&client, &doc, &SyncRecord::default(), "invite e2e"));
    reply.unwrap();
    let doc_id = record.cloud_doc_id.clone().unwrap();
    let records: Arc<Mutex<HashMap<PathBuf, SyncRecord>>> = Arc::new(Mutex::new(HashMap::from([(synced.clone(), record)])));

    let asked: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let data = home.join("data");
    let bridge = {
        let (client, runtime, records, asked, home) = (client.clone(), runtime.clone(), records.clone(), asked.clone(), home.clone());
        Bridge::start(&data, move |request| {
            if request.method != "cloud_invite" {
                return Err(format!("not in this test: {}", request.method));
            }
            // The same order as Workspace::on_agent_request and cloud_request.
            let doc = Document::resolve(request.params["path"].as_str().unwrap_or_default(), &home)?;
            let (email, role) = cloud::invite_request(&request.params)?;
            let record = records.lock().unwrap().get(&doc.path).cloned().unwrap_or_default();
            doc.linked_for_invite(&record)?;
            asked.lock().unwrap().push((email.clone(), format!("{role:?}")));
            runtime.block_on(cloud::invite(&client, &doc, &record, &email, role))
        })
        .unwrap()
    };

    let adapter = Path::new(env!("CARGO_MANIFEST_DIR")).join("mcp/markie-rs-mcp.mjs");
    let mut child = Command::new("node")
        .arg(&adapter)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("MARKIE_RS_DATA_DIR", &data)
        .env("MARKIE_RS_MCP_SERVER", std::env::var_os("MARKIE_RS_MCP_SERVER").unwrap_or_default())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("Node is required");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut id = 0;
    let mut ask = |method: &str, params: Value| -> Value {
        id += 1;
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
        stdin.flush().unwrap();
        serde_json::from_str(&lines.next().expect("the MCP server answered").unwrap()).unwrap()
    };
    ask("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "invite-e2e", "version": "1"}}));
    let mut invite = |path: &Path, email: &str, role: &str| -> (bool, String) {
        let r = ask("tools/call", json!({"name": "markie_cloud_invite", "arguments": {"path": path, "email": email, "role": role}}))["result"].clone();
        (r["isError"] == true, r["content"][0]["text"].as_str().unwrap_or_default().to_string())
    };

    let (failed, text) = invite(&synced, SIM, "viewer");
    assert!(!failed, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["invited"], json!({"email": SIM, "role": "viewer", "status": "invited"}));
    let (failed, text) = invite(&synced, &bob.to_uppercase(), "editor");
    assert!(!failed, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["invited"], json!({"email": bob, "role": "editor", "status": "member"}));
    let (failed, text) = invite(&local, SIM, "viewer");
    assert!(failed && text.contains("Sync it first with markie_cloud_sync"), "{text}");
    let (failed, text) = invite(&synced, SIM, "owner");
    assert!(failed && text.contains("\"viewer\""), "{text}");
    let (failed, text) = invite(&synced, "nobody", "viewer");
    assert!(failed && text.contains("one email address"), "{text}");
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    drop(bridge);

    assert_eq!(asked.lock().unwrap().len(), 2, "only the two valid invites reached the prompt");
    let shares = runtime.block_on(SharesClient::new(&client).list(&doc_id)).unwrap();
    assert!(shares.iter().any(|s| s.email == SIM && s.pending && s.role == markie_cloud::docs::Role::Viewer), "{shares:?}");
    assert!(shares.iter().any(|s| s.email == bob && !s.pending && s.role == markie_cloud::docs::Role::Editor), "{shares:?}");
    println!("invite_live: {} on the document's shares", shares.len());
}
