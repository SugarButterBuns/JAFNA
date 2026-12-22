//! The optional app lock.
//!
//! Android asks for the fingerprint, face or passcode on its own screen and only tells the app
//! whether that worked. That needs no permission, and the app never sees any of them.
//!
//! The app counts as left when none of its screens is visible any more. It is locked from then on.

use crate::ui::{self, call, files_dir, new};
use jni::Env;
use jni::errors::Result;
use jni::objects::{JObject, JString};
use jni::sys::jint;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

/// The button that is shown instead of the notes while the app is locked.
pub const UNLOCK: jint = 100;

const REQUEST_UNLOCK: jint = 100;
const REQUEST_SWITCH: jint = 101;

/// Only counts while the lock is switched on. A new process starts out locked.
static LOCKED: AtomicBool = AtomicBool::new(true);
/// Android has already been asked, so do not ask again until the user taps Unlock or comes back.
static ASKED: AtomicBool = AtomicBool::new(false);
/// How many of the app's screens are visible.
static VISIBLE: AtomicI32 = AtomicI32::new(0);

/// The lock is on if this file exists.
fn setting(env: &mut Env, activity: &JObject) -> Result<PathBuf> {
    Ok(Path::new(&files_dir(env, activity)?).join("lock"))
}

pub fn is_on(env: &mut Env, activity: &JObject) -> Result<bool> {
    Ok(setting(env, activity)?.exists())
}

pub fn is_locked(env: &mut Env, activity: &JObject) -> Result<bool> {
    Ok(LOCKED.load(Relaxed) && is_on(env, activity)?)
}

/// Keeps the notes out of the pictures on the recent apps screen. For `onCreate`.
pub fn hide_from_recents(env: &mut Env, activity: &JObject) -> Result<()> {
    let on = is_on(env, activity)?;
    if ui::sdk(env)? >= 33 {
        call!(env, activity, "setRecentsScreenshotEnabled", "(Z)V", !on)?;
    } else if on {
        // Older versions can only do this together with blocking screenshots.
        const FLAG_SECURE: jint = 0x2000;
        let window = call!(env, activity, "getWindow", "()Landroid/view/Window;")?.l()?;
        call!(env, window, "addFlags", "(I)V", FLAG_SECURE)?;
    }
    Ok(())
}

/// For `onStart`, which runs before anything is drawn.
pub fn started(env: &mut Env, activity: &JObject) -> Result<()> {
    VISIBLE.fetch_add(1, Relaxed);
    if is_locked(env, activity)? { cover(env, activity) } else { Ok(()) }
}

/// For `onResume`.
pub fn resumed(env: &mut Env, activity: &JObject) -> Result<()> {
    if ASKED.load(Relaxed) || !is_locked(env, activity)? { Ok(()) } else { unlock(env, activity) }
}

/// For `onStop`.
pub fn stopped(env: &mut Env, activity: &JObject) -> Result<()> {
    let was_last = VISIBLE.fetch_sub(1, Relaxed) == 1;
    // A new theme also stops the screen, only to start it again at once.
    if was_last && !call!(env, activity, "isChangingConfigurations", "()Z")?.z()? {
        LOCKED.store(true, Relaxed);
        ASKED.store(false, Relaxed);
    }
    Ok(())
}

pub fn unlock(env: &mut Env, activity: &JObject) -> Result<()> {
    if ask(env, activity, REQUEST_UNLOCK)? {
        return Ok(());
    }
    // The phone no longer has a screen lock. Whoever removed it knew the passcode, and refusing
    // would keep the owner out of their own notes for good.
    LOCKED.store(false, Relaxed);
    uncover(env, activity)
}

/// The Lock button. Both switching it on and off need the fingerprint, face or passcode.
pub fn switch(env: &mut Env, activity: &JObject) -> Result<()> {
    if ask(env, activity, REQUEST_SWITCH)? {
        Ok(())
    } else if is_on(env, activity)? {
        set(env, activity, false)
    } else {
        ui::toast(env, activity, "Set up a screen lock in your phone's settings first.")
    }
}

/// For `onActivityResult`. True if the result was an answer to the lock.
pub fn answered(env: &mut Env, activity: &JObject, request: jint, confirmed: bool) -> Result<bool> {
    if request != REQUEST_UNLOCK && request != REQUEST_SWITCH {
        return Ok(false);
    }
    if confirmed {
        LOCKED.store(false, Relaxed);
        uncover(env, activity)?;
        if request == REQUEST_SWITCH {
            let on = is_on(env, activity)?;
            set(env, activity, !on)?;
        }
    }
    // After a refusal the Unlock button stays, rather than asking again and again.
    ASKED.store(!confirmed, Relaxed);
    Ok(true)
}

fn set(env: &mut Env, activity: &JObject, on: bool) -> Result<()> {
    let file = setting(env, activity)?;
    let saved = if on { fs::write(file, "") } else { fs::remove_file(file) };
    if let Err(e) = saved {
        return ui::toast(env, activity, &format!("Could not change the lock: {e}"));
    }
    // Builds the screen again, with the new label on the button.
    call!(env, activity, "recreate", "()V")?;
    Ok(())
}

/// Opens Android's own unlock screen. False if the phone has no screen lock to ask for.
fn ask(env: &mut Env, activity: &JObject, request: jint) -> Result<bool> {
    let name = JString::from_str(env, "keyguard")?;
    let keyguard =
        call!(env, activity, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &name)?.l()?;
    let title = JString::from_str(env, "Unlock JAFNA")?;
    let intent = call!(
        env,
        keyguard,
        "createConfirmDeviceCredentialIntent",
        "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/Intent;",
        &title,
        &JObject::null(),
    )?
    .l()?;
    if intent.is_null() {
        return Ok(false);
    }
    ASKED.store(true, Relaxed);
    call!(env, activity, "startActivityForResult", "(Landroid/content/Intent;I)V", &intent, request)?;
    Ok(true)
}

/// The frame that Android puts every screen of an app in.
fn frame<'l>(env: &mut Env<'l>, activity: &JObject) -> Result<Option<JObject<'l>>> {
    const CONTENT: jint = 0x0102_0002;
    ui::find(env, activity, CONTENT)
}

const SHOWN: jint = 0;
const HIDDEN: jint = 4;

fn set_visibility(env: &mut Env, frame: &JObject, visibility: jint) -> Result<()> {
    let screen = call!(env, frame, "getChildAt", "(I)Landroid/view/View;", 0)?.l()?;
    if !screen.is_null() {
        call!(env, screen, "setVisibility", "(I)V", visibility)?;
    }
    Ok(())
}

/// Hides the screen and puts an Unlock button in its place.
fn cover(env: &mut Env, activity: &JObject) -> Result<()> {
    let Some(frame) = frame(env, activity)? else {
        return Ok(());
    };
    set_visibility(env, &frame, HIDDEN)?;
    if ui::find(env, activity, UNLOCK)?.is_none() {
        let button = ui::Ui::new(env, activity)?.button(env, UNLOCK, "Unlock")?;
        call!(env, button, "setTextSize", "(F)V", 18.0_f32)?;
        const CENTER: jint = 17;
        let place =
            new!(env, "android/widget/FrameLayout$LayoutParams", "(III)V", ui::WRAP, ui::WRAP, CENTER)?;
        call!(
            env,
            frame,
            "addView",
            "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V",
            &button,
            &place,
        )?;
    }
    Ok(())
}

fn uncover(env: &mut Env, activity: &JObject) -> Result<()> {
    let Some(frame) = frame(env, activity)? else {
        return Ok(());
    };
    if let Some(button) = ui::find(env, activity, UNLOCK)? {
        call!(env, frame, "removeView", "(Landroid/view/View;)V", &button)?;
    }
    set_visibility(env, &frame, SHOWN)
}
