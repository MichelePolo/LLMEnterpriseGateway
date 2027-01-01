//! The key this node signs receipts with (ADR-0061): born here, kept on this disk, registered
//! with the control plane. The rules are in docs/spec/configuration.md
//! (#chiavi-delle-ricevute-firmate); the short version:
//!
//! - `<snapshot>.receipt-key` holds a registered key, or the public part alone of one that was
//!   retired; `<snapshot>.receipt-key.next` a new one, until the control plane confirms it;
//! - the node signs only with a key it knows to be registered. While the answer of a
//!   registration is unknown it signs with none: the old key may be retired already;
//! - the control plane says how the key is with every answer to the snapshot poll
//!   ([`ReceiptKeys::heard`]). When it does not answer, the node keeps signing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use ed25519_dalek::{SigningKey, VerifyingKey};
use lgw_config::signed_receipt::{
    StoredKey, new_key, private_jwk, public_jwk, registration_proof, thumbprint,
};
use lgw_config::{Secret, secret_file};
use lgw_egress::outbound::OwnClient;
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use tokio::sync::Notify;

/// The `kid` of the key of this node, in its snapshot requests.
pub const KEY_HEADER: &str = "x-gateway-receipt-key";
/// The state of that key, in the answers.
pub const STATUS_HEADER: &str = "x-gateway-receipt-key-status";

/// Longest wait for the answer of a registration. With the clocks of the nodes it must stay
/// within the leeway a verifier grants after a retirement (60 seconds).
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// How often to ask again a control plane that does not know the registration.
const ASK_AGAIN: Duration = Duration::from_secs(300);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// A key the control plane has confirmed.
pub struct Signing {
    pub kid: String,
    pub key: SigningKey,
}

/// The receipt key of the node. The default has none and never gets one: a node without a
/// control plane or without a data directory does not sign.
#[derive(Default)]
pub struct ReceiptKeys {
    /// What the requests read; everything else is behind `state`.
    signing: RwLock<Option<Arc<Signing>>>,
    state: Mutex<State>,
    /// There is a key to register.
    wake: Notify,
    /// The key to name in the snapshot requests is another one.
    renamed: Notify,
}

#[derive(Default)]
struct State {
    /// `<snapshot>.receipt-key`; `None` when this node does not sign.
    file: Option<PathBuf>,
    current: Option<StoredKey>,
    /// To be registered: a new key, or `current` when the control plane lost it.
    pending: Option<SigningKey>,
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    PathBuf::from(p)
}

fn next(file: &Path) -> PathBuf {
    beside(file, ".next")
}

/// The key in a file, if there is one. The error never quotes the content.
fn read(path: &Path) -> Result<Option<StoredKey>, String> {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let jwk: Value = serde_json::from_slice(&raw).map_err(|_| "not JSON".to_string())?;
    StoredKey::from_jwk(&jwk)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl ReceiptKeys {
    /// Reads the key next to the disk copy of the snapshot. A registered one signs from
    /// now, also with the control plane down. A file that cannot be read is left alone and
    /// the node serves without signing: writing over it could destroy a good key.
    pub fn open(snapshot: &Path) -> Self {
        let file = beside(snapshot, ".receipt-key");
        let stored = read(&file).and_then(|current| match read(&next(&file))? {
            Some(StoredKey::Pair(key)) => Ok((current, Some(key))),
            Some(StoredKey::Retired(_)) => Err("the next key has no private part".to_string()),
            None => Ok((current, None)),
        });
        let (current, pending) = match stored {
            Ok(keys) => keys,
            Err(e) => {
                tracing::error!(path = %file.display(), error = %e, "the receipt key cannot be read: receipts are not signed; to start again with a new key, delete the file and the one ending in .next, then restart");
                return Self::default();
            }
        };
        let keys = Self::default();
        if let (Some(StoredKey::Pair(key)), None) = (&current, &pending) {
            keys.sign_with(key);
        }
        *keys.state.lock().expect("receipt key lock poisoned") = State {
            file: Some(file),
            current,
            pending,
        };
        keys
    }

    /// The key to sign with, if there is one now.
    pub fn signing(&self) -> Option<Arc<Signing>> {
        self.signing.read().expect("signing lock poisoned").clone()
    }

    fn sign_with(&self, key: &SigningKey) {
        let kid = thumbprint(&key.verifying_key());
        tracing::info!(kid, "receipts are signed with this key");
        *self.signing.write().expect("signing lock poisoned") = Some(Arc::new(Signing {
            kid,
            key: key.clone(),
        }));
    }

    fn stop(&self) -> Option<Arc<Signing>> {
        self.signing.write().expect("signing lock poisoned").take()
    }

    /// Stops signing without giving up the key: the control plane decides whether it starts
    /// again.
    pub fn pause(&self, why: &str) {
        if let Some(s) = self.stop() {
            tracing::warn!(kid = %s.kid, why, "receipts are not signed for now");
        }
    }

    /// The `kid` the node names in its snapshot requests: also of a retired key, so that an
    /// administrator can ask for a new one.
    pub fn named(&self) -> Option<String> {
        let state = self.state.lock().expect("receipt key lock poisoned");
        state.current.as_ref().map(|k| thumbprint(&k.public()))
    }

    /// Waits until the key to name changes. A snapshot request sent before says nothing of the
    /// new one, and could stay open for 30 seconds.
    pub async fn renamed(&self) {
        self.renamed.notified().await;
    }

    /// What the control plane says of the key `named` in a request; `None` when its answer
    /// has no state, because it is older than the keys and would refuse the events too.
    pub fn heard(&self, named: &str, status: Option<&str>) {
        let mut state = self.state.lock().expect("receipt key lock poisoned");
        // The registration in progress decides, and an answer about the key of before says
        // nothing about this one.
        if state.pending.is_some() {
            return;
        }
        let Some(current) = state
            .current
            .clone()
            .filter(|k| thumbprint(&k.public()) == named)
        else {
            return;
        };
        match (status, current) {
            (Some("rotate"), _) => {
                tracing::info!(kid = named, "a new receipt key was requested");
                self.create(&mut state);
            }
            // Without the private part there is nothing else to do.
            (_, StoredKey::Retired(_)) => {}
            (Some("active"), StoredKey::Pair(key)) => {
                if self.signing().is_none() {
                    self.sign_with(&key);
                }
            }
            (Some("unknown"), StoredKey::Pair(key)) => {
                self.pause("the control plane does not have the key: registering it again");
                state.pending = Some(key);
                self.wake.notify_one();
            }
            (Some("retired"), StoredKey::Pair(key)) => {
                tracing::error!(
                    kid = named,
                    "the receipt key of this node was retired or revoked, or another node uses the same token: receipts are not signed until an administrator asks for a new key"
                );
                self.destroy(&mut state, key.verifying_key());
            }
            (_, StoredKey::Pair(_)) => self.pause("the control plane does not say how the key is"),
        }
    }

    /// Makes a new key to register. The old one keeps signing until the registration.
    fn create(&self, state: &mut State) {
        let Some(file) = &state.file else { return };
        let key = new_key();
        let path = next(file);
        // On disk first: a key registered and then lost would be one more in the public list.
        if let Err(e) = secret_file::write(&path, &private_jwk(&key).to_string()) {
            tracing::error!(path = %path.display(), error = %e, "cannot write a new receipt key");
            return;
        }
        state.pending = Some(key);
        self.wake.notify_one();
    }

    /// The key to register, if any. A node that never had one makes it here.
    fn to_register(&self) -> Option<SigningKey> {
        let mut state = self.state.lock().expect("receipt key lock poisoned");
        if state.current.is_none() && state.pending.is_none() {
            self.create(&mut state);
        }
        state.pending.clone()
    }

    /// The control plane confirmed `key`: from now on it is the one of the node, and the
    /// private part of the one before is gone.
    fn registered(&self, key: SigningKey) {
        let mut state = self.state.lock().expect("receipt key lock poisoned");
        if let Some(file) = &state.file {
            let same = matches!(&state.current, Some(StoredKey::Pair(k)) if *k == key);
            let kept = if same {
                remove(&next(file))
            } else {
                std::fs::rename(next(file), file)
            };
            // The next start registers the same key again and ends the work.
            if let Err(e) = kept {
                tracing::error!(path = %file.display(), error = %e, "cannot replace the receipt key on disk");
            }
        }
        self.sign_with(&key);
        state.current = Some(StoredKey::Pair(key));
        state.pending = None;
        self.renamed.notify_one();
    }

    /// The control plane refused `key` for good.
    fn refused(&self, key: &SigningKey) {
        let mut state = self.state.lock().expect("receipt key lock poisoned");
        let key = key.verifying_key();
        tracing::error!(
            kid = thumbprint(&key),
            "the control plane refused the receipt key of this node: receipts are not signed until an administrator asks for a new key"
        );
        self.destroy(&mut state, key);
        self.renamed.notify_one();
    }

    /// Stops signing and leaves on disk only the public part of `key`.
    fn destroy(&self, state: &mut State, key: VerifyingKey) {
        self.stop();
        state.pending = None;
        state.current = Some(StoredKey::Retired(key));
        let Some(file) = &state.file else { return };
        let gone = secret_file::write(file, &public_jwk(&key).to_string())
            .and_then(|()| remove(&next(file)));
        if let Err(e) = gone {
            tracing::error!(path = %file.display(), error = %e, "cannot delete the private part of a retired receipt key: delete the file by hand");
        }
    }
}

/// Where the node registers its key.
pub struct Target {
    /// `<control plane>/distribution/v1/receipt-key`.
    pub url: String,
    pub token: Secret,
}

enum Answer {
    Registered,
    Refused,
    /// Not now: why, and when to ask again (`None`: soon, waiting longer each time).
    Not(String, Option<Duration>),
}

async fn register(client: &reqwest::Client, to: &Target, key: &SigningKey) -> Answer {
    let proof = registration_proof(key, to.token.expose());
    let sent = client
        .put(&to.url)
        .header(AUTHORIZATION, format!("Bearer {}", to.token.expose()))
        .json(&json!({"proof": proof}))
        .send()
        .await;
    let res = match sent {
        Ok(res) => res,
        Err(e) => return Answer::Not(e.to_string(), None),
    };
    match res.status() {
        StatusCode::NO_CONTENT => Answer::Registered,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Answer::Not(
            "the control plane is older than the receipt keys".into(),
            Some(ASK_AGAIN),
        ),
        s if s.is_client_error() => {
            let problem: Value = res.json().await.unwrap_or_default();
            // Only this code deletes the key: a 409 can also come from something in between.
            if s == StatusCode::CONFLICT && problem["code"] == "receipt_key_refused" {
                return Answer::Refused;
            }
            Answer::Not(
                format!("the control plane answered {s} {}", problem["code"]),
                Some(ASK_AGAIN),
            )
        }
        s => Answer::Not(format!("the control plane answered {s}"), None),
    }
}

/// Runs forever: registers a key whenever there is one to register.
pub async fn run(keys: Arc<ReceiptKeys>, to: Target) {
    let clients =
        OwnClient::new(|b| b.timeout(ANSWER_WITHIN)).expect("static client configuration");
    let mut backoff = Duration::from_secs(1);
    loop {
        let Some(key) = keys.to_register() else {
            // The timeout is for a disk that could not take the first key.
            let _ = tokio::time::timeout(ASK_AGAIN, keys.wake.notified()).await;
            continue;
        };
        match register(clients.to(&to.url).await, &to, &key).await {
            Answer::Registered => keys.registered(key),
            Answer::Refused => keys.refused(&key),
            Answer::Not(why, wait) => {
                keys.pause("the new key is not registered yet");
                let wait = wait.unwrap_or(backoff);
                tracing::warn!(
                    why,
                    retry_in_s = wait.as_secs(),
                    "receipt key not registered"
                );
                tokio::time::sleep(wait).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        }
        backoff = Duration::from_secs(1);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::os::unix::fs::PermissionsExt;

    use axum::extract::State as Shared;
    use axum::http::HeaderMap;
    use axum::response::{IntoResponse, Response};
    use axum::routing::put;
    use axum::{Json, Router};
    use lgw_config::signed_receipt::verify_registration;

    use super::*;

    const TOKEN: &str = "lgw_node_fixture-not-a-secret-0001";

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let name = format!("lgw-key-{}", uuid::Uuid::now_v7().simple());
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn open(&self) -> ReceiptKeys {
            ReceiptKeys::open(&self.0.join("snapshot.json"))
        }

        fn file(&self) -> PathBuf {
            self.0.join("snapshot.json.receipt-key")
        }

        /// Everything on disk, to look for a private part.
        fn content(&self) -> String {
            std::fs::read_dir(&self.0)
                .unwrap()
                .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
                .collect()
        }

        /// A node whose first key is registered.
        fn registered(&self) -> (ReceiptKeys, SigningKey) {
            let keys = self.open();
            let key = keys.to_register().unwrap();
            keys.registered(key.clone());
            (keys, key)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn kid(key: &SigningKey) -> String {
        thumbprint(&key.verifying_key())
    }

    fn private(key: &SigningKey) -> String {
        private_jwk(key)["d"].as_str().unwrap().to_string()
    }

    fn signs_with(keys: &ReceiptKeys) -> Option<String> {
        keys.signing().map(|s| s.kid.clone())
    }

    /// A control plane that answers registrations with a list, the last one repeated, after
    /// checking the proof of possession.
    #[derive(Default)]
    struct Fake {
        answers: Mutex<VecDeque<(u16, &'static str)>>,
        seen: Mutex<Vec<String>>,
    }

    async fn answer(
        Shared(fake): Shared<Arc<Fake>>,
        h: HeaderMap,
        Json(body): Json<Value>,
    ) -> Response {
        assert_eq!(h["authorization"], format!("Bearer {TOKEN}"));
        let key = verify_registration(body["proof"].as_str().unwrap(), TOKEN).unwrap();
        fake.seen.lock().unwrap().push(thumbprint(&key));
        let mut answers = fake.answers.lock().unwrap();
        let (status, code) = match answers.len() {
            1 => answers[0],
            _ => answers.pop_front().unwrap(),
        };
        let status = StatusCode::from_u16(status).unwrap();
        (status, Json(json!({"code": code}))).into_response()
    }

    async fn control_plane(answers: &[(u16, &'static str)]) -> (Arc<Fake>, Target) {
        let fake = Arc::new(Fake::default());
        fake.answers.lock().unwrap().extend(answers);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/distribution/v1/receipt-key",
            listener.local_addr().unwrap()
        );
        let app = Router::new()
            .route("/distribution/v1/receipt-key", put(answer))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let token = Secret::new(TOKEN);
        (fake, Target { url, token })
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    }

    #[tokio::test]
    async fn a_node_signs_only_after_its_key_is_registered_and_keeps_it() {
        let dir = Dir::new();
        // The control plane fails once: the node tries again with the same key.
        let (fake, to) = control_plane(&[(503, ""), (204, "")]).await;
        let keys = Arc::new(dir.open());
        assert_eq!((signs_with(&keys), keys.named()), (None, None));
        let running = tokio::spawn(run(keys.clone(), to));
        until("refused once", || fake.seen.lock().unwrap().len() == 1).await;
        assert_eq!(signs_with(&keys), None);
        assert!(!dir.file().exists(), "only a registered key has the file");
        until("registered", || keys.signing().is_some()).await;
        running.abort();
        let mine = signs_with(&keys).unwrap();
        assert_eq!(*fake.seen.lock().unwrap(), [mine.clone(), mine.clone()]);
        assert_eq!(keys.named(), Some(mine.clone()));

        // One file, for the user of the node only.
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        let mode = std::fs::metadata(dir.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // A restart signs at once, whatever the control plane does.
        assert_eq!(signs_with(&dir.open()), Some(mine));
    }

    #[tokio::test]
    async fn the_answers_to_a_registration() {
        let key = new_key();
        let client = reqwest::Client::new();
        for (status, code, expected) in [
            (204, "", "registered"),
            (409, "receipt_key_refused", "refused"),
            // From something in between: the key stays.
            (409, "", "later"),
            (404, "not_found", "later"),
            (422, "receipt_key_proof_invalid", "later"),
            (401, "unauthorized", "later"),
            (500, "", "soon"),
            (503, "", "soon"),
        ] {
            let (_, to) = control_plane(&[(status, code)]).await;
            let got = match register(&client, &to, &key).await {
                Answer::Registered => "registered",
                Answer::Refused => "refused",
                Answer::Not(_, Some(_)) => "later",
                Answer::Not(_, None) => "soon",
            };
            assert_eq!(got, expected, "{status} {code}");
        }
        let nobody = Target {
            url: "http://127.0.0.1:9/".into(),
            token: Secret::new(TOKEN),
        };
        let got = register(&client, &nobody, &key).await;
        assert!(matches!(got, Answer::Not(_, None)));
    }

    /// While the control plane has not answered, the old key may be retired already.
    #[tokio::test]
    async fn a_rotation_without_an_answer_stops_the_old_key_too() {
        let dir = Dir::new();
        let (keys, old) = dir.registered();
        let keys = Arc::new(keys);
        let (fake, to) = control_plane(&[(503, ""), (204, "")]).await;
        let running = tokio::spawn(run(keys.clone(), to));
        keys.heard(&kid(&old), Some("rotate"));
        until("no signature", || keys.signing().is_none()).await;
        until("the new key", || keys.signing().is_some()).await;
        running.abort();
        let new = signs_with(&keys).unwrap();
        assert_ne!(new, kid(&old));
        assert_eq!(*fake.seen.lock().unwrap(), [new.clone(), new]);
    }

    #[test]
    fn a_rotation_destroys_the_old_key_once_the_new_one_is_registered() {
        let dir = Dir::new();
        let (keys, old) = dir.registered();
        keys.heard(&kid(&old), Some("rotate"));
        // The registration is on its way: the old key signs, and nothing else is heard.
        assert_eq!(signs_with(&keys), Some(kid(&old)));
        let new = keys.to_register().unwrap();
        assert_ne!(new, old);
        for status in [Some("rotate"), Some("retired"), None] {
            keys.heard(&kid(&old), status);
            assert_eq!(signs_with(&keys), Some(kid(&old)));
            assert!(keys.to_register().unwrap() == new);
        }
        // A restart in the middle: the same key to register, and no signature until then.
        let restarted = dir.open();
        assert_eq!(signs_with(&restarted), None);
        assert!(restarted.to_register().unwrap() == new);

        restarted.registered(new.clone());
        assert_eq!(signs_with(&restarted), Some(kid(&new)));
        assert_eq!(restarted.named(), Some(kid(&new)));
        assert!(restarted.to_register().is_none());
        assert!(!dir.content().contains(&private(&old)));
        assert_eq!(signs_with(&dir.open()), Some(kid(&new)));
        // An answer about the key of before, still on its way, changes nothing.
        restarted.heard(&kid(&old), Some("retired"));
        assert_eq!(signs_with(&restarted), Some(kid(&new)));
    }

    #[test]
    fn a_retired_key_is_destroyed_and_only_a_rotation_brings_another() {
        let dir = Dir::new();
        let (keys, key) = dir.registered();
        keys.heard(&kid(&key), Some("retired"));
        assert!(!dir.content().contains(&private(&key)));
        // Not even a control plane restored from before the revocation, or a restart.
        for keys in [keys, dir.open()] {
            for status in [Some("active"), Some("unknown"), Some("retired"), None] {
                keys.heard(&kid(&key), status);
                assert_eq!(signs_with(&keys), None, "{status:?}");
                assert!(keys.to_register().is_none(), "{status:?}");
            }
            assert_eq!(keys.named(), Some(kid(&key)), "an admin can still ask");
        }
        let keys = dir.open();
        keys.heard(&kid(&key), Some("rotate"));
        let new = keys.to_register().unwrap();
        assert_eq!(signs_with(&keys), None);
        keys.registered(new.clone());
        assert_eq!(signs_with(&keys), Some(kid(&new)));
    }

    /// `409`: the last key was revoked, and nobody asked for another one.
    #[test]
    fn a_refused_key_is_destroyed() {
        let dir = Dir::new();
        let keys = dir.open();
        let key = keys.to_register().unwrap();
        keys.refused(&key);
        assert!(!dir.content().contains(&private(&key)));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        for keys in [keys, dir.open()] {
            assert_eq!(signs_with(&keys), None);
            assert!(keys.to_register().is_none(), "it does not try another one");
        }
    }

    #[test]
    fn a_key_the_control_plane_lost_is_registered_again() {
        let dir = Dir::new();
        let (keys, key) = dir.registered();
        keys.heard(&kid(&key), Some("unknown"));
        assert_eq!(signs_with(&keys), None, "until it is registered");
        let again = keys.to_register().unwrap();
        assert!(again == key);
        keys.registered(again);
        assert_eq!(signs_with(&keys), Some(kid(&key)));
        assert_eq!(signs_with(&dir.open()), Some(kid(&key)));
    }

    #[test]
    fn an_older_control_plane_or_a_refused_token_only_pauses() {
        let dir = Dir::new();
        let (keys, key) = dir.registered();
        let pauses: [&dyn Fn(); 3] = [
            &|| keys.heard(&kid(&key), None),
            &|| keys.heard(&kid(&key), Some("something new")),
            &|| keys.pause("the node token was refused"),
        ];
        for pause in pauses {
            pause();
            assert_eq!(signs_with(&keys), None);
            assert!(dir.content().contains(&private(&key)));
            keys.heard("another", Some("active"));
            assert_eq!(signs_with(&keys), None);
            keys.heard(&kid(&key), Some("active"));
            assert_eq!(signs_with(&keys), Some(kid(&key)));
        }
    }

    #[test]
    fn a_file_that_is_not_a_key_is_left_alone() {
        for (suffix, content) in [
            ("", "not json".to_string()),
            ("", "{}".to_string()),
            (".next", public_jwk(&new_key().verifying_key()).to_string()),
        ] {
            let dir = Dir::new();
            std::fs::write(beside(&dir.file(), suffix), &content).unwrap();
            let keys = dir.open();
            assert_eq!(signs_with(&keys), None);
            assert!(keys.to_register().is_none());
            assert_eq!(dir.content(), content);
        }
        // Without a data directory there is never a key.
        assert!(ReceiptKeys::default().to_register().is_none());
    }
}
