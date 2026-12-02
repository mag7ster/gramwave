#![cfg_attr(
    all(windows, feature = "release-branding"),
    windows_subsystem = "windows"
)]

fn main() -> std::process::ExitCode {
    if let Some(code) = gramwave::run_cli() {
        return code;
    }
    match gramwave::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
