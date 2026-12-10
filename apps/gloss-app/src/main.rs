#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Desktop application entrypoint for GlossGraph using `eframe` (`wgpu` backend).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process;

use gloss_app::{
    default_app_config_dir_with_env, load_app_config, save_app_config, AppConfig, GlossDesktopApp,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchArgs {
    config_dir: PathBuf,
    vault_dir: Option<PathBuf>,
    explicit_data_dir: Option<PathBuf>,
}

fn parse_launch_args<I, F>(args: I, env_lookup: F) -> Result<LaunchArgs, String>
where
    I: IntoIterator<Item = OsString>,
    F: Fn(&str) -> Option<OsString>,
{
    let mut vault_dir: Option<PathBuf> = None;
    let mut explicit_data_dir: Option<PathBuf> = None;

    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--vault-dir" {
            let val = iter
                .next()
                .ok_or_else(|| "missing path after --vault-dir".to_owned())?;
            if val.is_empty() {
                return Err("empty path provided to --vault-dir".to_owned());
            }
            vault_dir = Some(PathBuf::from(val));
            continue;
        }
        if arg == "--data-dir" {
            let val = iter
                .next()
                .ok_or_else(|| "missing path after --data-dir".to_owned())?;
            if val.is_empty() {
                return Err("empty path provided to --data-dir".to_owned());
            }
            explicit_data_dir = Some(PathBuf::from(val));
            continue;
        }
        if let Some(arg_str) = arg.to_str() {
            if let Some(val) = arg_str.strip_prefix("--vault-dir=") {
                if val.is_empty() {
                    return Err("empty path provided to --vault-dir=".to_owned());
                }
                vault_dir = Some(PathBuf::from(val));
                continue;
            }
            if let Some(val) = arg_str.strip_prefix("--data-dir=") {
                if val.is_empty() {
                    return Err("empty path provided to --data-dir=".to_owned());
                }
                explicit_data_dir = Some(PathBuf::from(val));
                continue;
            }
        }
    }

    let config_dir = default_app_config_dir_with_env(env_lookup);

    Ok(LaunchArgs {
        config_dir,
        vault_dir,
        explicit_data_dir,
    })
}

fn main() {
    let launch = match parse_launch_args(std::env::args_os(), |k| std::env::var_os(k)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("GlossGraph 参数错误：{err}");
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
        Box::new(move |cc| {
            let app = if let Some(vault_dir) = launch.vault_dir {
                let _ = save_app_config(
                    &launch.config_dir,
                    &AppConfig {
                        last_vault_dir: Some(vault_dir.clone()),
                    },
                );
                GlossDesktopApp::new_in_vault(cc, &vault_dir, Some(launch.config_dir))?
            } else if let Some(data_dir) = launch.explicit_data_dir {
                GlossDesktopApp::new_with_config(cc, &data_dir, Some(launch.config_dir))?
            } else {
                let saved = load_app_config(&launch.config_dir);
                if let Some(last_vault) = saved.last_vault_dir.filter(|p| p.is_dir()) {
                    GlossDesktopApp::new_in_vault(cc, &last_vault, Some(launch.config_dir))?
                } else {
                    GlossDesktopApp::new_with_config(
                        cc,
                        &launch.config_dir,
                        Some(launch.config_dir.clone()),
                    )?
                }
            };
            Ok(Box::new(app))
        }),
    ) {
        eprintln!("GlossGraph 启动失败：{err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_cli_vault_dir_data_dir_and_env_fallbacks() {
        let vault_cli = parse_launch_args(
            [
                OsString::from("gloss-app"),
                OsString::from("--vault-dir"),
                OsString::from("/tmp/my-vault"),
            ],
            |_| None,
        )
        .unwrap();
        assert_eq!(vault_cli.vault_dir, Some(PathBuf::from("/tmp/my-vault")));
        assert_eq!(vault_cli.explicit_data_dir, None);

        let vault_eq = parse_launch_args(
            [
                OsString::from("gloss-app"),
                OsString::from("--vault-dir=/tmp/eq-vault"),
            ],
            |_| None,
        )
        .unwrap();
        assert_eq!(vault_eq.vault_dir, Some(PathBuf::from("/tmp/eq-vault")));

        let data_cli = parse_launch_args(
            [
                OsString::from("gloss-app"),
                OsString::from("--data-dir"),
                OsString::from("/tmp/custom-gloss"),
            ],
            |_| None,
        )
        .unwrap();
        assert_eq!(
            data_cli.explicit_data_dir,
            Some(PathBuf::from("/tmp/custom-gloss"))
        );

        let data_eq = parse_launch_args(
            [
                OsString::from("gloss-app"),
                OsString::from("--data-dir=/tmp/eq-gloss"),
            ],
            |_| None,
        )
        .unwrap();
        assert_eq!(
            data_eq.explicit_data_dir,
            Some(PathBuf::from("/tmp/eq-gloss"))
        );

        let xdg = parse_launch_args([OsString::from("gloss-app")], |key| match key {
            "XDG_DATA_HOME" => Some(OsString::from("/xdg/data")),
            "HOME" => Some(OsString::from("/home/user")),
            _ => None,
        })
        .unwrap();
        assert_eq!(xdg.config_dir, PathBuf::from("/xdg/data/glossgraph"));

        assert!(parse_launch_args(
            [OsString::from("gloss-app"), OsString::from("--vault-dir")],
            |_| None,
        )
        .is_err());
        assert!(parse_launch_args(
            [OsString::from("gloss-app"), OsString::from("--data-dir")],
            |_| None,
        )
        .is_err());
    }
}
