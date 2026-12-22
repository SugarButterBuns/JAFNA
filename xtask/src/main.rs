//! `cargo apk` builds, packages and signs the app. It uses the Android SDK tools directly. The result
//! is one APK for each CPU architecture, and one with all of them that runs on any phone.

mod dex;

use dex::{Class, Native};
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Every CPU architecture Android supports.
const ABIS: [&str; 4] = ["arm64-v8a", "armeabi-v7a", "x86_64", "x86"];
const MIN_SDK: &str = "24";

/// The Java classes Android needs. Their methods are implemented in `app/src`.
const CLASSES: [Class; 2] = [
    Class {
        name: "Lorg/jafna/app/ListActivity;",
        superclass: "Landroid/app/Activity;",
        interfaces: &[
            "Landroid/view/View$OnClickListener;",
            "Landroid/content/DialogInterface$OnClickListener;",
            "Landroid/widget/AdapterView$OnItemClickListener;",
            "Landroid/widget/AbsListView$MultiChoiceModeListener;",
            "Ljava/lang/Runnable;",
        ],
        natives: &[
            Native("onCreate", &["Landroid/os/Bundle;"], "V"),
            Native("onStart", &[], "V"),
            Native("onStop", &[], "V"),
            Native("onResume", &[], "V"),
            Native("onActivityResult", &["I", "I", "Landroid/content/Intent;"], "V"),
            Native("onClick", &["Landroid/view/View;"], "V"),
            Native("onClick", &["Landroid/content/DialogInterface;", "I"], "V"),
            Native("onItemClick", &["Landroid/widget/AdapterView;", "Landroid/view/View;", "I", "J"], "V"),
            Native("onCreateActionMode", &["Landroid/view/ActionMode;", "Landroid/view/Menu;"], "Z"),
            Native("onPrepareActionMode", &["Landroid/view/ActionMode;", "Landroid/view/Menu;"], "Z"),
            Native("onDestroyActionMode", &["Landroid/view/ActionMode;"], "V"),
            Native("onItemCheckedStateChanged", &["Landroid/view/ActionMode;", "I", "J", "Z"], "V"),
            Native("onActionItemClicked", &["Landroid/view/ActionMode;", "Landroid/view/MenuItem;"], "Z"),
            Native("run", &[], "V"),
        ],
    },
    Class {
        name: "Lorg/jafna/app/NoteActivity;",
        superclass: "Landroid/app/Activity;",
        interfaces: &[
            "Landroid/view/View$OnClickListener;",
            "Landroid/content/DialogInterface$OnClickListener;",
            "Landroid/text/TextWatcher;",
            "Landroid/widget/CompoundButton$OnCheckedChangeListener;",
            "Landroid/widget/TextView$OnEditorActionListener;",
            "Ljava/lang/Runnable;",
        ],
        natives: &[
            Native("onCreate", &["Landroid/os/Bundle;"], "V"),
            Native("onStart", &[], "V"),
            Native("onStop", &[], "V"),
            Native("onResume", &[], "V"),
            Native("onPause", &[], "V"),
            Native("onActivityResult", &["I", "I", "Landroid/content/Intent;"], "V"),
            Native("beforeTextChanged", &["Ljava/lang/CharSequence;", "I", "I", "I"], "V"),
            Native("onTextChanged", &["Ljava/lang/CharSequence;", "I", "I", "I"], "V"),
            Native("afterTextChanged", &["Landroid/text/Editable;"], "V"),
            Native("onClick", &["Landroid/view/View;"], "V"),
            Native("onClick", &["Landroid/content/DialogInterface;", "I"], "V"),
            Native("onCheckedChanged", &["Landroid/widget/CompoundButton;", "Z"], "V"),
            Native("onEditorAction", &["Landroid/widget/TextView;", "I", "Landroid/view/KeyEvent;"], "Z"),
            Native("run", &[], "V"),
        ],
    },
];

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("no workspace root")?;
    let work = root.join("target/apk");
    let dist = root.join("dist");
    if work.exists() {
        fs::remove_dir_all(&work)?;
    }
    fs::create_dir_all(&work)?;
    fs::create_dir_all(&dist)?;

    let sdk = find_sdk()?;
    let tools = newest(&sdk.join("build-tools"))?;
    let android_jar = newest(&sdk.join("platforms"))?.join("android.jar");
    let java = find_java()?;

    println!("Compiling Rust for {}", ABIS.join(", "));
    let libs = work.join("lib");
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or("cargo".into()));
    cargo.current_dir(root).env("ANDROID_HOME", &sdk).arg("ndk");
    for abi in ABIS {
        cargo.args(["-t", abi]);
    }
    cargo.args(["-P", MIN_SDK, "-o"]).arg(&libs);
    run(cargo.args(["build", "--release", "--locked", "-p", "jafna"]))?;

    println!("Packaging");
    let resources = work.join("resources.zip");
    let base = work.join("base.apk");
    run(Command::new(tools.join("aapt2"))
        .args(["compile", "--dir"])
        .arg(root.join("android/res"))
        .arg("-o")
        .arg(&resources))?;
    run(Command::new(tools.join("aapt2"))
        .arg("link")
        .arg("-I")
        .arg(&android_jar)
        .arg("--manifest")
        .arg(root.join("android/AndroidManifest.xml"))
        .args(["--version-name", env!("CARGO_PKG_VERSION")])
        .args(["--version-code", &version_code()?.to_string()])
        .arg("-o")
        .arg(&base)
        .arg(&resources))?;

    fs::write(work.join("classes.dex"), dex::build(&CLASSES, "jafna"))?;
    let jar = java.with_file_name(format!("jar{}", env::consts::EXE_SUFFIX));
    // `M` leaves out the manifest that Java archives have and APKs do not need.
    run(Command::new(&jar).current_dir(&work).args(["ufM", "base.apk", "classes.dex"]))?;

    // The libraries are compressed, and Android unpacks only the one the phone needs. That makes
    // both the download and the installed app smaller.
    let single = ABIS.map(|abi| (format!("jafna-{abi}.apk"), format!("lib/{abi}")));
    let mut names = Vec::new();
    for (name, libs) in single.into_iter().chain([("jafna.apk".into(), "lib".into())]) {
        fs::copy(&base, work.join("unaligned.apk"))?;
        run(Command::new(&jar).current_dir(&work).args(["ufM", "unaligned.apk", &libs]))?;
        run(Command::new(tools.join("zipalign")).current_dir(&work).args([
            "-f",
            "-P",
            "16",
            "4",
            "unaligned.apk",
            &name,
        ]))?;
        names.push(name);
    }

    let release_key = root.join("release.jks");
    let (key, password) = if release_key.exists() {
        println!("Signing with release.jks");
        // Without the variable, apksigner asks for the password. Neither way passes it through here.
        (release_key, env::var_os("KEY_PASSWORD").map(|_| "env:KEY_PASSWORD"))
    } else {
        println!("Signing with the Android debug key (no release.jks found)");
        let home = env::home_dir().ok_or("no home directory")?;
        (home.join(".android/debug.keystore"), Some("pass:android"))
    };
    for name in names {
        let apk = dist.join(&name);
        let mut sign = Command::new(&java);
        // apksigner uses a small native library, and newer Java versions warn about that.
        sign.args(["--enable-native-access=ALL-UNNAMED", "-jar"]).arg(tools.join("lib/apksigner.jar"));
        sign.args(["sign", "--v1-signing-enabled", "false", "--v4-signing-enabled", "false"]);
        sign.arg("--ks").arg(&key);
        if let Some(password) = password {
            sign.args(["--ks-pass", password]);
        }
        run(sign.arg("--out").arg(&apk).arg(work.join(&name)))?;
        println!("Built {} ({} KB)", apk.display(), fs::metadata(&apk)?.len() / 1024);
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<()> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command.status().map_err(|e| format!("could not start {name}: {e}"))?;
    if !status.success() {
        return Err(format!("{name} failed ({status})").into());
    }
    Ok(())
}

/// Turns 1.2.3 into 10203. Android needs this number to grow with every release.
fn version_code() -> Result<u32> {
    let part = |s: &str| s.parse::<u32>();
    Ok(part(env!("CARGO_PKG_VERSION_MAJOR"))? * 10_000
        + part(env!("CARGO_PKG_VERSION_MINOR"))? * 100
        + part(env!("CARGO_PKG_VERSION_PATCH"))?)
}

fn find_sdk() -> Result<PathBuf> {
    let candidates = [
        env::var_os("ANDROID_HOME").map(PathBuf::from),
        env::var_os("LOCALAPPDATA").map(|p| Path::new(&p).join("Android/Sdk")),
        env::home_dir().map(|p| p.join("Android/Sdk")),
        env::home_dir().map(|p| p.join("Library/Android/sdk")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.join("build-tools").is_dir())
        .ok_or_else(|| "Android SDK not found; set ANDROID_HOME".into())
}

/// `apksigner` is a Java program, and `jar` comes with Java. Android Studio ships both.
fn find_java() -> Result<PathBuf> {
    let exe = format!("java{}", env::consts::EXE_SUFFIX);
    let candidates = [
        env::var_os("JAVA_HOME").map(PathBuf::from),
        env::var_os("ProgramFiles").map(|p| Path::new(&p).join("Android/Android Studio/jbr")),
        Some("/opt/android-studio/jbr".into()),
        Some("/Applications/Android Studio.app/Contents/jbr/Contents/Home".into()),
    ];
    candidates
        .into_iter()
        .flatten()
        .map(|home| home.join("bin").join(&exe))
        .find(|p| p.is_file())
        .ok_or_else(|| "Java not found; set JAVA_HOME".into())
}

/// The subdirectory with the highest version, comparing `36.0.0` or `android-37.0` as numbers.
fn newest(dir: &Path) -> Result<PathBuf> {
    let version = |p: &PathBuf| -> Vec<u32> {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    fs::read_dir(dir)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|p| p.is_dir())
        .max_by_key(version)
        .ok_or_else(|| format!("nothing installed in {}", dir.display()).into())
}
