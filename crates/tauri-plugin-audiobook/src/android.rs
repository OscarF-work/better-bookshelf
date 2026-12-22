use serde::{de::DeserializeOwned, Serialize};
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};

use crate::Result;

pub(crate) struct Bridge<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> Bridge<R> {
    pub fn new<C: DeserializeOwned>(_app: &AppHandle<R>, api: PluginApi<R, C>) -> Result<Self> {
        Ok(Self(api.register_android_plugin(
            "app.library.audiobook",
            "AudiobookPlugin",
        )?))
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        command: &str,
        args: impl Serialize,
    ) -> Result<T> {
        Ok(self.0.run_mobile_plugin_async(command, args).await?)
    }
}
