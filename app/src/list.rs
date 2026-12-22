//! The first screen: every note, plus the settings, backup and restore. Holding a note selects it,
//! so that several can be deleted at once.

use crate::lock;
use crate::note::Note;
use crate::store::Store;
use crate::theme::{self, Theme};
use crate::ui::{self, MATCH, PACKAGE, Ui, WRAP, call, call_super, native, new};
use jni::errors::{Error, Result};
use jni::objects::{Global, JByteArray, JObject, JString, Weak};
use jni::sys::{jboolean, jint, jlong};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use std::sync::Mutex;

const LIST: jint = 1;
const NEW_NOTE: jint = 2;
const NEW_CHECKLIST: jint = 3;
const BACKUP: jint = 4;
const RESTORE: jint = 5;
const THEME: jint = 6;
const LOCK: jint = 7;

/// `BACKUP` or `RESTORE`, and the file that was picked for it. Picking a file leaves the app, which
/// locks it, and nothing may be read or written until it is unlocked again.
static PICKED: Mutex<Option<(jint, Global<JObject<'static>>)>> = Mutex::new(None);

/// Result of a finished backup or restore, on its way from the worker to the UI thread.
static MESSAGE: Mutex<Option<String>> = Mutex::new(None);

/// The newest list screen. Changing the theme replaces the screen, and a backup or restore that
/// was started on the old one has to report to the new one. The reference is weak so that it does
/// not keep a closed screen in memory.
static SCREEN: Mutex<Option<Weak<JObject<'static>>>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onCreate<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    state: JObject<'l>,
) {
    native(env, |env| {
        theme::apply(env, &this)?;
        call_super!(env, this, "onCreate", "(Landroid/os/Bundle;)V", &state)?;
        lock::hide_from_recents(env, &this)?;
        // Some launchers start a second copy on top of an open note. Closing it shows the note
        // again, and means there is never more than one editor per note.
        if !call!(env, this, "isTaskRoot", "()Z")?.z()? {
            call!(env, this, "finish", "()V")?;
            return Ok(());
        }
        put(&SCREEN, env.new_weak_ref(&this)?);
        build(env, &this)
    })
}

fn build(env: &mut Env, this: &JObject) -> Result<()> {
    let ui = Ui::new(env, this)?;
    let root = ui.root(env)?;

    let title = ui.label(env, "JAFNA", 24.0)?;
    let locked = lock::is_on(env, this)?;
    let lock = ui.button(env, LOCK, if locked { "Lock: on" } else { "Lock: off" })?;
    let theme = ui.button(env, THEME, "Theme")?;
    let backup = ui.button(env, BACKUP, "Back up")?;
    let restore = ui.button(env, RESTORE, "Restore")?;
    let buttons = ui.bar(env, &[(&lock, 0.0), (&theme, 0.0), (&backup, 0.0), (&restore, 0.0)])?;
    let header = ui.bar(env, &[(&title, 1.0), (&buttons, 0.0)])?;
    ui::add(env, &root, &header, MATCH, WRAP, 0.0)?;

    let list = new!(env, "android/widget/ListView", "(Landroid/content/Context;)V", this)?;
    call!(env, list, "setId", "(I)V", LIST)?;
    call!(env, list, "setOnItemClickListener", "(Landroid/widget/AdapterView$OnItemClickListener;)V", this)?;
    call!(
        env,
        list,
        "setMultiChoiceModeListener",
        "(Landroid/widget/AbsListView$MultiChoiceModeListener;)V",
        this,
    )?;
    ui::add(env, &root, &list, MATCH, 0, 1.0)?;
    let empty = ui.label(env, "No notes yet.", 16.0)?;
    ui::add(env, &root, &empty, MATCH, 0, 1.0)?;
    call!(env, list, "setEmptyView", "(Landroid/view/View;)V", &empty)?;

    let note = ui.button(env, NEW_NOTE, "New note")?;
    let checklist = ui.button(env, NEW_CHECKLIST, "New checklist")?;
    for button in [&note, &checklist] {
        call!(env, button, "setTextSize", "(F)V", 18.0_f32)?;
        call!(env, button, "setMinHeight", "(I)V", ui.dp(64.0))?;
    }
    let footer = ui.bar(env, &[(&note, 1.0), (&checklist, 1.0)])?;
    ui::add(env, &root, &footer, MATCH, WRAP, 0.0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onStart<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        call_super!(env, this, "onStart", "()V")?;
        lock::started(env, &this)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onResume<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        call_super!(env, this, "onResume", "()V")?;
        refresh(env, &this)?;
        lock::resumed(env, &this)?;
        if !lock::is_locked(env, &this)?
            && let Some((request, uri)) = take(&PICKED)
        {
            transfer(env, &this, request, uri)?;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onStop<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        call_super!(env, this, "onStop", "()V")?;
        lock::stopped(env, &this)
    })
}

/// Ends the selection, if there is one. From here on, holding a note starts a new one.
fn select_none(env: &mut Env, list: &JObject) -> Result<()> {
    const CHOICE_MODE_MULTIPLE_MODAL: jint = 3;
    call!(env, list, "setChoiceMode", "(I)V", CHOICE_MODE_MULTIPLE_MODAL)?;
    Ok(())
}

/// Reads the notes from disk and shows them.
fn refresh(env: &mut Env, this: &JObject) -> Result<()> {
    let Some(list) = ui::find(env, this, LIST)? else {
        return Ok(());
    };
    // The selection is a list of positions, and those may belong to other notes in a moment.
    select_none(env, &list)?;
    let (notes, unreadable) = match ui::store(env, this)?.load_all() {
        Ok(loaded) => (loaded.notes, loaded.unreadable),
        Err(e) => return ui::toast(env, this, &format!("Could not read your notes: {e}")),
    };

    let rows = new!(env, "java/util/ArrayList", "()V")?;
    for note in &notes {
        // JNI keeps every Java object we touch alive until its frame ends, and older Android
        // versions allow only 512 of them. A frame per row keeps that number small.
        env.with_local_frame(16, |env| add_row(env, &rows, note))?;
    }
    let string = env.find_class(jni_str!("java/lang/String"))?;
    let column = JString::from_str(env, "title")?;
    let columns = env.new_object_array(1, &string, &column)?;
    let views = env.new_int_array(1)?;
    const TEXT1: jint = 0x0102_0014;
    views.set_region(env, 0, &[TEXT1])?;
    // A line of text that changes colour when it is selected.
    const SIMPLE_LIST_ITEM_ACTIVATED_1: jint = 0x0109_0016;
    let adapter = new!(
        env,
        "android/widget/SimpleAdapter",
        "(Landroid/content/Context;Ljava/util/List;I[Ljava/lang/String;[I)V",
        this,
        &rows,
        SIMPLE_LIST_ITEM_ACTIVATED_1,
        &columns,
        &views,
    )?;

    // A new adapter scrolls to the top, so carry the position over.
    let position = call!(env, list, "onSaveInstanceState", "()Landroid/os/Parcelable;")?.l()?;
    call!(env, list, "setAdapter", "(Landroid/widget/ListAdapter;)V", &adapter)?;
    call!(env, list, "onRestoreInstanceState", "(Landroid/os/Parcelable;)V", &position)?;

    if unreadable > 0 {
        ui::toast(env, this, &format!("{unreadable} damaged note(s) could not be read"))?;
    }
    Ok(())
}

fn add_row(env: &mut Env, rows: &JObject, note: &Note) -> Result<()> {
    let row = new!(env, "java/util/HashMap", "()V")?;
    for (key, value) in [("title", note.content.label()), ("id", note.id.to_string())] {
        let key = JString::from_str(env, key)?;
        let value = JString::from_str(env, value)?;
        call!(env, row, "put", "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;", &key, &value)?;
    }
    call!(env, rows, "add", "(Ljava/lang/Object;)Z", &row)?;
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onItemClick<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    list: JObject<'l>,
    _view: JObject<'l>,
    position: jint,
    _row: jlong,
) {
    native(env, |env| {
        let id = id_at(env, &list, position)?;
        open(env, &this, id, false)
    })
}

/// The note in a row of the list.
fn id_at(env: &mut Env, list: &JObject, position: jint) -> Result<i64> {
    let row = call!(env, list, "getItemAtPosition", "(I)Ljava/lang/Object;", position)?.l()?;
    let key = JString::from_str(env, "id")?;
    let id = call!(env, row, "get", "(Ljava/lang/Object;)Ljava/lang/Object;", &key)?.l()?;
    ui::to_string(env, &id)?.parse().map_err(|_| Error::ParseFailed("a row without a note".into()))
}

/// A note was held, so Android wants to show the bar for the selection. True means go ahead.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onCreateActionMode<'l>(
    env: EnvUnowned<'l>,
    _this: JObject<'l>,
    _mode: JObject<'l>,
    menu: JObject<'l>,
) -> jboolean {
    native(env, |env| {
        let delete = JString::from_str(env, "Delete")?;
        let item =
            call!(env, menu, "add", "(Ljava/lang/CharSequence;)Landroid/view/MenuItem;", &delete)?.l()?;
        const SHOW_AS_ACTION_ALWAYS: jint = 2;
        call!(env, item, "setShowAsAction", "(I)V", SHOW_AS_ACTION_ALWAYS)?;
        Ok(true)
    })
}

/// Android insists on this method. False means the bar did not change.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onPrepareActionMode<'l>(
    _env: EnvUnowned<'l>,
    _this: JObject<'l>,
    _mode: JObject<'l>,
    _menu: JObject<'l>,
) -> jboolean {
    false
}

/// Android insists on this one too. The list clears its own selection.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onDestroyActionMode<'l>(
    _env: EnvUnowned<'l>,
    _this: JObject<'l>,
    _mode: JObject<'l>,
) {
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onItemCheckedStateChanged<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    mode: JObject<'l>,
    _position: jint,
    _row: jlong,
    _checked: jboolean,
) {
    native(env, |env| {
        let count = selected(env, &this)?.len();
        let title = JString::from_str(env, format!("{count} selected"))?;
        call!(env, mode, "setTitle", "(Ljava/lang/CharSequence;)V", &title)?;
        Ok(())
    })
}

/// Delete, the only button in the bar.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onActionItemClicked<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    _mode: JObject<'l>,
    _item: JObject<'l>,
) -> jboolean {
    native(env, |env| {
        let count = selected(env, &this)?.len();
        ui::confirm_delete(env, &this, &format!("Delete {}?", plural(count)))?;
        Ok(true)
    })
}

/// The positions of the selected notes.
fn selected(env: &mut Env, this: &JObject) -> Result<Vec<jint>> {
    let Some(list) = ui::find(env, this, LIST)? else {
        return Ok(Vec::new());
    };
    // Android keeps a position and a flag for every note that was ever tapped.
    let checked = call!(env, list, "getCheckedItemPositions", "()Landroid/util/SparseBooleanArray;")?.l()?;
    if checked.is_null() {
        return Ok(Vec::new());
    }
    let mut positions = Vec::new();
    for i in 0..call!(env, checked, "size", "()I")?.i()? {
        if call!(env, checked, "valueAt", "(I)Z", i)?.z()? {
            positions.push(call!(env, checked, "keyAt", "(I)I", i)?.i()?);
        }
    }
    Ok(positions)
}

fn delete_selected(env: &mut Env, this: &JObject) -> Result<()> {
    let Some(list) = ui::find(env, this, LIST)? else {
        return Ok(());
    };
    let store = ui::store(env, this)?;
    let mut problem = None;
    for position in selected(env, this)? {
        let id = env.with_local_frame(16, |env| id_at(env, &list, position))?;
        if let Err(e) = store.delete(id) {
            problem = Some(e);
        }
    }
    refresh(env, this)?;
    match problem {
        Some(e) => ui::toast(env, this, &format!("Could not delete everything: {e}")),
        None => Ok(()),
    }
}

fn open(env: &mut Env, this: &JObject, id: i64, checklist: bool) -> Result<()> {
    let intent = new!(env, "android/content/Intent", "()V")?;
    let class = JString::from_str(env, format!("{PACKAGE}.NoteActivity"))?;
    call!(
        env,
        intent,
        "setClassName",
        "(Landroid/content/Context;Ljava/lang/String;)Landroid/content/Intent;",
        this,
        &class,
    )?;
    let key = JString::from_str(env, "id")?;
    call!(env, intent, "putExtra", "(Ljava/lang/String;J)Landroid/content/Intent;", &key, id)?;
    let key = JString::from_str(env, "checklist")?;
    call!(env, intent, "putExtra", "(Ljava/lang/String;Z)Landroid/content/Intent;", &key, checklist)?;
    call!(env, this, "startActivity", "(Landroid/content/Intent;)V", &intent)?;
    Ok(())
}

/// `onClick(View)`: any button on the screen. Java allows several methods with one name, and JNI
/// tells them apart by adding the parameter types to the function name.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onClick__Landroid_view_View_2<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    view: JObject<'l>,
) {
    native(env, |env| {
        let id = call!(env, view, "getId", "()I")?.i()?;
        match id {
            NEW_NOTE | NEW_CHECKLIST => {
                let note = ui::store(env, &this)?.free_id();
                open(env, &this, note, id == NEW_CHECKLIST)
            }
            BACKUP | RESTORE => pick_file(env, &this, id),
            THEME => pick_theme(env, &this),
            LOCK => lock::switch(env, &this),
            lock::UNLOCK => lock::unlock(env, &this),
            _ => Ok(()),
        }
    })
}

fn pick_theme(env: &mut Env, this: &JObject) -> Result<()> {
    let char_sequence = env.find_class(jni_str!("java/lang/CharSequence"))?;
    let labels = env.new_object_array(Theme::ALL.len() as jint, &char_sequence, JObject::null())?;
    for (i, theme) in Theme::ALL.into_iter().enumerate() {
        let label = JString::from_str(env, theme.name())?;
        labels.set_element(env, i, &label)?;
    }
    let current = Theme::current(env, this)?;
    let checked = Theme::ALL.iter().position(|&t| t == current).map_or(-1, |i| i as jint);

    let builder = new!(env, "android/app/AlertDialog$Builder", "(Landroid/content/Context;)V", this)?;
    call!(
        env,
        builder,
        "setSingleChoiceItems",
        "([Ljava/lang/CharSequence;ILandroid/content/DialogInterface$OnClickListener;)Landroid/app/AlertDialog$Builder;",
        &labels,
        checked,
        this,
    )?;
    call!(env, builder, "show", "()Landroid/app/AlertDialog;")?;
    Ok(())
}

/// `onClick(DialogInterface, int)`: Delete was confirmed or a theme was picked.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onClick__Landroid_content_DialogInterface_2I<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    dialog: JObject<'l>,
    index: jint,
) {
    native(env, |env| {
        call!(env, dialog, "dismiss", "()V")?;
        // The dialog can still be open from before the app was locked.
        if lock::is_locked(env, &this)? {
            return Ok(());
        }
        const BUTTON_POSITIVE: jint = -1;
        if index == BUTTON_POSITIVE {
            return delete_selected(env, &this);
        }
        let Some(theme) = usize::try_from(index).ok().and_then(|i| Theme::ALL.get(i)) else {
            return Ok(());
        };
        if let Err(e) = theme.choose(env, &this)? {
            return ui::toast(env, &this, &format!("Could not save the theme: {e}"));
        }
        // Builds this screen again from scratch, now with the new colours.
        call!(env, this, "recreate", "()V")?;
        Ok(())
    })
}

/// Opens Android's own file picker. The user chooses the place, so no storage permission is
/// needed, and it works with an SD card or any cloud app they have installed.
fn pick_file(env: &mut Env, this: &JObject, request: jint) -> Result<()> {
    let (action, mime) = if request == BACKUP {
        ("android.intent.action.CREATE_DOCUMENT", "application/json")
    } else {
        // Not every file app knows the JSON type, so show everything and check the content.
        ("android.intent.action.OPEN_DOCUMENT", "*/*")
    };
    let action = JString::from_str(env, action)?;
    let intent = new!(env, "android/content/Intent", "(Ljava/lang/String;)V", &action)?;
    let category = JString::from_str(env, "android.intent.category.OPENABLE")?;
    call!(env, intent, "addCategory", "(Ljava/lang/String;)Landroid/content/Intent;", &category)?;
    let mime = JString::from_str(env, mime)?;
    call!(env, intent, "setType", "(Ljava/lang/String;)Landroid/content/Intent;", &mime)?;
    if request == BACKUP {
        let name = backup_name(env)?;
        let key = JString::from_str(env, "android.intent.extra.TITLE")?;
        call!(
            env,
            intent,
            "putExtra",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
            &key,
            &name,
        )?;
    }
    let started =
        call!(env, this, "startActivityForResult", "(Landroid/content/Intent;I)V", &intent, request);
    if started.is_err() {
        env.exception_clear();
        return ui::toast(env, this, "This device has no file picker.");
    }
    Ok(())
}

/// `notes-2026-12-31.json`, using the phone's own time zone.
fn backup_name<'l>(env: &mut Env<'l>) -> Result<JString<'l>> {
    let pattern = JString::from_str(env, "yyyy-MM-dd")?;
    let now = new!(env, "java/util/Date", "()V")?;
    let date = env
        .call_static_method(
            jni_str!("android/text/format/DateFormat"),
            jni_str!("format"),
            jni_sig!("(Ljava/lang/CharSequence;Ljava/util/Date;)Ljava/lang/CharSequence;"),
            &[(&pattern).into(), (&now).into()],
        )?
        .l()?;
    let date = ui::to_string(env, &date)?;
    JString::from_str(env, format!("notes-{date}.json"))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_onActivityResult<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    request: jint,
    result: jint,
    data: JObject<'l>,
) {
    native(env, |env| {
        call_super!(env, this, "onActivityResult", "(IILandroid/content/Intent;)V", request, result, &data)?;
        if lock::answered(env, &this, request, result == ui::RESULT_OK)? {
            return Ok(());
        }
        if result != ui::RESULT_OK || data.is_null() {
            return Ok(());
        }
        let uri = call!(env, data, "getData", "()Landroid/net/Uri;")?.l()?;
        if uri.is_null() {
            return Ok(());
        }

        // `onResume` comes right after this, and starts the work once the app is unlocked.
        put(&PICKED, (request, env.new_global_ref(&uri)?));
        Ok(())
    })
}

/// Backs up to, or restores from, the picked file. It may be in the cloud, and waiting for a
/// download on the UI thread would freeze the app, so a worker thread does it.
fn transfer(env: &mut Env, this: &JObject, request: jint, uri: Global<JObject<'static>>) -> Result<()> {
    let vm = env.get_java_vm()?;
    // Local references die when this method returns, so the thread gets a global one.
    let this = env.new_global_ref(this)?;
    std::thread::spawn(move || {
        vm.attach_current_thread(|env| -> Result<()> {
            let (this, uri): (&JObject, &JObject) = (this.as_obj(), uri.as_obj());
            let outcome = if request == BACKUP { back_up(env, this, uri) } else { restore(env, this, uri) };
            let message = outcome.unwrap_or_else(|e| {
                // Clears the Java exception too, and keeps its message for the user.
                let e = env.exception_catch().err().unwrap_or(e);
                let what = if request == BACKUP { "Backup" } else { "Restore" };
                format!("{what} failed. {}", reason(&e))
            });
            put(&MESSAGE, message);
            call!(env, this, "runOnUiThread", "(Ljava/lang/Runnable;)V", this)?;
            Ok(())
        })
    });
    Ok(())
}

fn put<T>(slot: &Mutex<Option<T>>, value: T) {
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
}

fn take<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Called on the UI thread when a backup or restore has finished.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_ListActivity_run<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        let newest = match take(&SCREEN) {
            Some(screen) => {
                let newest = screen.upgrade_local(env)?;
                put(&SCREEN, screen);
                newest
            }
            None => None,
        };
        let this = newest.unwrap_or(this);
        refresh(env, &this)?;
        match take(&MESSAGE) {
            Some(message) => ui::toast(env, &this, &message),
            None => Ok(()),
        }
    })
}

/// The useful part of an error, without the Java stack trace.
fn reason(error: &Error) -> String {
    match error {
        Error::CaughtJavaException { name, msg, .. } => format!("{name}: {msg}"),
        other => other.to_string(),
    }
}

fn plural(n: usize) -> String {
    format!("{n} note{}", if n == 1 { "" } else { "s" })
}

fn back_up(env: &mut Env, this: &JObject, uri: &JObject) -> Result<String> {
    let loaded = match ui::store(env, this)?.load_all() {
        Ok(loaded) => loaded,
        Err(e) => return Ok(format!("Backup failed. {e}")),
    };
    let count = loaded.notes.len();
    let bytes = match Store::backup(loaded.notes) {
        Ok(bytes) => bytes,
        Err(e) => return Ok(format!("Backup failed. {e}")),
    };

    let resolver = call!(env, this, "getContentResolver", "()Landroid/content/ContentResolver;")?.l()?;
    // "wt" truncates, so replacing a longer file leaves nothing of it behind.
    let mode = JString::from_str(env, "wt")?;
    let stream = call!(
        env,
        resolver,
        "openOutputStream",
        "(Landroid/net/Uri;Ljava/lang/String;)Ljava/io/OutputStream;",
        uri,
        &mode,
    )?
    .l()?;
    let array = env.byte_array_from_slice(&bytes)?;
    call!(env, stream, "write", "([B)V", &array)?;
    // Errors can be held back until close, so it has to succeed before we report success.
    call!(env, stream, "close", "()V")?;

    Ok(match loaded.unreadable {
        0 => format!("Backed up {}", plural(count)),
        n => format!("Backed up {}, but {n} damaged note(s) could not be included", plural(count)),
    })
}

fn restore(env: &mut Env, this: &JObject, uri: &JObject) -> Result<String> {
    let resolver = call!(env, this, "getContentResolver", "()Landroid/content/ContentResolver;")?.l()?;
    let stream =
        call!(env, resolver, "openInputStream", "(Landroid/net/Uri;)Ljava/io/InputStream;", uri)?.l()?;
    // The picker shows every file, so do not try to load somebody's holiday video.
    const MAX_BYTES: usize = 64 * 1024 * 1024;
    const CHUNK: usize = 64 * 1024;
    let array: JByteArray = env.new_byte_array(CHUNK)?;
    let mut bytes = Vec::new();
    let mut chunk = vec![0_i8; CHUNK];
    loop {
        let n = call!(env, stream, "read", "([B)I", &array)?.i()?;
        // -1 means end of file.
        let Ok(n) = usize::try_from(n) else { break };
        array.get_region(env, 0, &mut chunk[..n])?;
        bytes.extend(chunk[..n].iter().map(|b| b.cast_unsigned()));
        if bytes.len() > MAX_BYTES {
            break;
        }
    }
    call!(env, stream, "close", "()V")?;
    if bytes.len() > MAX_BYTES {
        return Ok("Restore failed. That file is not a notes backup.".into());
    }

    Ok(match ui::store(env, this)?.restore(&bytes) {
        Ok(r) if r.skipped == 0 => format!("Restored {}", plural(r.added)),
        Ok(r) => format!("Restored {}, {} already here", plural(r.added), r.skipped),
        Err(e) => format!("Restore failed. {e}"),
    })
}
