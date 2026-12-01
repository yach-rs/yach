//! Platform-owned directories and credential stores.

use std::io::Error;
use std::path::PathBuf;
use std::sync::Arc;

use hades::utils::error::YachError;
use keyring_core::api::CredentialStore;
#[cfg(target_os = "android")]
use slint::android::AndroidApp;

#[cfg(target_os = "android")]
pub(crate) type Context = AndroidApp;

#[cfg(target_os = "ios")]
#[derive(Clone)]
pub(crate) struct Context;

#[derive(Clone)]
pub(super) struct Roots {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Roots {
    pub fn resolve(context: &Context) -> Result<Self, YachError> {
        #[cfg(target_os = "android")]
        let base = context
            .internal_data_path()
            .ok_or(YachError::DataDirectoryUnavailable)?;
        #[cfg(target_os = "ios")]
        let base = {
            let _ = context;
            PathBuf::from(std::env::var_os("HOME").ok_or(YachError::DataDirectoryUnavailable)?).join("Library")
        };
        #[cfg(target_os = "android")]
        let (config, data, cache) = (
            base.join("yach/config"),
            base.join("yach/data"),
            base.join("yach/cache"),
        );
        #[cfg(target_os = "ios")]
        let (config, data, cache) = (
            base.join("Application Support/yach"),
            base.join("Application Support/me.yach"),
            base.join("Caches/me.yach"),
        );
        for path in [&config, &data, &cache] {
            std::fs::create_dir_all(path)?;
        }
        Ok(Self {
            config: config.canonicalize()?,
            data: data.canonicalize()?,
            cache: cache.canonicalize()?,
        })
    }
}

pub(super) fn store() -> Result<Arc<CredentialStore>, YachError> {
    #[cfg(target_os = "android")]
    let store = android_native_keyring_store::Store::new();
    #[cfg(target_os = "ios")]
    let store = apple_native_keyring_store::protected::Store::new();
    let store: Arc<CredentialStore> = store.map_err(Error::other)?;
    keyring_core::set_default_store(Arc::clone(&store));
    Ok(store)
}
