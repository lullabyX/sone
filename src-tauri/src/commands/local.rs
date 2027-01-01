use crate::local::is_local_id;
use crate::local::library::{LibraryView, LocalLibrary, LocalTrack};
use crate::local::scan::ScanEvent;
use crate::settings_store::SettingsStore;
use crate::{AppState, SoneError};
use gtk::prelude::*;
use serde::Serialize;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, Mutex};

/// Held while a folder picker is open.
static PICKER: Mutex<()> = Mutex::const_new(());

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanProgress {
    read: usize,
    found: usize,
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_local_library(state: State<'_, AppState>) -> Result<LibraryView, SoneError> {
    let library = state.local.clone();
    blocking(move || library.view()).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_local_tracks(
    state: State<'_, AppState>,
    track_ids: Vec<u64>,
) -> Result<Vec<LocalTrack>, SoneError> {
    Ok(state.local.tracks(&track_ids))
}

/// False when the user cancelled.
#[tauri::command(rename_all = "camelCase")]
pub async fn pick_local_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    labels: PickerLabels,
) -> Result<bool, SoneError> {
    let Some(folder) = pick_folder(&app, labels).await? else {
        return Ok(false);
    };
    let library = state.local.clone();
    blocking(move || library.add_folder(&folder)).await??;
    send_library_changed(&app);
    start_scan(&app);
    Ok(true)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_local_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_id: u64,
) -> Result<(), SoneError> {
    let library = state.local.clone();
    blocking(move || library.remove_folder(folder_id)).await??;
    send_library_changed(&app);
    start_scan(&app);
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn scan_local_library(app: AppHandle) {
    start_scan(&app);
}

#[tauri::command(rename_all = "camelCase")]
pub async fn show_local_song(state: State<'_, AppState>, track_id: u64) -> Result<(), SoneError> {
    let song = state
        .local
        .song(track_id)
        .ok_or_else(|| not_found("unknown local song"))?;
    blocking(move || tauri_plugin_opener::reveal_item_in_dir(song.path()))
        .await?
        // Not the plugin's own message, which can name the file.
        .map_err(|_| SoneError::Io("could not show the song in the file manager".into()))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn delete_local_data(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), SoneError> {
    let library = state.local.clone();
    let settings = state.settings_store.clone();
    let deleted = blocking(move || {
        let cleared = library.clear();
        let forgotten = forget_last_local_track(&settings);
        cleared.and(forgotten)
    })
    .await;
    state.mcp_state.write().await.forget_local();
    // The cleared scan won't say so, and after an error the songs are gone too.
    send_library_changed(&app);
    deleted?
}

/// Reads a "local:" cover reference; anything unknown is a 404.
pub(super) async fn cover(
    library: Arc<LocalLibrary>,
    reference: String,
) -> Result<Vec<u8>, SoneError> {
    blocking(move || library.cover_bytes(&reference))
        .await?
        .ok_or_else(|| not_found("unknown local cover"))
}

fn start_scan(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if state.local.needs_scan() {
            state.local.scan(&|event| send_scan_event(&app, event));
        }
    });
}

fn send_scan_event(app: &AppHandle, event: ScanEvent) {
    match event {
        ScanEvent::Progress { read, found } => {
            let progress = ScanProgress { read, found };
            let _ = app.emit_to("main", "local-scan-progress", progress);
        }
        ScanEvent::Changed | ScanEvent::Done => send_library_changed(app),
    }
}

fn send_library_changed(app: &AppHandle) {
    let _ = app.emit_to("main", "local-library-changed", ());
}

fn forget_last_local_track(settings: &SettingsStore) -> Result<(), SoneError> {
    let last = settings.read()?.and_then(|saved| saved.last_track_id);
    if last.is_some_and(is_local_id) {
        settings.update(|saved| saved.last_track_id = None)?;
    }
    Ok(())
}

/// The dialog's texts, in the app's language.
#[derive(serde::Deserialize)]
pub struct PickerLabels {
    title: String,
    accept: String,
    cancel: String,
}

async fn pick_folder(
    app: &AppHandle,
    labels: PickerLabels,
) -> Result<Option<PathBuf>, SoneError> {
    let Ok(_open) = PICKER.try_lock() else {
        return Ok(None);
    };
    // Not on the main thread, which a drive that doesn't answer would block.
    let start = blocking(|| {
        let music = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Music);
        start_folder(music, gtk::glib::home_dir())
    })
    .await?;
    let (answer, picked) = oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || show_picker(&handle, &labels, &start, answer))?;
    Ok(picked.await.unwrap_or(None))
}

fn start_folder(music: Option<PathBuf>, home: PathBuf) -> PathBuf {
    music.filter(|folder| folder.is_dir()).unwrap_or(home)
}

fn show_picker(
    app: &AppHandle,
    labels: &PickerLabels,
    start: &Path,
    answer: oneshot::Sender<Option<PathBuf>>,
) {
    let parent = app
        .get_webview_window("main")
        .and_then(|window| window.gtk_window().ok());
    let chooser = gtk::FileChooserNative::new(
        Some(&labels.title),
        parent.as_ref(),
        gtk::FileChooserAction::SelectFolder,
        Some(&labels.accept),
        Some(&labels.cancel),
    );
    // GTK would start in "Recent", where nothing can be added. A portal may ignore this.
    chooser.set_current_folder(start);
    // GTK keeps no reference of its own, so the handler holds one until the response.
    let open = RefCell::new(Some((chooser.clone(), answer)));
    chooser.connect_response(move |chooser, response| {
        let Some((_chooser, answer)) = open.take() else {
            return;
        };
        let accepted = response == gtk::ResponseType::Accept;
        let _ = answer.send(accepted.then(|| chooser.filename()).flatten());
    });
    chooser.show();
}

/// Runs work that waits for the disk or D-Bus.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, SoneError> {
    tokio::task::spawn_blocking(work)
        .await
        // Not the panic message, which can name a file.
        .map_err(|_| SoneError::Io("the local library stopped on an internal error".into()))
}

pub(crate) fn not_found(what: &str) -> SoneError {
    SoneError::Api {
        status: 404,
        body: what.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Crypto;
    use crate::local::{song_id, LOCAL_ID_BASE};

    fn wav() -> Vec<u8> {
        let mut bytes = b"RIFF\x2c\x00\x00\x00WAVEfmt \x10\x00\x00\x00".to_vec();
        bytes.extend(b"\x01\x00\x01\x00\x40\x1f\x00\x00\x80\x3e\x00\x00\x02\x00\x10\x00");
        bytes.extend(b"data\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        bytes
    }

    #[tokio::test]
    async fn only_covers_of_indexed_songs_are_served() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("music");
        std::fs::create_dir(&music).unwrap();
        std::fs::write(music.join("a.wav"), wav()).unwrap();
        image::RgbImage::new(8, 8)
            .save(music.join("cover.png"))
            .unwrap();
        let library = LocalLibrary::open(dir.path().join("local"));
        library.add_folder(&music).unwrap();
        library.scan(&|_| {});

        let song = library.song(song_id(&music.join("a.wav"))).unwrap();
        let known = format!("local:{}/320", song.cover.unwrap());
        let bytes = cover(library.clone(), known).await.unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Jpeg
        );

        for unknown in [
            "local:0123456789abcdef/320",
            "local:../folders.json",
            "local:",
        ] {
            assert!(
                matches!(
                    cover(library.clone(), unknown.into()).await,
                    Err(SoneError::Api { status: 404, .. })
                ),
                "{unknown}"
            );
        }
    }

    #[test]
    fn the_picker_starts_in_music_or_else_at_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let music = home.join("Music");
        assert_eq!(start_folder(None, home.clone()), home);
        assert_eq!(start_folder(Some(music.clone()), home.clone()), home);
        std::fs::create_dir(&music).unwrap();
        assert_eq!(start_folder(Some(music.clone()), home), music);
    }

    #[test]
    fn only_a_local_last_track_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = SettingsStore::new(path.clone(), Arc::new(Crypto::for_tests()));
        forget_last_local_track(&settings).unwrap();
        assert!(!path.exists());

        for (saved, left) in [(LOCAL_ID_BASE, None), (7, Some(7))] {
            settings.update(|s| s.last_track_id = Some(saved)).unwrap();
            forget_last_local_track(&settings).unwrap();
            assert_eq!(settings.read().unwrap().unwrap().last_track_id, left);
        }
    }
}
