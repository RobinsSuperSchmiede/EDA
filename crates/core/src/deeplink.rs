//! Registering an app's URL schemes (`app.url_schemes`) with the operating system.
//!
//! * Windows: `HKCU\Software\Classes\<scheme>` (per user, no administrator rights).
//! * Linux: a `.desktop` handler in `~/.local/share/applications` and `xdg-mime default`.
//! * macOS: `CFBundleURLTypes` in the app's Info.plist, written by `openshell package`
//!   (`openshell-package`).
//!
//! The system then starts the app with the link as its argument; a second start hands the link
//! to the running instance (`POST /v1/deep-link`).

use anyhow::Result;
use std::path::Path;

/// Whether `arg` is a link for one of `schemes`.
pub fn is_link(arg: &str, schemes: &[String]) -> bool {
    arg.split_once("://").is_some_and(|(s, _)| schemes.iter().any(|x| x.eq_ignore_ascii_case(s)))
        || arg.split_once(':').is_some_and(|(s, _)| schemes.iter().any(|x| x.eq_ignore_ascii_case(s)))
}

/// Register `schemes` so the system opens links with `exe`.
pub fn register(exe: &Path, app_name: &str, identifier: &str, schemes: &[String]) -> Result<()> {
    if schemes.is_empty() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let reg = |args: &[&str]| -> Result<()> {
            let ok = std::process::Command::new("reg")
                .args(args)
                .creation_flags(0x0800_0000)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()?
                .success();
            if !ok {
                anyhow::bail!("reg {} failed", args.join(" "));
            }
            Ok(())
        };
        let command = format!("\"{}\" \"%1\"", exe.display());
        for s in schemes {
            let key = format!(r"HKCU\Software\Classes\{s}");
            reg(&["add", &key, "/ve", "/d", &format!("URL:{app_name}"), "/f"])?;
            reg(&["add", &key, "/v", "URL Protocol", "/d", "", "/f"])?;
            reg(&["add", &format!(r"{key}\shell\open\command"), "/ve", "/d", &command, "/f"])?;
        }
        let _ = identifier;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let Some(home) = home else { anyhow::bail!("HOME is not set") };
        let dir = home.join(".local/share/applications");
        std::fs::create_dir_all(&dir)?;
        let file = format!("{identifier}-url-handler.desktop");
        let mime: Vec<String> = schemes.iter().map(|s| format!("x-scheme-handler/{s}")).collect();
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName={app_name}\nExec=\"{}\" %u\nNoDisplay=true\nTerminal=false\nMimeType={};\n",
            exe.display(),
            mime.join(";")
        );
        std::fs::write(dir.join(&file), entry)?;
        for m in &mime {
            let _ = std::process::Command::new("xdg-mime").args(["default", &file, m]).status();
        }
        let _ = std::process::Command::new("update-desktop-database").arg(&dir).status();
        Ok(())
    }
    #[cfg(any(target_os = "macos", target_os = "android"))]
    {
        // macOS: declared in Info.plist at packaging time; Android: intent filters of the host app
        let _ = (exe, app_name, identifier);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_links() {
        let s = vec!["myapp".to_string()];
        assert!(is_link("myapp://item/42", &s));
        assert!(is_link("MyApp:open", &s));
        assert!(!is_link("https://example.com", &s));
        assert!(!is_link("C:\\path", &s));
    }
}
