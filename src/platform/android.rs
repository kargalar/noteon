// JNI pointers are borrowed from AndroidActivity. Global references held by Bridge keep
// the Java activity alive until the native event loop returns.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

use eframe::egui;
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jobject};
use jni::{JNIEnv, JavaVM};
use winit::platform::android::activity::AndroidApp;

use crate::error::{Error, Result};

#[derive(Clone, Debug)]
pub struct VideoPreviewInfo {
    pub thumb_path: Option<PathBuf>,
    pub duration_ms: Option<u64>,
    pub size: Option<(u32, u32)>,
}

#[derive(Clone, Debug)]
pub enum VideoPreviewState {
    Loading,
    Ready(VideoPreviewInfo),
    Unavailable,
}

struct Bridge {
    vm: JavaVM,
    activity: GlobalRef,
    directory: PathBuf,
}

static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);
static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);
static IME: LazyLock<Mutex<crate::platform::ime::ImeBridgeState>> =
    LazyLock::new(|| Mutex::new(crate::platform::ime::ImeBridgeState::default()));
static SCAN: Mutex<Option<String>> = Mutex::new(None);
static CLIPBOARD_MEDIA: Mutex<Vec<(u64, PathBuf, Instant)>> = Mutex::new(Vec::new());
static PICKER: Mutex<Option<mpsc::SyncSender<Option<PathBuf>>>> = Mutex::new(None);
static VIDEO_PREVIEWS: LazyLock<Mutex<HashMap<String, Option<VideoPreviewInfo>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static ACTIVE: AtomicBool = AtomicBool::new(false);
static BACKGROUND_TOKEN: AtomicI64 = AtomicI64::new(0);
static BACKGROUND_IDLE: AtomicBool = AtomicBool::new(false);
static SYNC_WORKER: Mutex<Option<mpsc::Sender<crate::worker::Request>>> = Mutex::new(None);
static KEYBOARD: AtomicBool = AtomicBool::new(false);
static KEYBOARD_HIDDEN: AtomicBool = AtomicBool::new(false);
static WINDOW_INSETS: Mutex<[i32; 4]> = Mutex::new([0; 4]);

#[unsafe(no_mangle)]
pub fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    if let Err(error) = run(app) {
        log::error!("Noteon could not start: {error}");
    }
    *CONTEXT.lock().unwrap() = None;
    *BRIDGE.lock().unwrap() = None;
    ACTIVE.store(false, Ordering::Release);
}

fn run(app: AndroidApp) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
    let environment = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jobject) };
    let activity = environment.new_global_ref(activity)?;
    drop(environment);
    let directory = app
        .internal_data_path()
        .ok_or(Error::DataDirectory)?
        .join("workspace");
    *BRIDGE.lock().unwrap() = Some(Bridge {
        vm,
        activity,
        directory,
    });
    KEYBOARD.store(false, Ordering::Relaxed);
    let options = eframe::NativeOptions {
        android_app: Some(app),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        crate::config::APP_NAME,
        options,
        Box::new(|creation| {
            *CONTEXT.lock().unwrap() = Some(creation.egui_ctx.clone());
            Ok(Box::new(crate::app::NoteonApp::new(creation)))
        }),
    )?;
    Ok(())
}

pub fn data_directory() -> Option<PathBuf> {
    BRIDGE
        .lock()
        .unwrap()
        .as_ref()
        .map(|bridge| bridge.directory.clone())
}

fn call<T>(f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> jni::errors::Result<T>) -> Option<T> {
    let bridge = BRIDGE.lock().unwrap();
    let bridge = bridge.as_ref()?;
    let mut env = bridge.vm.attach_current_thread().ok()?;
    match f(&mut env, bridge.activity.as_obj()) {
        Ok(value) => Some(value),
        Err(error) => {
            let _ = env.exception_clear();
            log::warn!("Android integration: {error}");
            None
        }
    }
}

fn wake() {
    if is_active()
        && let Some(context) = CONTEXT.lock().unwrap().as_ref()
    {
        context.request_repaint();
    }
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub(crate) fn schedule_background_sync(paired: bool) {
    call(|env, activity| {
        env.call_method(
            activity,
            "setBackgroundSync",
            "(Z)V",
            &[JValue::Bool(paired.into())],
        )
        .map(|_| ())
    });
}

pub(crate) fn set_background_idle(idle: bool) {
    BACKGROUND_IDLE.store(idle, Ordering::Release);
}

pub(crate) fn set_sync_worker(worker: Option<mpsc::Sender<crate::worker::Request>>) {
    set_background_idle(false);
    *SYNC_WORKER.lock().unwrap() = worker;
}

pub(crate) fn background_sync_allowed(token: i64) -> bool {
    token != 0 && BACKGROUND_TOKEN.load(Ordering::Acquire) == token && !is_active()
}

pub(crate) fn background_apply_ready(token: i64) -> bool {
    background_sync_allowed(token) && BACKGROUND_IDLE.load(Ordering::Acquire)
}

pub(crate) fn background_apply(
    workspace: &Path,
    updates: Vec<crate::storage::sync_data::Update>,
    token: i64,
) -> Result<Vec<crate::storage::sync_data::Applied>> {
    let worker = SYNC_WORKER.lock().unwrap().clone();
    let Some(worker) = worker else {
        let bridge = BRIDGE.lock().unwrap();
        if bridge.is_some() || !background_sync_allowed(token) {
            return Err(Error::WorkerUnavailable);
        }
        return crate::storage::Repository::open_fast(workspace)?
            .apply_sync_batch(workspace.parent().ok_or(Error::DataDirectory)?, updates)
            .map(|batch| batch.results);
    };
    if !background_apply_ready(token) {
        return Err(Error::Invalid(
            "The workspace is busy. Sync will retry.".into(),
        ));
    }
    let timeout = Duration::from_secs(15);
    let (reply, result) = mpsc::sync_channel(1);
    worker
        .send(crate::worker::Request::Sync(Box::new(
            crate::sync::ApplyJob {
                updates,
                reply,
                expires: Instant::now() + timeout,
                background_token: Some(token),
            },
        )))
        .map_err(|_| Error::WorkerUnavailable)?;
    result
        .recv_timeout(timeout)
        .map_err(|_| Error::WorkerUnavailable)?
}

pub fn finish() {
    call(|env, activity| {
        env.call_method(activity, "finishNoteon", "()V", &[])
            .map(|_| ())
    });
}

pub fn device_name() -> Option<String> {
    call(|env, _| {
        let model = JString::from(
            env.get_static_field("android/os/Build", "MODEL", "Ljava/lang/String;")?
                .l()?,
        );
        Ok(env.get_string(&model)?.into())
    })
}

pub fn scan() {
    call(|env, activity| env.call_method(activity, "scanQr", "()V", &[]).map(|_| ()));
}

pub fn scan_result() -> Option<String> {
    SCAN.lock().unwrap().take()
}

pub fn show_media_gallery(items: &[(PathBuf, bool)], start_index: usize) {
    if items.is_empty() {
        return;
    }
    let clamped_index = start_index.min(items.len() - 1) as jint;
    call(|env, activity| {
        let string_class = env.find_class("java/lang/String")?;
        let empty = env.new_string("")?;
        let paths = env.new_object_array(items.len() as jint, string_class, &empty)?;
        let kinds = env.new_int_array(items.len() as jint)?;
        let kind_values: Vec<jint> = items
            .iter()
            .map(|(_, is_video)| if *is_video { 1 } else { 0 })
            .collect();
        env.set_int_array_region(&kinds, 0, &kind_values)?;
        for (index, (path, _)) in items.iter().enumerate() {
            let value = env.new_string(path.to_string_lossy().as_ref())?;
            env.set_object_array_element(&paths, index as jint, value)?;
        }
        let paths_obj: JObject<'_> = paths.into();
        let kinds_obj: JObject<'_> = kinds.into();
        env.call_method(
            activity,
            "openMediaViewer",
            "([Ljava/lang/String;[II)V",
            &[
                JValue::Object(&paths_obj),
                JValue::Object(&kinds_obj),
                JValue::Int(clamped_index),
            ],
        )?;
        Ok(())
    });
}

pub fn show_video(path: &Path) {
    show_media_gallery(&[(path.to_path_buf(), true)], 0);
}

pub fn open_file(path: &str) {
    activity_text("openFile", path);
}

pub fn share_file(path: &Path) {
    activity_text("shareFile", &path.to_string_lossy());
}

pub fn request_video_preview(path: &Path) {
    let key = path.to_string_lossy().into_owned();
    let should_request = {
        let mut previews = VIDEO_PREVIEWS.lock().unwrap();
        if previews.contains_key(&key) {
            false
        } else {
            previews.insert(key.clone(), None);
            true
        }
    };
    if should_request && !activity_text("extractVideoPreview", &key) {
        VIDEO_PREVIEWS.lock().unwrap().insert(
            key,
            Some(VideoPreviewInfo {
                thumb_path: None,
                duration_ms: None,
                size: None,
            }),
        );
    }
}

pub fn video_preview(path: &Path) -> VideoPreviewState {
    let key = path.to_string_lossy();
    let previews = VIDEO_PREVIEWS.lock().unwrap();
    match previews.get(key.as_ref()) {
        Some(Some(info)) => VideoPreviewState::Ready(info.clone()),
        Some(None) => VideoPreviewState::Loading,
        None => VideoPreviewState::Unavailable,
    }
}

fn activity_text(method: &str, text: &str) -> bool {
    call(|env, activity| {
        let value = env.new_string(text)?;
        env.call_method(
            activity,
            method,
            "(Ljava/lang/String;)V",
            &[JValue::Object(&value)],
        )?;
        Ok(())
    })
    .is_some()
}

pub fn update_keyboard(context: &egui::Context, had_text_focus: bool) -> bool {
    let sync_cmd = IME.lock().unwrap().reconcile_after_frame(context);
    if let Some(cmd) = sync_cmd {
        call(|env, activity| {
            let text = env.new_string(&cmd.text)?;
            env.call_method(
                activity,
                "syncEditorState",
                "(JJLjava/lang/String;III)V",
                &[
                    JValue::Long(cmd.widget_id as jlong),
                    JValue::Long(cmd.acked_revision as jlong),
                    JValue::Object(&text),
                    JValue::Int(cmd.sel_start_utf16 as jint),
                    JValue::Int(cmd.sel_end_utf16 as jint),
                    JValue::Int(cmd.flags as jint),
                ],
            )
            .map(|_| ())
        });
    }
    let allow = context.output(|out| out.ime.is_some());
    if !allow || !had_text_focus {
        KEYBOARD_HIDDEN.store(false, Ordering::Relaxed);
    }
    let requested = allow && !KEYBOARD_HIDDEN.load(Ordering::Relaxed);
    if KEYBOARD.swap(requested, Ordering::Relaxed) != requested {
        call(|env, activity| {
            env.call_method(
                activity,
                "setKeyboard",
                "(Z)V",
                &[JValue::Bool(requested as jboolean)],
            )
            .map(|_| ())
        });
    }
    context.output_mut(|out| {
        out.commands.retain(|command| match command {
            egui::OutputCommand::CopyText(text) => {
                activity_text("copyText", text);
                false
            }
            egui::OutputCommand::OpenUrl(url) => {
                activity_text("openUrl", &url.url);
                false
            }
            egui::OutputCommand::CopyImage(_) => true,
        });
    });
    allow
}

pub fn raw_input(context: &egui::Context, input: &mut egui::RawInput) {
    if KEYBOARD_HIDDEN.load(Ordering::Relaxed)
        && input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerButton { pressed: true, .. }))
    {
        KEYBOARD_HIDDEN.store(false, Ordering::Relaxed);
    }
    IME.lock().unwrap().apply_to_raw_input(context, input);
    let focused = clipboard_target(context);
    let mut stale = Vec::new();
    CLIPBOARD_MEDIA
        .lock()
        .unwrap()
        .retain(|(target, path, added)| {
            let keep = *target == focused && added.elapsed() < Duration::from_secs(5);
            if !keep {
                stale.push(path.clone());
            }
            keep
        });
    for path in stale {
        finish_import(&path);
    }
    let [left, top, right, bottom] = *WINDOW_INSETS.lock().unwrap();
    if let Some(screen) = input.screen_rect.as_mut() {
        let density = context.pixels_per_point();
        screen.min += egui::vec2(left as f32, top as f32) / density;
        screen.max -= egui::vec2(right as f32, bottom as f32) / density;
        screen.max.x = screen.max.x.max(screen.min.x + 120.0);
        screen.max.y = screen.max.y.max(screen.min.y + 120.0);
    }
}

fn clipboard_target(context: &egui::Context) -> u64 {
    context.memory(|memory| memory.focused().map_or(0, |id| id.value()))
}

pub fn take_clipboard_media(context: &egui::Context) -> Vec<PathBuf> {
    let focused = clipboard_target(context);
    if focused == 0 {
        return Vec::new();
    }
    let mut paths = Vec::new();
    CLIPBOARD_MEDIA.lock().unwrap().retain(|(target, path, _)| {
        if *target == focused {
            paths.push(path.clone());
            false
        } else {
            true
        }
    });
    paths
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeMediaTarget(
    _: JNIEnv,
    _: JObject,
) -> jlong {
    let context = CONTEXT.lock().unwrap().clone();
    context.as_ref().map_or(0, clipboard_target) as jlong
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeMedia(
    mut env: JNIEnv,
    _: JObject,
    target: jlong,
    path: JString,
) {
    if let Ok(value) = env.get_string(&path) {
        let path = PathBuf::from(String::from(value));
        if crate::domain::model::BlockKind::from_media_path(&path).is_none() {
            finish_import(&path);
            return;
        }
        CLIPBOARD_MEDIA
            .lock()
            .unwrap()
            .push((target as u64, path, Instant::now()));
        wake();
    }
}

pub struct FileDialog {
    extensions: String,
    file_name: String,
}

impl Default for FileDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl FileDialog {
    pub fn new() -> Self {
        Self {
            extensions: String::new(),
            file_name: String::new(),
        }
    }

    pub fn add_filter(mut self, _: &str, extensions: &[&str]) -> Self {
        self.extensions = extensions.join(",");
        self
    }

    pub fn set_file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = name.into();
        self
    }

    pub fn pick_file(self) -> Option<PathBuf> {
        self.select(false, false)
    }

    pub fn pick_image(self) -> Option<PathBuf> {
        self.select(false, true)
    }

    pub fn save_file(self) -> Option<PathBuf> {
        self.select(true, false)
    }

    fn select(self, save: bool, image: bool) -> Option<PathBuf> {
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut slot = PICKER.lock().unwrap();
            if slot.is_some() {
                return None;
            }
            *slot = Some(sender);
        }
        let started = call(|env, activity| {
            if image {
                env.call_method(activity, "chooseImage", "()V", &[])?;
                return Ok(());
            }
            let extensions = env.new_string(self.extensions)?;
            let file_name = env.new_string(self.file_name)?;
            env.call_method(
                activity,
                "chooseFile",
                "(ZLjava/lang/String;Ljava/lang/String;)V",
                &[
                    JValue::Bool(save as jboolean),
                    JValue::Object(&extensions),
                    JValue::Object(&file_name),
                ],
            )?;
            Ok(())
        })
        .is_some();
        let path = started
            .then(|| receiver.recv_timeout(Duration::from_secs(300)).ok())
            .flatten()
            .flatten();
        *PICKER.lock().unwrap() = None;
        path
    }
}

pub fn finish_import(path: &Path) {
    activity_text("clearImport", &path.to_string_lossy());
}

pub fn finish_export(path: &Path) -> Result<()> {
    let saved = call(|env, activity| {
        let path = env.new_string(path.to_string_lossy())?;
        env.call_method(
            activity,
            "finishExport",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&path)],
        )?
        .z()
    })
    .unwrap_or(false);
    if saved {
        Ok(())
    } else {
        Err(Error::Invalid(
            "Could not write to the selected Android document.".into(),
        ))
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeState(
    _: JNIEnv,
    _: JObject,
    active: jboolean,
) {
    ACTIVE.store(active != 0, Ordering::Release);
    if let Some(context) = CONTEXT.lock().unwrap().as_ref() {
        context.request_repaint();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_BackgroundSyncJob_nativeToken(
    _: JNIEnv,
    _: JObject,
    token: jlong,
    active: jboolean,
) {
    if active != 0 {
        BACKGROUND_TOKEN.store(token, Ordering::Release);
    } else {
        let _ = BACKGROUND_TOKEN.compare_exchange(token, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_BackgroundSyncJob_nativeSync(
    mut env: JNIEnv,
    _: JObject,
    directory: JString,
    token: jlong,
) {
    let Ok(directory) = env.get_string(&directory) else {
        return;
    };
    let directory = PathBuf::from(String::from(directory));
    if let Err(error) =
        crate::sync::run_background_mobile(&directory.join(crate::config::DATABASE_FILE), token)
        && background_sync_allowed(token)
    {
        log::debug!("Background sync: {error}");
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeInsets(
    _: JNIEnv,
    _: JObject,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    hidden: jboolean,
) {
    *WINDOW_INSETS.lock().unwrap() = [left, top, right, bottom].map(|value| value.max(0));
    if hidden != 0 {
        KEYBOARD_HIDDEN.store(true, Ordering::Relaxed);
        KEYBOARD.store(false, Ordering::Relaxed);
    }
    wake();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeVideoPreview(
    mut env: JNIEnv,
    _: JObject,
    source_path: JString,
    thumb_path: JString,
    duration_ms: jlong,
    width: jint,
    height: jint,
) {
    let Ok(source) = env.get_string(&source_path) else {
        return;
    };
    let source_key: String = source.into();
    let thumb = (!thumb_path.is_null())
        .then(|| env.get_string(&thumb_path).ok().map(String::from))
        .flatten()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let duration = (duration_ms >= 0).then_some(duration_ms as u64);
    let size = (width > 0 && height > 0).then_some((width as u32, height as u32));
    VIDEO_PREVIEWS.lock().unwrap().insert(
        source_key,
        Some(VideoPreviewInfo {
            thumb_path: thumb,
            duration_ms: duration,
            size,
        }),
    );
    wake();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeQr(
    mut env: JNIEnv,
    _: JObject,
    code: JString,
) {
    if let Ok(value) = env.get_string(&code) {
        *SCAN.lock().unwrap() = Some(value.into());
        wake();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeFile(
    mut env: JNIEnv,
    _: JObject,
    path: JString,
) {
    let value = if path.is_null() {
        None
    } else {
        env.get_string(&path)
            .ok()
            .map(|value| PathBuf::from(String::from(value)))
    };
    if let Some(sender) = PICKER.lock().unwrap().take() {
        let _ = sender.send(value);
    }
    wake();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeInput(
    mut env: JNIEnv,
    _: JObject,
    kind: jint,
    value: JString,
) {
    let text = (!value.is_null())
        .then(|| env.get_string(&value).ok().map(String::from))
        .flatten()
        .unwrap_or_default();
    let mut ime = IME.lock().unwrap();
    let push_key = |ime: &mut crate::platform::ime::ImeBridgeState, key| {
        for pressed in [true, false] {
            ime.push_event(egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    };
    match kind {
        0 => ime.push_event(egui::Event::Text(text)),
        1 => ime.push_event(egui::Event::Ime(egui::ImeEvent::Preedit(text))),
        2 => ime.push_event(egui::Event::Ime(egui::ImeEvent::Commit(text))),
        3 => push_key(&mut ime, egui::Key::Backspace),
        4 => push_key(&mut ime, egui::Key::Enter),
        5 => push_key(&mut ime, egui::Key::Escape),
        6 => ime.push_event(egui::Event::Paste(text)),
        7 => ime.push_event(egui::Event::Copy),
        8 => ime.push_event(egui::Event::Cut),
        9 => ime.push_event(egui::Event::Ime(egui::ImeEvent::Enabled)),
        10 => ime.push_event(egui::Event::Ime(egui::ImeEvent::Disabled)),
        11 => push_key(&mut ime, egui::Key::Delete),
        _ => {}
    }
    drop(ime);
    wake();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeImeSync(
    mut env: JNIEnv,
    _: JObject,
    widget_id: jlong,
    revision: jlong,
    value: JString,
    sel_start_utf16: jint,
    sel_end_utf16: jint,
) {
    let text = (!value.is_null())
        .then(|| env.get_string(&value).ok().map(String::from))
        .flatten()
        .unwrap_or_default();
    IME.lock()
        .unwrap()
        .push_sync(crate::platform::ime::ImeSyncUpdate {
            widget_id: widget_id as u64,
            revision,
            text,
            sel_start_utf16: sel_start_utf16.max(0) as usize,
            sel_end_utf16: sel_end_utf16.max(0) as usize,
        });
    wake();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kargalar_noteon_NoteonActivity_nativeKey(
    _: JNIEnv,
    _: JObject,
    code: jint,
    shift: jboolean,
    ctrl: jboolean,
) {
    let key = match code {
        1 => egui::Key::ArrowLeft,
        2 => egui::Key::ArrowRight,
        3 => egui::Key::ArrowUp,
        4 => egui::Key::ArrowDown,
        5 => egui::Key::Home,
        6 => egui::Key::End,
        7 => egui::Key::Backspace,
        8 => egui::Key::Delete,
        _ => return,
    };
    let modifiers = egui::Modifiers {
        shift: shift != 0,
        ctrl: ctrl != 0,
        command: ctrl != 0,
        ..Default::default()
    };
    let mut ime = IME.lock().unwrap();
    for pressed in [true, false] {
        ime.push_event(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
    }
    drop(ime);
    wake();
}
