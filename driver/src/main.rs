//! Out-of-process `DriverRpc v1` stdio entrypoint for `open-audioctl-driver-technics`.

use std::path::PathBuf;
use std::process::ExitCode;

use open_audioctl_contract::DriverModelSummary;
use open_audioctl_driver_runtime::ActiveJobTracker;
use open_audioctl_driver_runtime::cli::{
    CliAction, CliProfile, ServeMode, parse_cli_args, print_models_json, run_stdio,
};
use open_audioctl_driver_technics::TechnicsDriver;
use open_audioctl_technics::MODELS;

const BINARY_NAME: &str = "open-audioctl-driver-technics";

const USAGE: &str = "\
usage: open-audioctl-driver-technics [--proxy <URL>] [--fixture-dir <DIR>]
       open-audioctl-driver-technics models --json

options:
  --proxy <URL>        HTTP/HTTPS/SOCKS5 proxy URL overriding technics-sdm.json and env
                       (http://, https://, socks5://, socks5h://)
  --fixture-dir <DIR>  Run deterministic offline fixture mode from DIR
  -h, --help           Show this help message";

fn models_summary() -> Vec<DriverModelSummary> {
    MODELS
        .iter()
        .map(|spec| DriverModelSummary {
            driver_id: "technics".to_owned(),
            vendor: spec.vendor.to_owned(),
            slug: spec.slug.to_owned(),
            display_name: spec.display_name.to_owned(),
            kind: spec.kind,
            transports: vec!["bluetooth-rfcomm".to_owned(), "bluetooth-ble".to_owned()],
            supports_mode_dry_run: spec.supports_mode_dry_run,
            modes: Vec::new(),
            note: Some(format!(
                "RFCOMM channel {} with BLE GATT fallback",
                spec.rfcomm_channel
            )),
        })
        .collect()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_cli_args(&args, CliProfile::Network, USAGE) {
        Ok(action) => action,
        Err(usage) => {
            eprintln!("{usage}");
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        CliAction::ModelsJson => print_models_json(BINARY_NAME, &models_summary()),
        CliAction::ModeDryRun(_) => {
            eprintln!("{BINARY_NAME}: mode-dry-run is not supported for Technics EAH-AZ100");
            ExitCode::from(2)
        }
        CliAction::Serve { mode, proxy } => {
            let tracker = ActiveJobTracker::new();
            let driver = match mode {
                ServeMode::Live => TechnicsDriver::live_with_proxy(proxy)
                    .map(|driver| driver.with_job_tracker(tracker.clone())),
                ServeMode::Fixture(dir) => {
                    TechnicsDriver::fixture(dir.unwrap_or_else(|| PathBuf::from(".")))
                        .map(|driver| driver.with_proxy(proxy).with_job_tracker(tracker.clone()))
                }
            };
            run_stdio(BINARY_NAME, driver, Some(tracker))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn supports_network_profile_modes_and_models_summary() {
        assert_eq!(
            parse_cli_args(&s(&[]), CliProfile::Network, USAGE),
            Ok(CliAction::Serve {
                mode: ServeMode::Live,
                proxy: None,
            })
        );
        assert_eq!(
            parse_cli_args(
                &s(&[
                    "--fixture-dir",
                    "/tmp/tech-fx",
                    "--proxy",
                    "socks5://127.0.0.1:1081"
                ]),
                CliProfile::Network,
                USAGE,
            ),
            Ok(CliAction::Serve {
                mode: ServeMode::Fixture(Some(PathBuf::from("/tmp/tech-fx"))),
                proxy: Some("socks5://127.0.0.1:1081".to_owned()),
            })
        );
        assert_eq!(
            parse_cli_args(&s(&["--help"]), CliProfile::Network, USAGE),
            Ok(CliAction::Help)
        );
        assert_eq!(
            parse_cli_args(&s(&["models", "--json"]), CliProfile::Network, USAGE),
            Ok(CliAction::ModelsJson)
        );
        let dry_args = s(&["mode-dry-run", "anc"]);
        assert_eq!(
            parse_cli_args(&dry_args, CliProfile::Network, USAGE),
            Ok(CliAction::ModeDryRun(&dry_args[1..]))
        );
        assert!(parse_cli_args(&s(&["--fixture"]), CliProfile::Network, USAGE).is_err());
        assert!(USAGE.contains("--proxy"));

        let models = models_summary();
        assert_eq!(models.len(), MODELS.len());
        assert!(models.iter().all(|m| m.driver_id == "technics"));
    }
}
