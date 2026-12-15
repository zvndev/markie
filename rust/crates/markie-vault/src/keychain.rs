//! One way into the platform credential store for every Markie crate that
//! keeps a secret: the vault's device key, Markie Cloud's sign-in and the
//! Google grant.
//!
//! On the Mac and the other desktops this is keyring v1, unchanged. keyring v1
//! has no iOS store, so on iPad every read and write failed. There, the entry
//! goes through keyring-core with the data protection keychain (the
//! `protected` Apple store). The access group comes from
//! `MARKIE_KEYCHAIN_ACCESS_GROUP` at build time, for example
//! `ABCDE12345.com.zvn.markie.rs`; without it the app's default group is used.
//! The group needs the `keychain-access-groups` entitlement on a signed build
//! (rust/ios/Markie.entitlements), which is an Apple account gate.

/// The entry for `account` under `service` in the platform credential store.
pub fn entry(service: &str, account: &str) -> keyring::Result<keyring::Entry> {
    #[cfg(target_os = "ios")]
    {
        ios::ensure_store()?;
        keyring_core::Entry::new(service, account).map(|inner| keyring::Entry { inner })
    }
    #[cfg(not(target_os = "ios"))]
    keyring::Entry::new(service, account)
}

/// Whether this platform has a credential store Markie can use.
pub fn available() -> bool {
    cfg!(any(target_os = "macos", target_os = "ios"))
}

#[cfg(target_os = "ios")]
mod ios {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    /// The build-time access group, or none for the app's default group.
    pub fn access_group() -> Option<&'static str> {
        option_env!("MARKIE_KEYCHAIN_ACCESS_GROUP").filter(|g| !g.is_empty())
    }

    /// Installs the data protection store as keyring-core's default, once.
    pub fn ensure_store() -> keyring::Result<()> {
        static RESULT: OnceLock<Result<(), String>> = OnceLock::new();
        RESULT
            .get_or_init(|| {
                let mut config = HashMap::new();
                if let Some(group) = access_group() {
                    config.insert("access-group", group);
                }
                let store = apple_native_keyring_store::protected::Store::new_with_configuration(&config).map_err(|e| e.to_string())?;
                keyring_core::set_default_store(store);
                Ok(())
            })
            .clone()
            .map_err(|_| keyring::Error::NoDefaultStore)
    }
}
