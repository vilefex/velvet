//! Secure storage for credentials.
//!
//! Access / refresh tokens and OAuth client secrets are never written to SQLite or to a backup.
//! The Swift app implements [`SecretStore`] on top of the iOS Keychain and hands it to the core
//! with `VelvetCore.setSecretStore`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use crate::error::{Result, VelvetError};

/// Key/value store for secrets (implemented in Swift with the Keychain).
#[uniffi::export(with_foreign)]
pub trait SecretStore: Send + Sync {
    fn get(&self, key: String) -> Option<String>;
    /// Returns `false` when the value could not be stored.
    fn set(&self, key: String, value: String) -> bool;
    fn remove(&self, key: String) -> bool;
}

/// Volatile store (tests, previews).
#[derive(Default)]
pub struct MemorySecretStore {
    map: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: String) -> Option<String> {
        self.map.lock().unwrap_or_else(|p| p.into_inner()).get(&key).cloned()
    }
    fn set(&self, key: String, value: String) -> bool {
        self.map.lock().unwrap_or_else(|p| p.into_inner()).insert(key, value);
        true
    }
    fn remove(&self, key: String) -> bool {
        self.map.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
        true
    }
}

/// Holder that lets the store be attached after the core was created.
#[derive(Default)]
pub struct Vault {
    store: RwLock<Option<Arc<dyn SecretStore>>>,
}

impl Vault {
    pub fn attach(&self, store: Arc<dyn SecretStore>) {
        *self.store.write().unwrap_or_else(|p| p.into_inner()) = Some(store);
    }

    fn store(&self) -> Result<Arc<dyn SecretStore>> {
        self.store
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| VelvetError::Auth("secure storage is not available".into()))
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.store()?.get(key.to_string()))
    }

    pub fn put(&self, key: &str, value: &str) -> Result<()> {
        if self.store()?.set(key.to_string(), value.to_string()) {
            Ok(())
        } else {
            Err(VelvetError::Auth("could not write to secure storage".into()))
        }
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        self.store()?.remove(key.to_string());
        Ok(())
    }
}
