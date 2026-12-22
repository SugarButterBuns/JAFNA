//! Small helpers for driving Android's own widgets through JNI.

use crate::store::Store;
use jni::errors::{Error, Result, ThrowRuntimeExAndDefault};
use jni::objects::{JObject, JString};
use jni::sys::jint;
use jni::{Env, EnvUnowned, jni_sig, jni_str};

/// `call!(env, object, "method", "(I)V", args...)`. The signature is checked at compile time.
macro_rules! call {
    ($env:expr, $obj:expr, $name:tt, $sig:tt $(, $arg:expr)* $(,)?) => {
        $env.call_method(
            &$obj,
            ::jni::jni_str!($name),
            ::jni::jni_sig!($sig),
            &[$(::jni::JValue::from($arg)),*],
        )
    };
}

/// `new!(env, "java/lang/Class", "(I)V", args...)`.
macro_rules! new {
    ($env:expr, $class:tt, $sig:tt $(, $arg:expr)* $(,)?) => {
        $env.new_object(
            ::jni::jni_str!($class),
            ::jni::jni_sig!($sig),
            &[$(::jni::JValue::from($arg)),*],
        )
    };
}

/// Calls the `android.app.Activity` version of a method we override.
macro_rules! call_super {
    ($env:expr, $obj:expr, $name:tt, $sig:tt $(, $arg:expr)* $(,)?) => {
        $env.call_nonvirtual_method(
            &$obj,
            ::jni::jni_str!("android/app/Activity"),
            ::jni::jni_str!($name),
            ::jni::jni_sig!($sig),
            &[$(::jni::JValue::from($arg)),*],
        )
    };
}

pub(crate) use {call, call_super, new};

pub const MATCH: jint = -1;
pub const WRAP: jint = -2;
pub const HORIZONTAL: jint = 0;
pub const VERTICAL: jint = 1;

/// How Android's other screens report success to `onActivityResult`.
pub const RESULT_OK: jint = -1;

pub const PACKAGE: &str = "org.jafna.app";

/// Runs the body of a native method and passes any error on to Java as an exception.
pub fn native<'l, T: Default>(mut env: EnvUnowned<'l>, body: impl FnOnce(&mut Env<'l>) -> Result<T>) -> T {
    env.with_env(body).resolve::<ThrowRuntimeExAndDefault>()
}

/// Builds widgets for one activity.
pub struct Ui<'a> {
    pub activity: &'a JObject<'a>,
    density: f32,
    /// Width of the window in dp. In landscape it is the shorter side, so that it still holds
    /// after the phone is turned.
    width: jint,
}

impl<'a> Ui<'a> {
    pub fn new(env: &mut Env, activity: &'a JObject<'a>) -> Result<Self> {
        let resources = call!(env, activity, "getResources", "()Landroid/content/res/Resources;")?.l()?;
        let metrics = call!(env, resources, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;")?.l()?;
        let density = env.get_field(&metrics, jni_str!("density"), jni_sig!("F"))?.f()?;
        let config = configuration(env, activity)?;
        let width = env.get_field(&config, jni_str!("screenWidthDp"), jni_sig!("I"))?.i()?;
        let shorter = env.get_field(&config, jni_str!("smallestScreenWidthDp"), jni_sig!("I"))?.i()?;
        Ok(Self { activity, density, width: width.min(shorter) })
    }

    /// Density-independent units to pixels.
    pub fn dp(&self, dp: f32) -> jint {
        (dp * self.density).round() as jint
    }

    pub fn linear<'l>(&self, env: &mut Env<'l>, orientation: jint) -> Result<JObject<'l>> {
        let layout = new!(env, "android/widget/LinearLayout", "(Landroid/content/Context;)V", self.activity)?;
        call!(env, layout, "setOrientation", "(I)V", orientation)?;
        const CENTER_VERTICAL: jint = 16;
        if orientation == HORIZONTAL {
            call!(env, layout, "setGravity", "(I)V", CENTER_VERTICAL)?;
        }
        Ok(layout)
    }

    /// Widgets side by side, or below each other if they do not fit. That depends on the words, the
    /// screen and the user's font size, so it is measured rather than guessed. Widgets with a
    /// weight share the leftover space.
    pub fn bar<'l>(&self, env: &mut Env<'l>, widgets: &[(&JObject, f32)]) -> Result<JObject<'l>> {
        let bar = self.linear(env, HORIZONTAL)?;
        for &(widget, weight) in widgets {
            add(env, &bar, widget, WRAP, WRAP, weight)?;
        }
        const AS_WIDE_AS_NEEDED: jint = 0;
        call!(env, bar, "measure", "(II)V", AS_WIDE_AS_NEEDED, AS_WIDE_AS_NEEDED)?;
        if call!(env, bar, "getMeasuredWidth", "()I")?.i()? > self.dp(self.width as f32) {
            call!(env, bar, "setOrientation", "(I)V", VERTICAL)?;
        }
        Ok(bar)
    }

    /// The outermost layout. It pads itself to stay clear of the system bars and the keyboard.
    pub fn root<'l>(&self, env: &mut Env<'l>) -> Result<JObject<'l>> {
        let root = self.linear(env, VERTICAL)?;
        call!(env, root, "setFitsSystemWindows", "(Z)V", true)?;
        call!(env, self.activity, "setContentView", "(Landroid/view/View;)V", &root)?;
        Ok(root)
    }

    pub fn label<'l>(&self, env: &mut Env<'l>, text: &str, size: f32) -> Result<JObject<'l>> {
        let view = new!(env, "android/widget/TextView", "(Landroid/content/Context;)V", self.activity)?;
        set_text(env, &view, text)?;
        call!(env, view, "setTextSize", "(F)V", size)?;
        self.pad(env, &view, 16.0, 8.0)?;
        Ok(view)
    }

    /// A flat button that reports clicks to the activity.
    pub fn button<'l>(&self, env: &mut Env<'l>, id: jint, text: &str) -> Result<JObject<'l>> {
        const BORDERLESS_BUTTON_STYLE: jint = 0x0101_032b;
        let button = new!(
            env,
            "android/widget/Button",
            "(Landroid/content/Context;Landroid/util/AttributeSet;I)V",
            self.activity,
            &JObject::null(),
            BORDERLESS_BUTTON_STYLE,
        )?;
        set_text(env, &button, text)?;
        call!(env, button, "setAllCaps", "(Z)V", false)?;
        // Buttons are at least 88dp wide by default. A TextView and a View each keep their own
        // minimum, so both have to go.
        call!(env, button, "setMinWidth", "(I)V", 0)?;
        call!(env, button, "setMinimumWidth", "(I)V", 0)?;
        self.pad(env, &button, 12.0, 8.0)?;
        call!(env, button, "setId", "(I)V", id)?;
        call!(env, button, "setOnClickListener", "(Landroid/view/View$OnClickListener;)V", self.activity)?;
        Ok(button)
    }

    pub fn pad(&self, env: &mut Env, view: &JObject, x: f32, y: f32) -> Result<()> {
        let (x, y) = (self.dp(x), self.dp(y));
        call!(env, view, "setPadding", "(IIII)V", x, y, x, y)?;
        Ok(())
    }
}

/// Adds `child` to a `LinearLayout`. Children with a weight share the leftover space.
pub fn add(env: &mut Env, parent: &JObject, child: &JObject, w: jint, h: jint, weight: f32) -> Result<()> {
    let params = new!(env, "android/widget/LinearLayout$LayoutParams", "(IIF)V", w, h, weight)?;
    call!(
        env,
        parent,
        "addView",
        "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V",
        child,
        &params,
    )?;
    Ok(())
}

/// The phone's current settings: screen size, night mode and so on.
pub fn configuration<'l>(env: &mut Env<'l>, activity: &JObject) -> Result<JObject<'l>> {
    let resources = call!(env, activity, "getResources", "()Landroid/content/res/Resources;")?.l()?;
    call!(env, resources, "getConfiguration", "()Landroid/content/res/Configuration;")?.l()
}

pub fn find<'l>(env: &mut Env<'l>, activity: &JObject, id: jint) -> Result<Option<JObject<'l>>> {
    let view = call!(env, activity, "findViewById", "(I)Landroid/view/View;", id)?.l()?;
    Ok((!view.is_null()).then_some(view))
}

pub fn set_text(env: &mut Env, view: &JObject, text: &str) -> Result<()> {
    let text = JString::from_str(env, text)?;
    call!(env, view, "setText", "(Ljava/lang/CharSequence;)V", &text)?;
    Ok(())
}

pub fn get_text(env: &mut Env, view: &JObject) -> Result<String> {
    let text = call!(env, view, "getText", "()Ljava/lang/CharSequence;")?.l()?;
    to_string(env, &text)
}

/// Java's `toString()`, as a Rust string.
pub fn to_string(env: &mut Env, object: &JObject) -> Result<String> {
    let text = call!(env, object, "toString", "()Ljava/lang/String;")?.l()?;
    env.cast_local::<JString>(text)?.try_to_string(env)
}

/// Android's version number, such as 24 for Android 7.0.
pub fn sdk(env: &mut Env) -> Result<jint> {
    env.get_static_field(jni_str!("android/os/Build$VERSION"), jni_str!("SDK_INT"), jni_sig!("I"))?.i()
}

/// Asks before deleting. The activity's `onClick(DialogInterface, int)` hears about Delete, and
/// Cancel does nothing.
pub fn confirm_delete(env: &mut Env, activity: &JObject, question: &str) -> Result<()> {
    let builder = new!(env, "android/app/AlertDialog$Builder", "(Landroid/content/Context;)V", activity)?;
    let question = JString::from_str(env, question)?;
    let delete = JString::from_str(env, "Delete")?;
    let cancel = JString::from_str(env, "Cancel")?;
    call!(
        env,
        builder,
        "setMessage",
        "(Ljava/lang/CharSequence;)Landroid/app/AlertDialog$Builder;",
        &question,
    )?;
    call!(
        env,
        builder,
        "setPositiveButton",
        "(Ljava/lang/CharSequence;Landroid/content/DialogInterface$OnClickListener;)Landroid/app/AlertDialog$Builder;",
        &delete,
        activity,
    )?;
    call!(
        env,
        builder,
        "setNegativeButton",
        "(Ljava/lang/CharSequence;Landroid/content/DialogInterface$OnClickListener;)Landroid/app/AlertDialog$Builder;",
        &cancel,
        &JObject::null(),
    )?;
    call!(env, builder, "show", "()Landroid/app/AlertDialog;")?;
    Ok(())
}

/// A short message at the bottom of the screen.
pub fn toast(env: &mut Env, activity: &JObject, message: &str) -> Result<()> {
    const LENGTH_LONG: jint = 1;
    let message = JString::from_str(env, message)?;
    let toast = env
        .call_static_method(
            jni_str!("android/widget/Toast"),
            jni_str!("makeText"),
            jni_sig!("(Landroid/content/Context;Ljava/lang/CharSequence;I)Landroid/widget/Toast;"),
            &[activity.into(), (&message).into(), LENGTH_LONG.into()],
        )?
        .l()?;
    call!(env, toast, "show", "()V")?;
    Ok(())
}

/// The app's private storage.
pub fn files_dir(env: &mut Env, activity: &JObject) -> Result<String> {
    let dir = call!(env, activity, "getFilesDir", "()Ljava/io/File;")?.l()?;
    to_string(env, &dir)
}

/// The notes folder in the app's private storage.
pub fn store(env: &mut Env, activity: &JObject) -> Result<Store> {
    let dir = files_dir(env, activity)?;
    // Without its private folder the app cannot do anything, so failing loudly is right.
    Store::open(format!("{dir}/notes"))
        .map_err(|e| Error::ParseFailed(format!("cannot open the notes folder: {e}")))
}
