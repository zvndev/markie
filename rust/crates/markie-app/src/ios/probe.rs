//! Launch probes for the iPad simulator tests (rust/ios/UITests,
//! `MarkieSystemServicesTests`). GPUI draws no accessibility tree and gpui_ios
//! sends no key events yet, so a test cannot reach every command by touch.
//! `MARKIE_RS_IOS_PROBE`, a comma-separated list, runs steps after launch:
//!
//! - `action:<name>`: dispatches a GPUI action by name, as its menu item or
//!   shortcut would, for example `action:markie::Print`.
//! - `keychain-write`: writes a test secret through the real Markie Cloud,
//!   vault and Google stores, under test names that the app never reads.
//! - `keychain-read`: reads them back and shows what it found.
//! - `vault-create`: creates the vault with a test passphrase, if there is
//!   none, then turns on Face ID for it through the vault page's own keeper.
//!   The Face ID sheet comes up; the test matches a face with
//!   `notifyutil -p com.apple.BiometricKit_Sim.pearl.match`. Typing a
//!   passphrase by touch needs iOS text input in GPUI's fields (lane C).
//!
//! - `app-action:<name>`: dispatches an action at the app level, as the
//!   menu bar does, for actions the app handles itself (Help › Share Crash
//!   Log…), which cannot update the window from inside a window's dispatch.
//! - `blur`: takes focus from every element, so the on-screen keyboard
//!   goes away and a screenshot shows the whole page (the Word fidelity
//!   harness, `WordFidelityOTests`).
//! - `scroll:<points>`: scrolls whatever sits under the middle of the
//!   window down by that many points, as one precise pointer scroll, so a
//!   screenshot can show the next stretch of a long page exactly.
//! - `sleep:<ms>`: waits before the next step, so a test can type first.
//!   The safe-save test (`SafeSaveJTests`) then saves with
//!   `action:markie::Save`, because a Command-S from XCUITest waits for the
//!   app to go idle, which a paused save never lets it do.
//!
//! Debug builds only: a release build ignores the variable.
use gpui_kit::component::WindowExt as _;
use gpui_kit::{AnyWindowHandle, App};
use std::time::Duration;

const ORIGIN: &str = "https://ipad-probe.invalid";
const VAULT_SERVICE: &str = "Markie RS Vault probe";
const GOOGLE_SERVICE: &str = "Markie RS Google probe";

fn vault_id() -> String {
    markie_vault::envelope::encode_base64(&[7; 16])
}

fn write() -> String {
    use markie_cloud::tokens::Session;
    use markie_vault::device::SecretStore;
    let stamp = chrono::Utc::now().format("%H:%M:%S").to_string();
    let cloud = crate::workspace::account::shared_tokens()
        .put(
            ORIGIN,
            Some(&Session {
                token: format!("probe-{stamp}"),
                user_id: None,
            }),
        )
        .map_err(|e| e.to_string());
    let vault = markie_vault::device::KeychainSecretStore::new(VAULT_SERVICE)
        .put(&vault_id(), &[9; 32])
        .map_err(|_| "failed".to_string());
    let google = markie_google::tokens::GoogleKeychainStore::new(GOOGLE_SERVICE)
        .put(markie_google::tokens::ACCOUNT, b"probe-refresh")
        .map_err(|_| "failed".to_string());
    let show = |r: Result<(), String>| r.map_or_else(|e| format!("error {e}"), |_| "saved".into());
    format!(
        "Keychain written at {stamp}: Cloud {}, vault {}, Google {}",
        show(cloud),
        show(vault),
        show(google)
    )
}

fn read() -> String {
    use markie_vault::device::SecretStore;
    let cloud = match crate::workspace::account::shared_tokens().get(ORIGIN) {
        Ok(Some(s)) => format!("token {}", s.token),
        Ok(None) => "nothing".into(),
        Err(e) => format!("error {e}"),
    };
    let vault = markie_vault::device::KeychainSecretStore::new(VAULT_SERVICE)
        .get(&vault_id())
        .map_or("nothing".into(), |s| format!("{} bytes", s.len()));
    let google = markie_google::tokens::GoogleKeychainStore::new(GOOGLE_SERVICE)
        .get(markie_google::tokens::ACCOUNT)
        .map_or("nothing".into(), |s| {
            String::from_utf8_lossy(&s).into_owned()
        });
    format!("Keychain after relaunch: Cloud {cloud}, vault {vault}, Google {google}")
}

/// The test vault's passphrase. Only the simulator tests use it.
const VAULT_PASSPHRASE: &str = "correct horse battery staple ipad";

/// Creates the vault if needed, then enrolls Face ID on a thread of its own:
/// the enrolment waits for the Face ID sheet's answer.
fn vault_create() -> String {
    use markie_vault::{FileVaultStorage, VaultRepository};
    let path = crate::workspace::vault::vault_path();
    let mut repo = VaultRepository::new(FileVaultStorage::new(path.clone()));
    let created = if path.exists() {
        "kept"
    } else {
        match repo.create(VAULT_PASSPHRASE) {
            Ok(()) => "created",
            Err(e) => return format!("Vault not created: {e:?}"),
        }
    };
    std::thread::spawn(move || {
        let keeper = crate::workspace::vault::page_keeper();
        let result = repo.enroll_device(
            VAULT_PASSPHRASE,
            &*keeper as &dyn markie_vault::device::DeviceKeeper,
        );
        let line = format!("Vault Face ID enrolment: {result:?}");
        eprintln!("markie-rs: probe: {line}");
        use std::io::Write as _;
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(markie_core::paths::data_dir().join("ipad-probe.log"))
        {
            let _ = writeln!(log, "{line}");
        }
    });
    format!(
        "Vault {created}; {} is asking",
        markie_vault::device::biometric_name()
    )
}

pub fn run(window: AnyWindowHandle, cx: &mut App) {
    if !cfg!(debug_assertions) {
        return;
    }
    let Ok(steps) = std::env::var("MARKIE_RS_IOS_PROBE") else {
        return;
    };
    let steps: Vec<String> = steps
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        for step in steps {
            let message = match step.as_str() {
                "keychain-write" => Some(write()),
                "keychain-read" => Some(read()),
                "vault-create" => Some(vault_create()),
                s if s.starts_with("app-action:") => {
                    let name = &s["app-action:".len()..];
                    let _ = cx.update(|cx| match cx.build_action(name, None) {
                        Ok(action) => cx.dispatch_action(&*action),
                        Err(e) => eprintln!("markie-rs: probe action {name}: {e}"),
                    });
                    None
                }
                "blur" => {
                    let _ = window.update(cx, |_, window, cx| window.blur(cx));
                    None
                }
                s if s.starts_with("scroll:") => {
                    let points: f32 = s["scroll:".len()..].parse().unwrap_or(0.);
                    let _ = window.update(cx, |_, window, cx| {
                        use gpui_kit::{point, px, Modifiers, PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
                        let size = window.viewport_size();
                        let event = ScrollEvent {
                            position: point(size.width / 2., size.height / 2.),
                            delta: ScrollDelta::Pixels(point(px(0.), px(-points))),
                            modifiers: Modifiers::default(),
                            touch_phase: TouchPhase::Moved,
                            source: ScrollSource::Pointer,
                        };
                        window.dispatch_event(PlatformInput::Scroll(event), cx);
                    });
                    None
                }
                s if s.starts_with("sleep:") => {
                    let ms = s["sleep:".len()..].parse().unwrap_or(0);
                    cx.background_executor().timer(Duration::from_millis(ms)).await;
                    None
                }
                s if s.starts_with("action:") => {
                    let name = &s["action:".len()..];
                    let _ = window.update(cx, |_, window, cx| match cx.build_action(name, None) {
                        Ok(action) => window.dispatch_action(action, cx),
                        Err(e) => eprintln!("markie-rs: probe action {name}: {e}"),
                    });
                    None
                }
                other => Some(format!("Unknown probe step {other}")),
            };
            if let Some(message) = message {
                eprintln!("markie-rs: probe: {message}");
                // The tests read this file from the app's container.
                use std::io::Write as _;
                if let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(markie_core::paths::data_dir().join("ipad-probe.log"))
                {
                    let _ = writeln!(log, "{message}");
                }
                let _ = window.update(cx, |_, window, cx| window.push_notification(message, cx));
            }
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
        }
    })
    .detach();
}
