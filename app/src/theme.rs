//! The three colour themes. Their colours are in `android/res/values/styles.xml`.

use crate::ui::{self, PACKAGE, call, files_dir};
use jni::errors::Result;
use jni::objects::{JObject, JString};
use jni::sys::jint;
use jni::{Env, jni_sig, jni_str};
use std::{fs, io};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
    Oled,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::Oled];

    /// Shown to the user, written to the settings file, and the name of the style resource.
    pub fn name(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Oled => "OLED",
        }
    }

    /// The user's choice, or `None` if they have not made one.
    fn chosen(env: &mut Env, activity: &JObject) -> Result<Option<Self>> {
        // An unreadable setting is not worth an error: the phone's own setting applies.
        let saved = fs::read_to_string(path(env, activity)?).unwrap_or_default();
        Ok(Self::ALL.into_iter().find(|t| saved.eq_ignore_ascii_case(t.name())))
    }

    /// The theme on screen: the user's choice, or else what the phone is set to.
    pub fn current(env: &mut Env, activity: &JObject) -> Result<Self> {
        if let Some(theme) = Self::chosen(env, activity)? {
            return Ok(theme);
        }
        const NIGHT_MASK: jint = 0x30;
        const NIGHT_YES: jint = 0x20;
        let configuration = ui::configuration(env, activity)?;
        let mode = env.get_field(&configuration, jni_str!("uiMode"), jni_sig!("I"))?.i()?;
        Ok(if mode & NIGHT_MASK == NIGHT_YES { Self::Dark } else { Self::Light })
    }

    /// Remembers this theme. It takes effect when an activity is created.
    pub fn choose(self, env: &mut Env, activity: &JObject) -> Result<io::Result<()>> {
        if let Err(e) = fs::write(path(env, activity)?, self.name()) {
            return Ok(Err(e));
        }
        // Android 12 and up shows a splash screen before any of our code runs. Without this it
        // would flash in the phone's colours instead of the chosen ones.
        let sdk = env
            .get_static_field(jni_str!("android/os/Build$VERSION"), jni_str!("SDK_INT"), jni_sig!("I"))?
            .i()?;
        if sdk >= 31 {
            let id = self.resource_id(env, activity)?;
            let splash = call!(env, activity, "getSplashScreen", "()Landroid/window/SplashScreen;")?.l()?;
            call!(env, splash, "setSplashScreenTheme", "(I)V", id)?;
        }
        Ok(Ok(()))
    }

    fn resource_id(self, env: &mut Env, activity: &JObject) -> Result<jint> {
        let resources = call!(env, activity, "getResources", "()Landroid/content/res/Resources;")?.l()?;
        let name = JString::from_str(env, self.name())?;
        let kind = JString::from_str(env, "style")?;
        let package = JString::from_str(env, PACKAGE)?;
        call!(
            env,
            resources,
            "getIdentifier",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)I",
            &name,
            &kind,
            &package,
        )?
        .i()
    }
}

/// Applies the user's choice. Widgets read their colours when they are made, so this has to come
/// before anything else in `onCreate`.
pub fn apply(env: &mut Env, activity: &JObject) -> Result<()> {
    if let Some(theme) = Theme::chosen(env, activity)? {
        let id = theme.resource_id(env, activity)?;
        call!(env, activity, "setTheme", "(I)V", id)?;
    }
    Ok(())
}

fn path(env: &mut Env, activity: &JObject) -> Result<String> {
    Ok(format!("{}/theme", files_dir(env, activity)?))
}
