# JAFNA

**Just Another Fucking Notes App.**

A dead simple notes app for Android. Notes, checklists, backup. Nothing else.

- No ads, no tracking, no account. The app has no permissions at all, not even internet access.
- Saves by itself while you type.
- Hold a note to select it, tap more, and delete them all at once.
- Optional lock: your fingerprint, face or passcode, asked for by Android itself. It locks whenever
  you leave the app. It keeps people out of the app, but does not encrypt the notes or your backups.
- Three themes: Light, Dark and OLED (pure black). Until you pick one, it follows the phone.
- **Back up** writes every note to one file, wherever you choose. **Restore** adds the notes from a
  backup that you don't already have. It never changes or deletes a note.
- Android 7.0 and up, on every CPU Android supports: `arm64-v8a`, `armeabi-v7a`, `x86_64`, `x86`.

## Build

You need Rust with the four Android targets, `cargo install cargo-ndk`, and Android Studio with the
SDK build tools, a platform and the NDK.

    cargo apk     # builds the APKs in dist
    cargo test    # runs on the PC, no phone needed

`dist/jafna.apk` runs on any phone. The others hold the code for one CPU and are about a quarter of
the size: `jafna-arm64-v8a.apk` is the one for nearly every current phone.

## Signing

Android only installs an update if it is signed with the same key as the version already there.
Without a `release.jks` file in this folder, `cargo apk` signs with this computer's Android debug
key. That is fine for trying it out. Before you share the app or rely on it, make your own key, and
keep a copy of the file and its password somewhere safe:

    keytool -genkeypair -keystore release.jks -alias jafna -keyalg RSA -keysize 4096 -validity 10000

(`keytool` is in Android Studio's `jbr/bin` folder.) `cargo apk` then asks for the password, once
for each APK. Setting it as `KEY_PASSWORD` in that terminal saves the typing. Moving from the debug
key to your own means uninstalling the app once, so back up your notes first.

For each new release, raise `version` in `Cargo.toml`.

## How it works

The screens are Android's own widgets, driven from Rust through JNI, so the keyboard, autocorrect,
text selection, dark mode and screen readers work as in any other app.

Android can only start a screen that is a Java class. There is no Java source here: `xtask` writes
the bytecode for two empty classes whose methods are all implemented in Rust.

| File | What it does |
|---|---|
| `app/src/note.rs` | What a note is |
| `app/src/store.rs` | Saving, backup and restore |
| `app/src/list.rs` | The list of notes |
| `app/src/editor.rs` | Editing one note |
| `app/src/lock.rs` | The app lock |
| `app/src/theme.rs` | Light, Dark and OLED |
| `app/src/ui.rs` | Helpers for Android widgets |
| `xtask/src/main.rs` | Builds, packages and signs the APK |
| `xtask/src/dex.rs` | Writes the Android bytecode |
| `android/` | Manifest, theme and icon |

Each note is a small JSON file in the app's private storage.

## License

[MIT](LICENSE)
