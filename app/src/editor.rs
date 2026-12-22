//! The second screen: one note, as text or as a checklist.
//!
//! There is no save button. The note is written within a few seconds of a change and whenever the
//! screen is left. While nobody changes anything, nothing runs. The widgets and the file on disk
//! hold all the state, so nothing has to be kept in step on the Rust side.

use crate::note::{Body, Content, Item};
use crate::ui::{self, HORIZONTAL, MATCH, Ui, VERTICAL, WRAP, call, call_super, native, new};
use crate::{lock, theme};
use jni::errors::Result;
use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jint, jlong};
use jni::{Env, EnvUnowned};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const TITLE: jint = 1;
/// The text of a text note. Checklists do not have this view.
const BODY: jint = 2;
/// The container of the checklist rows. Text notes do not have this view.
const ITEMS: jint = 3;
const BACK: jint = 4;
const TOGGLE: jint = 5;
const DELETE: jint = 6;
const ADD_ITEM: jint = 7;
const REMOVE_ITEM: jint = 8;

/// Position of each widget in a checklist row.
const ROW_CHECK: jint = 0;
const ROW_TEXT: jint = 1;

const AUTOSAVE_MS: jlong = 3000;

/// Whether a save is already on its way. Only one note is ever open, so one flag is enough.
static SAVE_PENDING: AtomicBool = AtomicBool::new(false);

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onCreate<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    state: JObject<'l>,
) {
    native(env, |env| {
        SAVE_PENDING.store(false, Relaxed);
        theme::apply(env, &this)?;
        call_super!(env, this, "onCreate", "(Landroid/os/Bundle;)V", &state)?;
        lock::hide_from_recents(env, &this)?;
        let id = note_id(env, &this)?;
        let (content, is_new) = match ui::store(env, &this)?.load(id) {
            Ok(Some(note)) => (note.content, false),
            Ok(None) => {
                let intent = call!(env, this, "getIntent", "()Landroid/content/Intent;")?.l()?;
                let key = JString::from_str(env, "checklist")?;
                let checklist =
                    call!(env, intent, "getBooleanExtra", "(Ljava/lang/String;Z)Z", &key, false)?.z()?;
                (Content::empty(checklist), true)
            }
            Err(e) => {
                ui::toast(env, &this, &format!("Could not open the note: {e}"))?;
                call!(env, this, "finish", "()V")?;
                return Ok(());
            }
        };

        // Open the keyboard for a new note, but not when somebody only wants to read.
        const STATE_HIDDEN: jint = 2;
        const STATE_VISIBLE: jint = 4;
        const ADJUST_RESIZE: jint = 16;
        let keyboard = if is_new { STATE_VISIBLE } else { STATE_HIDDEN };
        let window = call!(env, this, "getWindow", "()Landroid/view/Window;")?.l()?;
        call!(env, window, "setSoftInputMode", "(I)V", ADJUST_RESIZE | keyboard)?;
        build(env, &this, &content, is_new)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onStart<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        call_super!(env, this, "onStart", "()V")?;
        lock::started(env, &this)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onStop<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        call_super!(env, this, "onStop", "()V")?;
        lock::stopped(env, &this)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onResume<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        call_super!(env, this, "onResume", "()V")?;
        lock::resumed(env, &this)
    })
}

/// The answer from Android's unlock screen.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onActivityResult<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    request: jint,
    result: jint,
    data: JObject<'l>,
) {
    native(env, |env| {
        call_super!(env, this, "onActivityResult", "(IILandroid/content/Intent;)V", request, result, &data)?;
        lock::answered(env, &this, request, result == ui::RESULT_OK)?;
        Ok(())
    })
}

fn note_id(env: &mut Env, this: &JObject) -> Result<i64> {
    let intent = call!(env, this, "getIntent", "()Landroid/content/Intent;")?.l()?;
    let key = JString::from_str(env, "id")?;
    call!(env, intent, "getLongExtra", "(Ljava/lang/String;J)J", &key, 0_i64)?.j()
}

fn build(env: &mut Env, this: &JObject, content: &Content, is_new: bool) -> Result<()> {
    let ui = Ui::new(env, this)?;
    let root = ui.root(env)?;
    let is_list = matches!(content.body, Body::Checklist(_));

    let back = ui.button(env, BACK, "Back")?;
    let space = new!(env, "android/widget/Space", "(Landroid/content/Context;)V", this)?;
    let toggle = ui.button(env, TOGGLE, if is_list { "Make text" } else { "Make checklist" })?;
    let delete = ui.button(env, DELETE, "Delete")?;
    let buttons = ui.bar(env, &[(&toggle, 0.0), (&delete, 0.0)])?;
    let header = ui.bar(env, &[(&back, 0.0), (&space, 1.0), (&buttons, 0.0)])?;
    ui::add(env, &root, &header, MATCH, WRAP, 0.0)?;

    let scroll = new!(env, "android/widget/ScrollView", "(Landroid/content/Context;)V", this)?;
    call!(env, scroll, "setFillViewport", "(Z)V", true)?;
    ui::add(env, &root, &scroll, MATCH, 0, 1.0)?;
    let page = ui.linear(env, VERTICAL)?;
    call!(env, scroll, "addView", "(Landroid/view/View;)V", &page)?;

    let title = edit_text(env, &ui, "Title", &content.title, false)?;
    call!(env, title, "setId", "(I)V", TITLE)?;
    call!(env, title, "setTextSize", "(F)V", 22.0_f32)?;
    ui.pad(env, &title, 16.0, 8.0)?;
    ui::add(env, &page, &title, MATCH, WRAP, 0.0)?;

    match &content.body {
        Body::Text(text) => {
            let body = edit_text(env, &ui, "Note", text, true)?;
            call!(env, body, "setId", "(I)V", BODY)?;
            ui.pad(env, &body, 16.0, 8.0)?;
            // The weight makes it fill the screen, so a tap anywhere starts typing.
            ui::add(env, &page, &body, MATCH, WRAP, 1.0)?;
            if is_new {
                call!(env, body, "requestFocus", "()Z")?;
            }
        }
        Body::Checklist(items) => {
            let rows = ui.linear(env, VERTICAL)?;
            call!(env, rows, "setId", "(I)V", ITEMS)?;
            ui::add(env, &page, &rows, MATCH, WRAP, 0.0)?;
            for item in items {
                add_row(env, &ui, &rows, item, None)?;
            }
            let add = ui.button(env, ADD_ITEM, "+ Add item")?;
            ui::add(env, &page, &add, WRAP, WRAP, 0.0)?;
        }
    }
    Ok(())
}

fn edit_text<'l>(
    env: &mut Env<'l>,
    ui: &Ui,
    hint: &str,
    text: &str,
    multi_line: bool,
) -> Result<JObject<'l>> {
    const CLASS_TEXT: jint = 0x1;
    const CAP_SENTENCES: jint = 0x4000;
    const AUTO_CORRECT: jint = 0x8000;
    const MULTI_LINE: jint = 0x2_0000;
    const GRAVITY_TOP_START: jint = 0x0080_0033;
    const NO_FULLSCREEN: jint = 0x0200_0000;
    const ACTION_NEXT: jint = 5;

    let edit = new!(env, "android/widget/EditText", "(Landroid/content/Context;)V", ui.activity)?;
    // The note is already on disk. Android would also pass its text to the system whenever the app
    // goes to the background, and crash the app if that is more than about a megabyte.
    call!(env, edit, "setSaveEnabled", "(Z)V", false)?;
    let kind = CLASS_TEXT | CAP_SENTENCES | AUTO_CORRECT;
    if multi_line {
        call!(env, edit, "setInputType", "(I)V", kind | MULTI_LINE)?;
        call!(env, edit, "setImeOptions", "(I)V", NO_FULLSCREEN)?;
        call!(env, edit, "setGravity", "(I)V", GRAVITY_TOP_START)?;
    } else {
        // A "single line" input type gives the keyboard a Next key. Turning sideways scrolling
        // off afterwards still lets long text wrap.
        call!(env, edit, "setInputType", "(I)V", kind)?;
        call!(env, edit, "setImeOptions", "(I)V", NO_FULLSCREEN | ACTION_NEXT)?;
        call!(env, edit, "setHorizontallyScrolling", "(Z)V", false)?;
        call!(env, edit, "setMaxLines", "(I)V", jint::MAX)?;
    }
    call!(env, edit, "setBackground", "(Landroid/graphics/drawable/Drawable;)V", &JObject::null())?;
    let hint = JString::from_str(env, hint)?;
    call!(env, edit, "setHint", "(Ljava/lang/CharSequence;)V", &hint)?;
    call!(env, edit, "setMinHeight", "(I)V", ui.dp(48.0))?;
    ui::set_text(env, &edit, text)?;
    // Listening starts after the text is in place, so opening a note does not count as a change.
    call!(env, edit, "addTextChangedListener", "(Landroid/text/TextWatcher;)V", ui.activity)?;
    Ok(edit)
}

/// Adds a checklist row at the end, or at `focus_at` with the cursor in it.
fn add_row(env: &mut Env, ui: &Ui, rows: &JObject, item: &Item, focus_at: Option<jint>) -> Result<()> {
    let this = ui.activity;
    // JNI keeps every Java object we touch alive until its frame ends, and older Android versions
    // allow only 512 of them. A frame per row keeps that number small.
    env.with_local_frame(32, |env| {
        let row = ui.linear(env, HORIZONTAL)?;
        ui.pad(env, &row, 8.0, 0.0)?;

        let check = new!(env, "android/widget/CheckBox", "(Landroid/content/Context;)V", this)?;
        call!(env, check, "setMinHeight", "(I)V", ui.dp(48.0))?;
        call!(env, check, "setMinWidth", "(I)V", ui.dp(48.0))?;
        call!(env, check, "setChecked", "(Z)V", item.done)?;
        call!(
            env,
            check,
            "setOnCheckedChangeListener",
            "(Landroid/widget/CompoundButton$OnCheckedChangeListener;)V",
            this,
        )?;
        ui::add(env, &row, &check, WRAP, WRAP, 0.0)?;

        let text = edit_text(env, ui, "Item", &item.text, false)?;
        call!(
            env,
            text,
            "setOnEditorActionListener",
            "(Landroid/widget/TextView$OnEditorActionListener;)V",
            this,
        )?;
        show_done(env, &text, item.done)?;
        ui::add(env, &row, &text, 0, WRAP, 1.0)?;

        let remove = ui.button(env, REMOVE_ITEM, "✕")?;
        call!(env, remove, "setMinWidth", "(I)V", ui.dp(48.0))?;
        let description = JString::from_str(env, "Remove item")?;
        call!(env, remove, "setContentDescription", "(Ljava/lang/CharSequence;)V", &description)?;
        ui::add(env, &row, &remove, WRAP, WRAP, 0.0)?;

        let index = focus_at.unwrap_or(-1);
        call!(env, rows, "addView", "(Landroid/view/View;I)V", &row, index)?;
        if focus_at.is_some() {
            call!(env, text, "requestFocus", "()Z")?;
            show_keyboard(env, this, &text)?;
        }
        Ok(())
    })
}

fn show_keyboard(env: &mut Env, this: &JObject, view: &JObject) -> Result<()> {
    let name = JString::from_str(env, "input_method")?;
    let manager =
        call!(env, this, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &name)?.l()?;
    const SHOW_IMPLICIT: jint = 1;
    call!(env, manager, "showSoftInput", "(Landroid/view/View;I)Z", view, SHOW_IMPLICIT)?;
    Ok(())
}

/// Ticked items are struck through and faded.
fn show_done(env: &mut Env, text: &JObject, done: bool) -> Result<()> {
    const STRIKE_THROUGH: jint = 0x10;
    let flags = call!(env, text, "getPaintFlags", "()I")?.i()?;
    let (flags, alpha) =
        if done { (flags | STRIKE_THROUGH, 0.5_f32) } else { (flags & !STRIKE_THROUGH, 1.0) };
    call!(env, text, "setPaintFlags", "(I)V", flags)?;
    call!(env, text, "setAlpha", "(F)V", alpha)?;
    Ok(())
}

/// Reads the note back out of the widgets. `None` once the note has been deleted.
fn collect(env: &mut Env, this: &JObject) -> Result<Option<Content>> {
    let Some(title) = ui::find(env, this, TITLE)? else {
        return Ok(None);
    };
    let title = ui::get_text(env, &title)?;
    let body = if let Some(body) = ui::find(env, this, BODY)? {
        Body::Text(ui::get_text(env, &body)?)
    } else if let Some(rows) = ui::find(env, this, ITEMS)? {
        let count = call!(env, rows, "getChildCount", "()I")?.i()?;
        let mut items = Vec::new();
        for i in 0..count {
            env.with_local_frame(16, |env| read_row(env, &rows, i, &mut items))?;
        }
        Body::Checklist(items)
    } else {
        return Ok(None);
    };
    Ok(Some(Content { title, body }))
}

fn read_row(env: &mut Env, rows: &JObject, index: jint, items: &mut Vec<Item>) -> Result<()> {
    let row = child(env, rows, index)?;
    let check = child(env, &row, ROW_CHECK)?;
    let text = child(env, &row, ROW_TEXT)?;
    let done = call!(env, check, "isChecked", "()Z")?.z()?;
    // Pasting several lines into one item gives several items. Blank ones are not kept.
    let text = ui::get_text(env, &text)?;
    items.extend(
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| Item { text: line.into(), done }),
    );
    Ok(())
}

fn child<'l>(env: &mut Env<'l>, parent: &JObject, index: jint) -> Result<JObject<'l>> {
    call!(env, parent, "getChildAt", "(I)Landroid/view/View;", index)?.l()
}

fn save(env: &mut Env, this: &JObject, leaving: bool) -> Result<()> {
    // There is nothing to read once the note has been deleted.
    let Some(content) = collect(env, this)? else {
        return Ok(());
    };
    let id = note_id(env, this)?;
    let store = ui::store(env, this)?;
    // An empty note is only thrown away on leaving, not while it is being rewritten.
    let saved = if leaving && content.is_empty() { store.delete(id) } else { store.save(id, content) };
    if let Err(e) = saved {
        ui::toast(env, this, &format!("Could not save: {e}"))?;
    }
    Ok(())
}

/// Called after every change. The first one starts the timer and the rest wait for it. Restarting
/// it each time would mean that somebody who types without a pause is never saved.
fn changed(env: &mut Env, this: &JObject) -> Result<()> {
    if !SAVE_PENDING.swap(true, Relaxed) {
        let view = decor_view(env, this)?;
        call!(env, view, "postDelayed", "(Ljava/lang/Runnable;J)Z", this, AUTOSAVE_MS)?;
    }
    Ok(())
}

fn decor_view<'l>(env: &mut Env<'l>, this: &JObject) -> Result<JObject<'l>> {
    let window = call!(env, this, "getWindow", "()Landroid/view/Window;")?.l()?;
    call!(env, window, "getDecorView", "()Landroid/view/View;")?.l()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onPause<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        let view = decor_view(env, &this)?;
        call!(env, view, "removeCallbacks", "(Ljava/lang/Runnable;)Z", &this)?;
        SAVE_PENDING.store(false, Relaxed);
        save(env, &this, true)?;
        call_super!(env, this, "onPause", "()V")?;
        Ok(())
    })
}

/// The autosave timer has run out.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_run<'l>(env: EnvUnowned<'l>, this: JObject<'l>) {
    native(env, |env| {
        SAVE_PENDING.store(false, Relaxed);
        save(env, &this, false)
    })
}

/// The text of the title, the note or a checklist item changed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_afterTextChanged<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    _text: JObject<'l>,
) {
    native(env, |env| changed(env, &this))
}

/// `TextWatcher` insists on this method. There is nothing to do before a change.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_beforeTextChanged<'l>(
    _env: EnvUnowned<'l>,
    _this: JObject<'l>,
    _text: JObject<'l>,
    _start: jint,
    _count: jint,
    _after: jint,
) {
}

/// `TextWatcher` insists on this one too. `afterTextChanged` does the work.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onTextChanged<'l>(
    _env: EnvUnowned<'l>,
    _this: JObject<'l>,
    _text: JObject<'l>,
    _start: jint,
    _before: jint,
    _count: jint,
) {
}

/// `onClick(View)`: any button on the screen. Java allows several methods with one name, and JNI
/// tells them apart by adding the parameter types to the function name.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onClick__Landroid_view_View_2<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    view: JObject<'l>,
) {
    native(env, |env| {
        match call!(env, view, "getId", "()I")?.i()? {
            BACK => {
                call!(env, this, "finish", "()V")?;
            }
            TOGGLE => {
                if let Some(mut content) = collect(env, &this)? {
                    content.body = content.body.toggled();
                    build(env, &this, &content, false)?;
                    changed(env, &this)?;
                }
            }
            DELETE => ui::confirm_delete(env, &this, "Delete this note?")?,
            lock::UNLOCK => lock::unlock(env, &this)?,
            ADD_ITEM => {
                if let Some(rows) = ui::find(env, &this, ITEMS)? {
                    let end = call!(env, rows, "getChildCount", "()I")?.i()?;
                    add_empty_row(env, &this, &rows, end)?;
                }
            }
            REMOVE_ITEM => {
                let row = call!(env, view, "getParent", "()Landroid/view/ViewParent;")?.l()?;
                if let Some(rows) = ui::find(env, &this, ITEMS)? {
                    call!(env, rows, "removeView", "(Landroid/view/View;)V", &row)?;
                    changed(env, &this)?;
                }
            }
            _ => {}
        }
        Ok(())
    })
}

fn add_empty_row(env: &mut Env, this: &JObject, rows: &JObject, index: jint) -> Result<()> {
    let item = Item { text: String::new(), done: false };
    let ui = Ui::new(env, this)?;
    add_row(env, &ui, rows, &item, Some(index))
}

/// `onClick(DialogInterface, int)`: the Delete button of the confirmation. Cancel has no listener.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onClick__Landroid_content_DialogInterface_2I<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    _dialog: JObject<'l>,
    _button: jint,
) {
    native(env, |env| {
        // The question can still be open from before the app was locked.
        if lock::is_locked(env, &this)? {
            return Ok(());
        }
        let id = note_id(env, &this)?;
        if let Err(e) = ui::store(env, &this)?.delete(id) {
            return ui::toast(env, &this, &format!("Could not delete: {e}"));
        }
        // With the widgets gone, `onPause` has nothing to save and cannot bring the note back.
        let blank = new!(env, "android/view/View", "(Landroid/content/Context;)V", &this)?;
        call!(env, this, "setContentView", "(Landroid/view/View;)V", &blank)?;
        call!(env, this, "finish", "()V")?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onCheckedChanged<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    check: JObject<'l>,
    done: jboolean,
) {
    native(env, |env| {
        let row = call!(env, check, "getParent", "()Landroid/view/ViewParent;")?.l()?;
        let text = child(env, &row, ROW_TEXT)?;
        show_done(env, &text, done)?;
        changed(env, &this)
    })
}

/// Next on the screen keyboard, or Enter on a real one, in a checklist item: start another item
/// below. True means handled.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jafna_app_NoteActivity_onEditorAction<'l>(
    env: EnvUnowned<'l>,
    this: JObject<'l>,
    text: JObject<'l>,
    _action: jint,
    event: JObject<'l>,
) -> jboolean {
    native(env, |env| {
        // A real key arrives twice, going down and coming up. Adding the row on the way down would
        // send the second half to the new row, and Android would then move the focus off it.
        const ACTION_DOWN: jint = 0;
        if !event.is_null() && call!(env, event, "getAction", "()I")?.i()? == ACTION_DOWN {
            return Ok(true);
        }
        if !ui::get_text(env, &text)?.trim().is_empty()
            && let Some(rows) = ui::find(env, &this, ITEMS)?
        {
            let row = call!(env, text, "getParent", "()Landroid/view/ViewParent;")?.l()?;
            let index = call!(env, rows, "indexOfChild", "(Landroid/view/View;)I", &row)?.i()?;
            add_empty_row(env, &this, &rows, index + 1)?;
        }
        Ok(true)
    })
}
