use serde::Serialize;
use tauri::{command, AppHandle, Manager, Runtime};

use crate::platform::Bridge;
use crate::{LoadRequest, Millis, Result, SavedPositions, SleepMode, State};

// All async: Kotlin answers on the main thread, where a plain command would be
// waiting for it.

/// Kotlin reads the arguments as an object, so "none" is `{}` rather than null.
#[derive(Serialize)]
struct NoArgs {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeekArgs {
    position_ms: Millis,
}

#[derive(Serialize)]
struct SpeedArgs {
    speed: f64,
}

#[derive(Serialize)]
struct SleepArgs {
    mode: SleepMode,
    ms: Option<Millis>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClearArgs {
    book_id: i64,
    at: i64,
}

#[command]
pub(crate) async fn load<R: Runtime>(app: AppHandle<R>, request: LoadRequest) -> Result<State> {
    app.state::<Bridge<R>>().call("load", request).await
}

#[command]
pub(crate) async fn play<R: Runtime>(app: AppHandle<R>) -> Result<State> {
    app.state::<Bridge<R>>().call("play", NoArgs {}).await
}

#[command]
pub(crate) async fn pause<R: Runtime>(app: AppHandle<R>) -> Result<State> {
    app.state::<Bridge<R>>().call("pause", NoArgs {}).await
}

#[command]
pub(crate) async fn stop<R: Runtime>(app: AppHandle<R>) -> Result<State> {
    app.state::<Bridge<R>>().call("stop", NoArgs {}).await
}

#[command]
pub(crate) async fn seek<R: Runtime>(app: AppHandle<R>, position_ms: Millis) -> Result<State> {
    app.state::<Bridge<R>>()
        .call("seek", SeekArgs { position_ms })
        .await
}

#[command]
pub(crate) async fn set_speed<R: Runtime>(app: AppHandle<R>, speed: f64) -> Result<State> {
    app.state::<Bridge<R>>()
        .call("setSpeed", SpeedArgs { speed })
        .await
}

#[command]
pub(crate) async fn set_sleep<R: Runtime>(
    app: AppHandle<R>,
    mode: SleepMode,
    ms: Option<Millis>,
) -> Result<State> {
    app.state::<Bridge<R>>()
        .call("setSleep", SleepArgs { mode, ms })
        .await
}

#[command]
pub(crate) async fn get_state<R: Runtime>(app: AppHandle<R>) -> Result<State> {
    app.state::<Bridge<R>>().call("getState", NoArgs {}).await
}

#[command]
pub(crate) async fn saved_positions<R: Runtime>(app: AppHandle<R>) -> Result<SavedPositions> {
    app.state::<Bridge<R>>()
        .call("savedPositions", NoArgs {})
        .await
}

#[command]
pub(crate) async fn clear_saved<R: Runtime>(
    app: AppHandle<R>,
    book_id: i64,
    at: i64,
) -> Result<()> {
    app.state::<Bridge<R>>()
        .call::<serde::de::IgnoredAny>("clearSaved", ClearArgs { book_id, at })
        .await?;
    Ok(())
}
