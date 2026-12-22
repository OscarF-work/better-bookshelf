use std::marker::PhantomData;

use serde::{de::DeserializeOwned, Serialize};
use tauri::plugin::PluginApi;
use tauri::{AppHandle, Runtime};

use crate::{Error, Result};

pub(crate) struct Bridge<R: Runtime>(PhantomData<fn() -> R>);

impl<R: Runtime> Bridge<R> {
    pub fn new<C: DeserializeOwned>(_app: &AppHandle<R>, _api: PluginApi<R, C>) -> Result<Self> {
        Ok(Self(PhantomData))
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        _command: &str,
        _args: impl Serialize,
    ) -> Result<T> {
        Err(Error::Unsupported)
    }
}
