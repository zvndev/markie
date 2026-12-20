//! The HTTP rules against a mock server: tokens stay with their origin, no
//! redirects, size caps, token rotation, the sign-in flows, sync answers and
//! collab tickets.
use markie_cloud::auth::{AuthClient, CodeFlow, SignInOutcome};
use markie_cloud::client::TrustHandle;
use markie_cloud::comments::CommentsClient;
use markie_cloud::docs::PutOutcome;
use markie_cloud::http::Transport;
use markie_cloud::origin::Trust;
use markie_cloud::sharing::{CollabTicketAnswer, SharesClient};
use markie_cloud::sync::{PushResult, SyncEngine, SyncRecord, SyncState};
use markie_cloud::tokens::{MemoryTokenStore, Session, TokenStore, set_token};
use markie_cloud::{CloudClient, CloudError};
use serde_json::json;
use std::sync::{Arc, RwLock};
use wiremock::matchers::{body_partial_json, header, header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn dev_trust() -> TrustHandle {
    Arc::new(RwLock::new(Trust::new([], true)))
}

fn client(server: &MockServer, tokens: Arc<MemoryTokenStore>) -> CloudClient {
    CloudClient::new(&server.uri(), dev_trust(), tokens, Transport::new()).unwrap()
}

#[tokio::test]
async fn a_token_goes_only_to_its_own_origin() {
    let a = MockServer::start().await;
    let b = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("token-a")).unwrap();
    Mock::given(method("GET")).and(path("/api/me")).and(header("authorization", "Bearer token-a")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "user": null }))).expect(1).mount(&a).await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200)).expect(0).mount(&b).await;
    let ca = client(&a, tokens.clone());
    let cb = client(&b, tokens.clone());
    assert_eq!(ca.get("/api/me").await.unwrap().status, 200);
    // B holds no session, so nothing is sent at all.
    assert_eq!(cb.get("/api/me").await.unwrap_err(), CloudError::NotSignedIn);
}

#[tokio::test]
async fn an_untrusted_or_removed_origin_is_never_sent_anything() {
    let tokens: Arc<dyn TokenStore> = Arc::new(MemoryTokenStore::new());
    let trust: TrustHandle = Arc::new(RwLock::new(Trust::cloud_only()));
    assert!(matches!(CloudClient::new("https://evil.example.com", trust.clone(), tokens.clone(), Transport::new()), Err(CloudError::NotTrusted)));
    *trust.write().unwrap() = Trust::new(["https://docs.example.com".to_string()], false);
    let c = CloudClient::new("https://docs.example.com", trust.clone(), tokens.clone(), Transport::new()).unwrap();
    tokens.put("https://docs.example.com", Some(&Session { token: "t".into(), user_id: None })).unwrap();
    // The user removes the server: the next call stops before the network.
    *trust.write().unwrap() = Trust::cloud_only();
    assert_eq!(c.get("/api/me").await.unwrap_err(), CloudError::NotTrusted);
    // Paths outside the API are refused before the network too.
    *trust.write().unwrap() = Trust::new(["https://docs.example.com".to_string()], false);
    assert_eq!(c.get("/admin").await.unwrap_err(), CloudError::Refused);
    assert_eq!(c.get("/api/../admin").await.unwrap_err(), CloudError::Refused);
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let a = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("tok")).unwrap();
    Mock::given(method("GET")).and(path("/api/docs")).respond_with(ResponseTemplate::new(302).insert_header("location", format!("{}/api/docs", elsewhere.uri()))).mount(&a).await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200)).expect(0).mount(&elsewhere).await;
    let answer = client(&a, tokens).get("/api/docs").await.unwrap();
    assert_eq!(answer.status, 302);
}

#[tokio::test]
async fn an_oversize_answer_is_refused() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("tok")).unwrap();
    Mock::given(method("GET")).and(path("/api/docs/x/shares")).respond_with(ResponseTemplate::new(200).set_body_string(" ".repeat(3 * 1024 * 1024))).mount(&a).await;
    assert_eq!(client(&a, tokens).get("/api/docs/x/shares").await.unwrap_err(), CloudError::TooLarge);
}

#[tokio::test]
async fn a_rotated_token_replaces_the_stored_one_and_drops_the_account() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    tokens.put(&a.uri(), Some(&Session { token: "old".into(), user_id: Some("u1".into()) })).unwrap();
    Mock::given(method("GET")).and(path("/api/docs")).respond_with(ResponseTemplate::new(200).insert_header("set-auth-token", "fresh").set_body_json(json!({ "docs": [] }))).mount(&a).await;
    let c = client(&a, tokens.clone());
    c.get("/api/docs").await.unwrap();
    assert_eq!(c.session(), Some(Session { token: "fresh".into(), user_id: None }));
}

#[tokio::test]
async fn a_scoped_job_never_inherits_the_next_accounts_session() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    tokens.put(&a.uri(), Some(&Session { token: "first".into(), user_id: Some("u1".into()) })).unwrap();
    let scoped = client(&a, tokens.clone()).for_user("u1");
    tokens.put(&a.uri(), Some(&Session { token: "second".into(), user_id: Some("u2".into()) })).unwrap();
    assert_eq!(scoped.get("/api/docs").await.unwrap_err(), CloudError::NotSignedIn);
    assert!(a.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn email_sign_in_takes_the_header_token_and_confirms_it() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    Mock::given(method("POST")).and(path("/api/auth/sign-in/email")).and(body_partial_json(json!({ "email": "ada@example.com" })))
        .respond_with(ResponseTemplate::new(200).insert_header("set-auth-token", "tok").set_body_json(json!({ "token": "tok", "user": { "id": "u1" } })))
        .mount(&a).await;
    Mock::given(method("GET")).and(path("/api/me")).and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "user": { "id": "u1", "email": "ada@example.com", "name": "Ada" } })))
        .mount(&a).await;
    let c = client(&a, tokens);
    let out = AuthClient::new(&c).sign_in_email("ada@example.com", "pw").await.unwrap();
    assert!(matches!(out, SignInOutcome::SignedIn(ref u) if u.id == "u1"));
    assert_eq!(c.session(), Some(Session { token: "tok".into(), user_id: Some("u1".into()) }));
}

#[tokio::test]
async fn sign_in_calls_carry_no_token() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("existing")).unwrap();
    Mock::given(method("POST")).and(path("/api/auth/sign-in/email")).and(header_exists("authorization")).respond_with(ResponseTemplate::new(500)).expect(0).mount(&a).await;
    Mock::given(method("POST")).and(path("/api/auth/sign-in/email")).respond_with(ResponseTemplate::new(403).set_body_json(json!({ "code": "EMAIL_NOT_VERIFIED" }))).mount(&a).await;
    let c = client(&a, tokens);
    assert_eq!(AuthClient::new(&c).sign_in_email("ada@example.com", "pw").await.unwrap(), SignInOutcome::NeedsVerification);
}

#[tokio::test]
async fn code_sign_in_uses_identities_when_advertised_and_legacy_otherwise() {
    let flow_id = "A".repeat(43);
    let a = MockServer::start().await;
    Mock::given(method("GET")).and(path("/api/account/capabilities")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "verifiedIdentities": true }))).mount(&a).await;
    Mock::given(method("POST")).and(path("/api/account/identities/sign-in/start")).and(body_partial_json(json!({ "email": "ada@example.com" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "challengeId": "ch_1", "flowId": flow_id }))).mount(&a).await;
    Mock::given(method("POST")).and(path("/api/account/identities/sign-in/verify")).and(body_partial_json(json!({ "challengeId": "ch_1", "code": "123456" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "code-token" }))).mount(&a).await;
    Mock::given(method("GET")).and(path("/api/me")).and(header("authorization", "Bearer code-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "user": { "id": "u9", "email": "ada@example.com" } }))).mount(&a).await;
    let c = client(&a, Arc::new(MemoryTokenStore::new()));
    let auth = AuthClient::new(&c);
    let flow = auth.send_code(" Ada@Example.com ").await.unwrap();
    assert_eq!(flow, CodeFlow::Identity { email: "ada@example.com".into(), challenge_id: "ch_1".into(), flow_id: flow_id.clone() });
    assert_eq!(auth.verify_code(&flow, "123456").await.unwrap().id, "u9");

    let legacy = MockServer::start().await;
    Mock::given(method("GET")).and(path("/api/account/capabilities")).respond_with(ResponseTemplate::new(404)).mount(&legacy).await;
    Mock::given(method("POST")).and(path("/api/auth/email-otp/send-verification-otp")).and(body_partial_json(json!({ "type": "sign-in" }))).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": true }))).expect(1).mount(&legacy).await;
    let c = client(&legacy, Arc::new(MemoryTokenStore::new()));
    assert_eq!(AuthClient::new(&c).send_code("ada@example.com").await.unwrap(), CodeFlow::Legacy { email: "ada@example.com".into() });
}

#[tokio::test]
async fn sync_answers_move_the_record() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("tok")).unwrap();
    Mock::given(method("PUT")).and(path("/api/docs/linked")).and(body_partial_json(json!({ "baseVersion": 2 }))).respond_with(ResponseTemplate::new(409).set_body_json(json!({ "error": "conflict", "serverVersion": 3 }))).mount(&a).await;
    Mock::given(method("PUT")).and(path("/api/docs/linked")).and(body_partial_json(json!({ "baseVersion": 3 }))).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "linked", "version": 4 }))).mount(&a).await;
    Mock::given(method("GET")).and(path("/api/docs/linked")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "doc": { "id": "linked", "name": "a.md", "version": 3, "content": "theirs" } }))).mount(&a).await;
    Mock::given(method("PUT")).and(path("/api/docs/broken")).respond_with(ResponseTemplate::new(200).set_body_string("<html>")).mount(&a).await;
    Mock::given(method("PUT")).and(path_regex_new()).and(body_partial_json(json!({ "baseVersion": 0, "name": "new.md" }))).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": 1 }))).mount(&a).await;
    let c = client(&a, tokens);
    let engine = SyncEngine::new(&c, true);

    let (rec, res) = engine.sync_on(&SyncRecord::default(), "new.md", "hello", false).await;
    assert_eq!(res, PushResult::Ok { version: 1 });
    assert_eq!((rec.state, rec.cloud_version), (SyncState::Synced, 1));
    assert_eq!(rec.cloud_doc_id.as_ref().map(|s| s.len()), Some(36));

    let linked = SyncRecord { cloud_doc_id: Some("linked".into()), cloud_version: 2, state: SyncState::Synced, ..Default::default() };
    let (rec, res) = engine.push(&linked, "a.md", "mine", false).await;
    assert_eq!((rec.state, res), (SyncState::Conflict, PushResult::Conflict { server_version: Some(3) }));
    let kb = engine.resolve_keep_both(std::path::Path::new("/d/a.md"), &rec, "mine", |_| false).await.unwrap();
    assert_eq!((kb.original_content.as_str(), kb.original_record.cloud_version, kb.copy_content.as_str()), ("theirs", 3, "mine"));
    let resolved = engine.resolve_overwrite(&rec, "a.md", "mine").await.unwrap();
    assert_eq!((resolved.record.state, resolved.version), (SyncState::Synced, 4));

    let broken = SyncRecord { cloud_doc_id: Some("broken".into()), cloud_version: 1, state: SyncState::Synced, ..Default::default() };
    let (rec, res) = engine.push(&broken, "b.md", "x", false).await;
    assert_eq!((rec.state, res), (SyncState::Unpushed, PushResult::Error(markie_cloud::sync::UNREADABLE.into())));
    assert_eq!(markie_cloud::docs::DocsClient::new(&c).put("nothing-mounted", &markie_cloud::docs::PutDoc { name: "n".into(), content: "".into(), hash: "".into(), base_version: 0, area_id: None, origin: None }).await, PutOutcome::Failed { status: 404 });
}

fn path_regex_new() -> wiremock::matchers::PathRegexMatcher {
    wiremock::matchers::path_regex(r"^/api/docs/[0-9a-f-]{36}$")
}

#[tokio::test]
async fn collab_tickets_and_the_legacy_fallback() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("tok")).unwrap();
    Mock::given(method("POST")).and(path("/api/docs/d1/collab-ticket")).and(body_partial_json(json!({ "schema": 2 }))).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ticket": "T1", "expiresAt": 99 }))).mount(&a).await;
    Mock::given(method("POST")).and(path("/api/docs/d2/collab-ticket")).respond_with(ResponseTemplate::new(404).set_body_json(json!({ "error": "not found" }))).mount(&a).await;
    Mock::given(method("POST")).and(path("/api/docs/d3/collab-ticket")).respond_with(ResponseTemplate::new(404).set_body_json(json!({ "error": "no_ticket" }))).mount(&a).await;
    let c = client(&a, tokens);
    let fresh = SharesClient::new(&c);
    assert_eq!(fresh.collab_ticket("d2").await, CollabTicketAnswer::Legacy);
    assert_eq!(fresh.collab_ticket("d3").await, CollabTicketAnswer::Failed { status: 404 });
    // Once the route has refused by name, a bare 404 is no longer "no route".
    assert_eq!(fresh.collab_ticket("d2").await, CollabTicketAnswer::Failed { status: 404 });
    let s = SharesClient::new(&c);
    assert_eq!(s.collab_ticket("d1").await, CollabTicketAnswer::Ticket { ticket: "T1".into(), expires_at: 99 });
    assert_eq!(s.collab_ticket("d2").await, CollabTicketAnswer::Failed { status: 404 });
}

#[tokio::test]
async fn comment_threads_parse() {
    let a = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &a.uri(), Some("tok")).unwrap();
    Mock::given(method("GET")).and(path("/api/docs/d1/threads")).respond_with(ResponseTemplate::new(200).set_body_json(json!({ "threads": [{
        "id": "t1", "doc_id": "d1", "anchor": { "from": { "type": null }, "to": 4 }, "status": "open", "created_by": "u1", "created_at": "2026-11-21T00:00:00.000Z",
        "comments": [{ "id": "c1", "thread_id": "t1", "author_id": "u1", "author_name": "Ada", "author_email": "ada@example.com", "body": "Hi", "created_at": "2026-11-21T00:00:00.000Z" }]
    }] }))).mount(&a).await;
    let c = client(&a, tokens);
    let threads = CommentsClient::new(&c).list("d1").await.unwrap();
    assert_eq!(threads[0].comments[0].body, "Hi");
    assert_eq!(threads[0].anchor["to"], 4);
}

/// Linked sign-ins: each change takes its own step-up proof, and every call
/// goes to this server with this account's token (account-identities.ts).
#[tokio::test]
async fn linked_sign_ins_take_a_proof_per_change() {
    use markie_cloud::account::{self, LinkProvider, LinkStatus, StepUp};
    let server = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &server.uri(), Some("tok")).unwrap();
    let auth = || header("authorization", "Bearer tok");
    Mock::given(method("POST")).and(path("/api/account/identities/step-up/start")).and(auth()).and(body_partial_json(json!({ "scope": "google-link" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "challengeId": "ch_1", "expiresInSeconds": 300 }))).expect(1).mount(&server).await;
    Mock::given(method("POST")).and(path("/api/account/identities/step-up/verify")).and(auth()).and(body_partial_json(json!({ "challengeId": "ch_1", "code": "123456" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "proofId": "pr_1" }))).expect(1).mount(&server).await;
    let secret = "s".repeat(43);
    let link = format!("{}/account/link-google#in_1.{secret}", server.uri());
    Mock::given(method("POST")).and(path("/api/account/identities/google/start")).and(auth()).and(body_partial_json(json!({ "proofId": "pr_1" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "intentId": "in_1", "browserUrl": link }))).expect(1).mount(&server).await;
    Mock::given(method("GET")).and(path("/api/account/identities/google/in_1")).and(auth())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "intentId": "in_1", "status": "complete" }))).expect(1).mount(&server).await;
    Mock::given(method("DELETE")).and(path("/api/account/identities/id_2")).and(auth()).and(body_partial_json(json!({ "proofId": "pr_9" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true }))).expect(1).mount(&server).await;
    Mock::given(method("DELETE")).and(path("/api/account/identities/apple-provider/pv_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true, "signedOut": true }))).expect(1).mount(&server).await;
    Mock::given(method("POST")).and(path("/api/account/identities/email/start"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({ "code": "email-taken" }))).expect(1).mount(&server).await;
    let c = client(&server, tokens.clone());

    let challenge = account::start_step_up(&c, StepUp::Link(LinkProvider::Google)).await.unwrap();
    assert_eq!(challenge.challenge_id, "ch_1");
    let proof = account::verify_step_up(&c, "ch_1", "123456").await.unwrap();
    let started = account::start_provider_link(&c, LinkProvider::Google, &proof).await.unwrap();
    assert_eq!(started.intent_id, "in_1");
    assert_eq!(account::provider_link_status(&c, LinkProvider::Google, "in_1").await.unwrap(), LinkStatus::Complete);
    account::unlink(&c, "id_2", "pr_9").await.unwrap();
    account::unlink_provider(&c, LinkProvider::Apple, "pv_1", "pr_8").await.unwrap();
    let taken = account::start_email(&c, "other@example.com", "pr_1").await.unwrap_err();
    assert_eq!(taken.message, "That email already belongs to another account. Accounts were not merged.");
    // A server without the feature reads muted.
    let none = account::start_step_up(&c, StepUp::EmailAdd).await.unwrap_err();
    assert!(none.unsupported(), "{none:?}");
}

/// A linking page on another origin is refused before anything opens.
#[tokio::test]
async fn a_foreign_linking_page_is_refused() {
    use markie_cloud::account::{self, LinkProvider};
    let server = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &server.uri(), Some("tok")).unwrap();
    let secret = "s".repeat(43);
    Mock::given(method("POST")).and(path("/api/account/identities/apple/start"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "intentId": "in_1", "browserUrl": format!("https://evil.example.com/account/link-apple#in_1.{secret}") })))
        .mount(&server).await;
    let c = client(&server, tokens);
    let refused = account::start_provider_link(&c, LinkProvider::Apple, "pr_1").await.unwrap_err();
    assert_eq!(refused.message, "The server returned invalid account information.");
}

/// The Library menu's Live Doc address: `GET /api/docs/:id/live-doc`, read as
/// auth-client.ts `liveDocAddress` reads it.
#[tokio::test]
async fn live_doc_addresses_say_who_can_open_them() {
    let server = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &server.uri(), Some("tok")).unwrap();
    Mock::given(method("GET")).and(path("/api/docs/doc-1/live-doc")).and(header("authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "url": "https://live.example.com/w/abc", "access": "shared", "network": ["https://api.example.com", "http://bad"] })))
        .mount(&server).await;
    Mock::given(method("GET")).and(path("/api/docs/doc-2/live-doc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "url": "https://live.example.com/w/def", "access": "private" })))
        .mount(&server).await;
    // The shape a local server with Live Docs on sends (checked against one).
    Mock::given(method("GET")).and(path("/api/docs/doc-5/live-doc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "url": "http://abc123.localhost:18932/", "access": "private", "network": null })))
        .mount(&server).await;
    Mock::given(method("GET")).and(path("/api/docs/doc-3/live-doc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "url": "javascript:alert(1)", "access": "private" })))
        .mount(&server).await;
    let c = client(&server, tokens);
    let shares = SharesClient::new(&c);
    let shared = shares.live_doc_address("doc-1").await.unwrap();
    assert_eq!(shared.url, "https://live.example.com/w/abc");
    assert!(shared.shared);
    assert_eq!(shared.network, Some(vec!["https://api.example.com".to_string()]));
    let private = shares.live_doc_address("doc-2").await.unwrap();
    assert!(!private.shared);
    assert_eq!(private.network, Some(vec![]), "a server that sends no list reaches nothing");
    // Only an https (or local http) page is ever handed to the browser.
    assert!(shares.live_doc_address("doc-3").await.is_err());
    let local = shares.live_doc_address("doc-5").await.unwrap();
    assert_eq!((local.url.as_str(), local.shared, local.network.clone()), ("http://abc123.localhost:18932/", false, None));
    // No address on the server (Live Docs off answers 404): the menu says so.
    assert!(shares.live_doc_address("doc-4").await.is_err());
}

#[tokio::test]
async fn snapshot_listing_follows_cursors_and_accepts_the_legacy_response() {
    use markie_cloud::platform::PlatformClient;
    use wiremock::matchers::query_param;
    let server = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    let c = client(&server, tokens);
    c.set_token(Some("test")).unwrap();
    let row = |id: &str| json!({
        "schemaVersion": 2, "id": id, "name": "Plan.docx", "format": "docx", "version": 1,
        "sha256": "a".repeat(64), "role": "owner", "createdAt": 2, "updatedAt": 7, "byteLength": 40
    });
    let route = "/api/document-platform/documents";
    Mock::given(path(route)).and(query_param("cursor", "tie_123")).and(query_param("limit", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"documents": [row("b")], "nextCursor": null})))
        .expect(1).mount(&server).await;
    Mock::given(path(route)).and(query_param("limit", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"documents": [row("a")], "nextCursor": "tie_123"})))
        .expect(1).mount(&server).await;
    let docs = PlatformClient(&c).list().await.unwrap();
    assert_eq!(docs.iter().map(|doc| doc.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    server.verify().await;
    server.reset().await;
    Mock::given(path(route)).respond_with(ResponseTemplate::new(200).set_body_json(json!({"documents": [row("legacy")]})))
        .expect(1).mount(&server).await;
    assert_eq!(PlatformClient(&c).list().await.unwrap()[0].id, "legacy");
}

#[tokio::test]
async fn snapshot_listing_stops_on_invalid_or_repeated_cursors() {
    use markie_cloud::platform::PlatformClient;
    for cursor in ["", "a&extra=b", "empty-page"] {
        let server = MockServer::start().await;
        let c = client(&server, Arc::new(MemoryTokenStore::new()));
        c.set_token(Some("test")).unwrap();
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "documents": [], "nextCursor": cursor
        }))).expect(1).mount(&server).await;
        assert_eq!(PlatformClient(&c).list().await.unwrap_err(), CloudError::Unreadable);
    }
    let server = MockServer::start().await;
    let c = client(&server, Arc::new(MemoryTokenStore::new()));
    c.set_token(Some("test")).unwrap();
    Mock::given(method("GET")).respond_with(|request: &wiremock::Request| {
        let id = if request.url.query().unwrap_or_default().contains("cursor=") { "second" } else { "first" };
        ResponseTemplate::new(200).set_body_json(json!({
            "documents": [{"schemaVersion": 2, "id": id, "name": "Review.rtf", "format": "rtf", "version": 1,
                "sha256": "a".repeat(64), "role": "viewer", "createdAt": 2, "updatedAt": 7, "byteLength": 10}],
            "nextCursor": "repeated"
        }))
    }).expect(2).mount(&server).await;
    assert_eq!(PlatformClient(&c).list().await.unwrap_err(), CloudError::Unreadable);
}

#[tokio::test]
async fn a_cloud_area_is_created_with_its_trimmed_label() {
    use markie_cloud::platform::{AREA_LABEL_REFUSAL, PlatformClient};
    let server = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &server.uri(), Some("token-a")).unwrap();
    Mock::given(method("POST"))
        .and(path("/api/account/cloud-areas"))
        .and(header("authorization", "Bearer token-a"))
        .and(body_partial_json(json!({ "label": "Team docs" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "area": { "id": "area_123", "label": "Team docs" } })))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server, tokens);
    let area = PlatformClient(&c).create_area("  Team docs ").await.unwrap();
    assert_eq!((area.id.as_str(), area.label.as_str()), ("area_123", "Team docs"));
    // A bad label never reaches the server (expect(1) above).
    assert_eq!(PlatformClient(&c).create_area(" ").await.unwrap_err(), CloudError::Invalid(AREA_LABEL_REFUSAL.into()));
}

#[tokio::test]
async fn links_the_server_will_not_name_are_kept_as_unshared() {
    use markie_cloud::docs::DocsClient;
    let server = MockServer::start().await;
    let tokens = Arc::new(MemoryTokenStore::new());
    set_token(tokens.as_ref(), &server.uri(), Some("token-a")).unwrap();
    Mock::given(method("GET"))
        .and(path("/api/docs/doc_1/links"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": 3, "links": [
            { "ref": "plan.md", "target": "doc_2" },
            { "ref": "secret.md", "target": null },
            { "ref": "gone.md" },
        ] })))
        .mount(&server)
        .await;
    let c = client(&server, tokens);
    let (open, refused) = markie_cloud::links::fetch_all(&DocsClient::new(&c), "doc_1").await.unwrap();
    assert_eq!(open.iter().map(|l| (l.reference.as_str(), l.target.as_str())).collect::<Vec<_>>(), [("plan.md", "doc_2")]);
    assert_eq!(refused, ["secret.md", "gone.md"]);
}
