#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Desktop application entrypoint for GlossGraph using `eframe` (`wgpu` backend).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process;

use gloss_app::GlossDesktopApp;

fn resolve_data_dir<I, F>(args: I, env_lookup: F) -> Result<PathBuf, String>
where
    I: IntoIterator<Item = OsString>,
    F: Fn(&str) -> Option<OsString>,
{
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            let val = iter
                .next()
                .ok_or_else(|| "missing path after --data-dir".to_owned())?;
            if val.is_empty() {
                return Err("empty path provided to --data-dir".to_owned());
            }
            return Ok(PathBuf::from(val));
        }
        if let Some(arg_str) = arg.to_str() {
            if let Some(val) = arg_str.strip_prefix("--data-dir=") {
                if val.is_empty() {
                    return Err("empty path provided to --data-dir=".to_owned());
                }
                return Ok(PathBuf::from(val));
            }
        }
    }

    if let Some(xdg) = env_lookup("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("glossgraph"));
    }
    if let Some(local_app_data) = env_lookup("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(local_app_data).join("glossgraph"));
    }
    if let Some(home) = env_lookup("HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("glossgraph"));
    }
    if let Some(user_profile) = env_lookup("USERPROFILE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(user_profile)
            .join(".local")
            .join("share")
            .join("glossgraph"));
    }

    Ok(PathBuf::from("glossgraph-data"))
}

fn main() {
    let data_dir = match resolve_data_dir(std::env::args_os(), |k| std::env::var_os(k)) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("GlossGraph argument error: {err}");
            process::exit(2);
        }
    };

    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([840.0, 560.0])
            .with_title("GlossGraph"),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "GlossGraph",
        native_options,
        Box::new(move |cc| Ok(Box::new(GlossDesktopApp::new(cc, &data_dir)?))),
    ) {
        eprintln!("GlossGraph failed to start: {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_cli_data_dir_or_xdg_or_home_fallback() {
        let cli = resolve_data_dir(
            [
                OsString::from("gloss-app"),
                OsString::from("--data-dir"),
                OsString::from("/tmp/custom-gloss"),
            ],
            |_| None,
        )
        .unwrap();
        assert_eq!(cli, PathBuf::from("/tmp/custom-gloss"));

        let cli_eq = resolve_data_dir(
            [
                OsString::from("gloss-app"),
                OsString::from("--data-dir=/tmp/eq-gloss"),
            ],
            |_| None,
        )
        .unwrap();
        assert_eq!(cli_eq, PathBuf::from("/tmp/eq-gloss"));

        let xdg = resolve_data_dir([OsString::from("gloss-app")], |key| match key {
            "XDG_DATA_HOME" => Some(OsString::from("/xdg/data")),
            "LOCALAPPDATA" => Some(OsString::from("/local/app/data")),
            "HOME" => Some(OsString::from("/home/user")),
            "USERPROFILE" => Some(OsString::from("/users/winuser")),
            _ => None,
        })
        .unwrap();
        assert_eq!(xdg, PathBuf::from("/xdg/data/glossgraph"));

        let local_app_data = resolve_data_dir([OsString::from("gloss-app")], |key| match key {
            "XDG_DATA_HOME" => Some(OsString::from("")),
            "LOCALAPPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Local")),
            "HOME" => Some(OsString::from("/home/user")),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            local_app_data,
            PathBuf::from(r"C:\Users\alice\AppData\Local").join("glossgraph")
        );

        let home = resolve_data_dir([OsString::from("gloss-app")], |key| match key {
            "HOME" => Some(OsString::from("/home/user")),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
            _ => None,
        })
        .unwrap();
        assert_eq!(home, PathBuf::from("/home/user/.local/share/glossgraph"));

        let user_profile = resolve_data_dir([OsString::from("gloss-app")], |key| match key {
            "LOCALAPPDATA" => Some(OsString::from("")),
            "HOME" => Some(OsString::from("")),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            user_profile,
            PathBuf::from(r"C:\Users\alice")
                .join(".local")
                .join("share")
                .join("glossgraph")
        );

        let fallback = resolve_data_dir([OsString::from("gloss-app")], |_| None).unwrap();
        assert_eq!(fallback, PathBuf::from("glossgraph-data"));

        assert!(resolve_data_dir(
            [OsString::from("gloss-app"), OsString::from("--data-dir")],
            |_| None,
        )
        .is_err());
    }
}
